import type { SqlDialect } from '@/lib/dialect';
import { valueToSqlLiteral } from '@/lib/sqlBuilders';

export type RowDiffKind = 'insert' | 'update' | 'delete' | 'identical';

export interface ColumnValueDiff {
  column: string;
  sourceValue: unknown;
  targetValue: unknown;
}

export interface RowDiffEntry {
  keyValues: Record<string, unknown>;
  kind: RowDiffKind;
  changedColumns: ColumnValueDiff[];
  sourceRow?: Record<string, unknown>;
  targetRow?: Record<string, unknown>;
}

export interface DataDiffOptions {
  dialect: SqlDialect;
  schema?: string;
  table: string;
  primaryKeys: string[];
  compareColumns?: string[];
  includeDeletes?: boolean;
  floatEpsilon?: number;
}

export interface DiffStatement {
  kind: 'insert' | 'update' | 'delete';
  destructive: boolean;
  sql: string;
}

export interface DataDiffResult {
  summary: { inserted: number; updated: number; deleted: number; identical: number };
  entries: RowDiffEntry[];
  statements: DiffStatement[];
  warnings: string[];
}

type Row = Record<string, unknown>;

const ISO_DATE = /^\d{4}-\d{2}-\d{2}(?:[T ]\d{2}:\d{2}(?::\d{2}(?:\.\d+)?)?(?:Z|[+-]\d{2}:?\d{2})?)?$/;

function canonical(value: unknown): string {
  if (value === null || value === undefined) return 'null';
  if (value instanceof Date) return `date:${value.getTime()}`;
  if (Array.isArray(value)) return `[${value.map(canonical).join(',')}]`;
  if (typeof value === 'object') {
    const record = value as Row;
    return `{${Object.keys(record)
      .sort()
      .map((key) => `${JSON.stringify(key)}:${canonical(record[key])}`)
      .join(',')}}`;
  }
  return `${typeof value}:${String(value)}`;
}

function temporal(value: unknown): number | null {
  if (value instanceof Date) {
    const time = value.getTime();
    return Number.isFinite(time) ? time : null;
  }
  if (typeof value === 'string' && ISO_DATE.test(value.trim())) {
    const time = Date.parse(value);
    return Number.isFinite(time) ? time : null;
  }
  return null;
}

function valuesEqual(source: unknown, target: unknown, epsilon: number): boolean {
  const sourceNull = source === null || source === undefined;
  const targetNull = target === null || target === undefined;
  if (sourceNull || targetNull) return sourceNull && targetNull;

  const sourceTime = temporal(source);
  const targetTime = temporal(target);
  if (sourceTime !== null && targetTime !== null) return sourceTime === targetTime;

  if (typeof source === 'number' && typeof target === 'number') {
    if (!Number.isFinite(source) || !Number.isFinite(target)) {
      return Number.isNaN(source) && Number.isNaN(target);
    }
    if (epsilon > 0 && Math.abs(source - target) <= epsilon) return true;
    return source === target;
  }

  if (typeof source === 'object' || typeof target === 'object') {
    return canonical(source) === canonical(target);
  }
  if (typeof source !== typeof target) return false;
  return source === target;
}

function keyValues(row: Row, primaryKeys: string[]): Row {
  const out: Row = {};
  for (const key of primaryKeys) out[key] = row[key] ?? null;
  return out;
}

function keyString(row: Row, primaryKeys: string[]): string {
  return canonical(keyValues(row, primaryKeys));
}

function literal(value: unknown, dialect: SqlDialect): string {
  return valueToSqlLiteral(value, 0, dialect);
}

function tableName(options: DataDiffOptions): string {
  const quoted = options.schema
    ? options.dialect.quoteQualified(options.schema, options.table)
    : options.dialect.quoteIdent(options.table);
  return quoted;
}

function predicate(row: Row, primaryKeys: string[], dialect: SqlDialect): string {
  return primaryKeys
    .map((key) => {
      const value = row[key];
      if (value === null || value === undefined) return `${dialect.quoteIdent(key)} IS NULL`;
      return `${dialect.quoteIdent(key)} = ${literal(value, dialect)}`;
    })
    .join(' AND ');
}

function assertRowSchema(row: Row, primaryKeys: string[]): void {
  for (const key of primaryKeys) {
    if (!Object.prototype.hasOwnProperty.call(row, key)) {
      throw new Error(`missing_primary_key_column: ${key}`);
    }
  }
}

export function diffTableData(
  sourceRows: readonly Row[],
  targetRows: readonly Row[],
  options: DataDiffOptions
): DataDiffResult {
  const { dialect, primaryKeys } = options;
  if (!primaryKeys || primaryKeys.length === 0) throw new Error('primary_keys_required');
  if (!options.table) throw new Error('table_required');

  const epsilon = options.floatEpsilon ?? 0;
  const warnings: string[] = [];

  for (const row of sourceRows) assertRowSchema(row, primaryKeys);
  for (const row of targetRows) assertRowSchema(row, primaryKeys);

  const seenSource = new Set<string>();
  for (const row of sourceRows) {
    const key = keyString(row, primaryKeys);
    if (seenSource.has(key)) {
      warnings.push('duplicate_primary_key_source');
      break;
    }
    seenSource.add(key);
  }
  const seenTarget = new Set<string>();
  for (const row of targetRows) {
    const key = keyString(row, primaryKeys);
    if (seenTarget.has(key)) {
      warnings.push('duplicate_primary_key_target');
      break;
    }
    seenTarget.add(key);
  }

  const columns = [...new Set([...options.compareColumns ?? [], ...sourceRows.flatMap(Object.keys), ...targetRows.flatMap(Object.keys)])].sort();
  const comparable = columns.filter((column) => !primaryKeys.includes(column));
  const targetByKey = new Map<string, Row>();
  for (const row of targetRows) targetByKey.set(keyString(row, primaryKeys), row);
  const sourceByKey = new Map<string, Row>();
  for (const row of sourceRows) sourceByKey.set(keyString(row, primaryKeys), row);

  const entries: RowDiffEntry[] = [];
  const inserts: DiffStatement[] = [];
  const updates: DiffStatement[] = [];
  const deletes: DiffStatement[] = [];
  const summary = { inserted: 0, updated: 0, deleted: 0, identical: 0 };
  const table = tableName(options);

  for (const key of [...sourceByKey.keys()].sort()) {
    const sourceRow = sourceByKey.get(key) as Row;
    const targetRow = targetByKey.get(key);
    const keys = keyValues(sourceRow, primaryKeys);
    if (!targetRow) {
      const insertColumns = columns.filter((column) =>
        Object.prototype.hasOwnProperty.call(sourceRow, column)
      );
      const sql =
        `INSERT INTO ${table} (${insertColumns.map((column) => dialect.quoteIdent(column)).join(', ')}) ` +
        `VALUES (${insertColumns.map((column) => literal(sourceRow[column], dialect)).join(', ')});`;
      entries.push({ keyValues: keys, kind: 'insert', changedColumns: [], sourceRow });
      inserts.push({ kind: 'insert', destructive: false, sql });
      summary.inserted += 1;
      continue;
    }

    const changed: ColumnValueDiff[] = [];
    for (const column of comparable) {
      const sourceValue = sourceRow[column];
      const targetValue = targetRow[column];
      if (!valuesEqual(sourceValue, targetValue, epsilon)) {
        changed.push({ column, sourceValue, targetValue });
      }
    }
    if (changed.length === 0) {
      entries.push({ keyValues: keys, kind: 'identical', changedColumns: [], sourceRow, targetRow });
      summary.identical += 1;
      continue;
    }

    const set = changed
      .map((item) => `${dialect.quoteIdent(item.column)} = ${literal(item.sourceValue, dialect)}`)
      .join(', ');
    const sql = `UPDATE ${table} SET ${set} WHERE ${predicate(keys, primaryKeys, dialect)};`;
    entries.push({ keyValues: keys, kind: 'update', changedColumns: changed, sourceRow, targetRow });
    updates.push({ kind: 'update', destructive: false, sql });
    summary.updated += 1;
  }

  const extraKeys = [...targetByKey.keys()].filter((key) => !sourceByKey.has(key)).sort();
  if (extraKeys.length > 0 && options.includeDeletes !== true) {
    warnings.push('deletes_skipped');
  }
  for (const key of extraKeys) {
    const targetRow = targetByKey.get(key) as Row;
    const keys = keyValues(targetRow, primaryKeys);
    entries.push({ keyValues: keys, kind: 'delete', changedColumns: [], targetRow });
    summary.deleted += 1;
    if (options.includeDeletes === true) {
      deletes.push({
        kind: 'delete',
        destructive: true,
        sql: `DELETE FROM ${table} WHERE ${predicate(keys, primaryKeys, dialect)};`,
      });
    }
  }

  return {
    summary,
    entries,
    statements: [...inserts, ...updates, ...deletes],
    warnings,
  };
}
