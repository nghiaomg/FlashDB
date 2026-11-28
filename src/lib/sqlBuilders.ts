import type { ColumnInfo } from '@/types';
import { dialectFor, type SqlDialect } from '@/lib/dialect';
import { intervalToIso } from '@/lib/format';

const NUMERIC_OIDS = new Set([21, 23, 20, 700, 701, 1700]);
const BOOL_OIDS = new Set([16]);
const JSON_OIDS = new Set([114, 3802]);
const BYTEA_OIDS = new Set([17]);

const FILTER_OPERATORS = new Set([
  '=', '!=', '<>', '<', '<=', '>', '>=',
  'LIKE', 'NOT LIKE', 'ILIKE', 'NOT ILIKE',
  'IN', 'NOT IN', 'IS NULL', 'IS NOT NULL',
]);
const CONJUNCTIONS = new Set(['AND', 'OR']);

// Messages stay lowercase so the i18n checker does not treat them as UI copy;
// they are developer-facing guards, never rendered in the UI.
export function assertFilterOperator(operator: string): string {
  const normalized = String(operator ?? '').trim().toUpperCase();
  if (!FILTER_OPERATORS.has(normalized)) {
    throw new Error('invalid filter operator: ' + String(operator));
  }
  return normalized;
}

export function assertConjunction(conjunction: string): 'AND' | 'OR' {
  const normalized = String(conjunction ?? '').trim().toUpperCase();
  if (!CONJUNCTIONS.has(normalized)) {
    throw new Error('invalid conjunction: ' + String(conjunction));
  }
  return normalized as 'AND' | 'OR';
}

export function isNumericOid(oid: number): boolean {
  return NUMERIC_OIDS.has(oid);
}
export function isBoolOid(oid: number): boolean {
  return BOOL_OIDS.has(oid);
}
export function isJsonOid(oid: number): boolean {
  return JSON_OIDS.has(oid);
}

export function valueToSqlLiteral(
  value: unknown,
  oid?: number,
  dialect: SqlDialect = dialectFor('postgres')
): string {
  if (value === null || value === undefined) return 'NULL';
  if (typeof value === 'number') {
    if (!Number.isFinite(value)) return 'NULL';
    return String(value);
  }
  if (typeof value === 'boolean') return value ? 'TRUE' : 'FALSE';
  if (value instanceof Date) {
    return dialect.stringLiteral(value.toISOString());
  }
  if (typeof value === 'object') {
    if ('__interval' in (value as Record<string, unknown>)) {
      return dialect.stringLiteral(intervalToIso(value));
    }
    const literal = dialect.stringLiteral(JSON.stringify(value));
    return dialect.jsonCast(literal);
  }
  if (oid && JSON_OIDS.has(oid)) {
    try {
      const parsed = typeof value === 'string' ? JSON.parse(value) : value;
      return dialect.jsonCast(dialect.stringLiteral(JSON.stringify(parsed)));
    } catch {
      // fall through to a plain string literal
    }
  }
  if (oid && BYTEA_OIDS.has(oid)) {
    return dialect.stringLiteral(String(value));
  }
  return dialect.stringLiteral(String(value));
}

export interface ColumnLike {
  name: string;
  dataTypeID: number;
}

export interface PendingCellEdit {
  pkValues: Record<string, unknown>;
  column: string;
  oldValue: unknown;
  newValue: unknown;
  dataTypeID: number;
}

export function buildUpdateSql(
  dialect: SqlDialect,
  schema: string,
  table: string,
  edit: PendingCellEdit,
  primaryKeys: string[]
): string | null {
  if (primaryKeys.length === 0) return null;
  const setClause = `${dialect.quoteIdent(edit.column)} = ${valueToSqlLiteral(
    edit.newValue,
    edit.dataTypeID,
    dialect
  )}`;
  const whereClause = primaryKeys
    .map((pk) => {
      const value = edit.pkValues[pk];
      if (value === null || value === undefined) {
        return `${dialect.quoteIdent(pk)} IS NULL`;
      }
      return `${dialect.quoteIdent(pk)} = ${valueToSqlLiteral(value, undefined, dialect)}`;
    })
    .join(' AND ');
  return `UPDATE ${dialect.quoteQualified(schema, table)} SET ${setClause} WHERE ${whereClause}`;
}

export function buildRowUpdates(
  dialect: SqlDialect,
  schema: string,
  table: string,
  edits: PendingCellEdit[],
  primaryKeys: string[]
): string[] {
  const byRow = new Map<
    string,
    { pkValues: Record<string, unknown>; columnEdits: PendingCellEdit[] }
  >();
  for (const edit of edits) {
    const key = primaryKeys.map((pk) => `${pk}=${JSON.stringify(edit.pkValues[pk])}`).join('|');
    let entry = byRow.get(key);
    if (!entry) {
      entry = { pkValues: edit.pkValues, columnEdits: [] };
      byRow.set(key, entry);
    }
    entry.columnEdits.push(edit);
  }
  const statements: string[] = [];
  for (const { pkValues, columnEdits } of byRow.values()) {
    if (primaryKeys.length === 0) continue;
    const setClause = columnEdits
      .map(
        (edit) =>
          `${dialect.quoteIdent(edit.column)} = ${valueToSqlLiteral(
            edit.newValue,
            edit.dataTypeID,
            dialect
          )}`
      )
      .join(', ');
    const whereClause = primaryKeys
      .map((pk) => {
        const value = pkValues[pk];
        if (value === null || value === undefined) {
          return `${dialect.quoteIdent(pk)} IS NULL`;
        }
        return `${dialect.quoteIdent(pk)} = ${valueToSqlLiteral(value, undefined, dialect)}`;
      })
      .join(' AND ');
    statements.push(
      `UPDATE ${dialect.quoteQualified(schema, table)} SET ${setClause} WHERE ${whereClause}`
    );
  }
  return statements;
}

export function buildDeleteSql(
  dialect: SqlDialect,
  schema: string,
  table: string,
  row: Record<string, unknown>,
  primaryKeys: string[],
  fields: { name: string; dataTypeID: number }[]
): string {
  const tableIdent = dialect.quoteQualified(schema, table);
  let whereClause = '';

  if (primaryKeys.length > 0) {
    whereClause = primaryKeys
      .map((pk) => {
        const value = row[pk];
        if (value === null || value === undefined) {
          return `${dialect.quoteIdent(pk)} IS NULL`;
        }
        const field = fields.find((f) => f.name === pk);
        return `${dialect.quoteIdent(pk)} = ${valueToSqlLiteral(
          value,
          field?.dataTypeID,
          dialect
        )}`;
      })
      .join(' AND ');
  } else {
    whereClause = fields
      .map((field) => {
        const value = row[field.name];
        if (value === null || value === undefined) {
          return `${dialect.quoteIdent(field.name)} IS NULL`;
        }
        return `${dialect.quoteIdent(field.name)} = ${valueToSqlLiteral(
          value,
          field.dataTypeID,
          dialect
        )}`;
      })
      .join(' AND ');
  }

  if (!whereClause) {
    throw new Error('cannot build delete without primary keys or column values');
  }

  return `DELETE FROM ${tableIdent} WHERE ${whereClause}`;
}

export interface SelectStatementOptions {
  columns?: string[];
  where?: Record<string, unknown>;
  primaryKeys?: string[];
  fields?: { name: string; dataTypeID: number }[];
  limit?: number;
}

/**
 * Build a dialect-aware SELECT statement for a row or an arbitrary column set.
 * `where` values are rendered with `IS NULL` for nullish inputs; when
 * `primaryKeys` is supplied only those keys present in `where` are matched.
 */
export function buildSelectStatement(
  dialect: SqlDialect,
  schema: string,
  table: string,
  options: SelectStatementOptions = {}
): string {
  const { columns, where, primaryKeys, fields, limit } = options;
  const selectList =
    columns && columns.length > 0
      ? columns.map((column) => dialect.quoteIdent(column)).join(', ')
      : '*';
  let sql = `SELECT ${selectList} FROM ${dialect.quoteQualified(schema, table)}`;

  if (where) {
    const keys =
      primaryKeys && primaryKeys.length > 0
        ? primaryKeys.filter((key) => Object.prototype.hasOwnProperty.call(where, key))
        : Object.keys(where);
    if (primaryKeys && primaryKeys.length > 0 && keys.length === 0) {
      throw new Error('no primary key values found in row');
    }
    if (keys.length > 0) {
      const parts = keys.map((key) => {
        const value = where[key];
        if (value === null || value === undefined) {
          return `${dialect.quoteIdent(key)} IS NULL`;
        }
        const oid = fields?.find((field) => field.name === key)?.dataTypeID;
        return `${dialect.quoteIdent(key)} = ${valueToSqlLiteral(value, oid, dialect)}`;
      });
      sql += ` WHERE ${parts.join(' AND ')}`;
    }
  }

  if (limit !== undefined) {
    const parsed = Math.floor(Number(limit));
    if (!Number.isFinite(parsed) || parsed < 1) {
      throw new Error('invalid select limit: ' + String(limit));
    }
    sql += ` LIMIT ${parsed}`;
  }

  return `${sql};`;
}

export function dataTypeToOid(dataType: string): number {
  const type = dataType.toLowerCase();
  if (
    type.includes('int') ||
    type.includes('numeric') ||
    type.includes('float') ||
    type.includes('double') ||
    type.includes('real') ||
    type.includes('decimal')
  ) {
    return 20;
  }
  if (type.includes('bool')) return 16;
  if (type.includes('json')) return 3802;
  return 25;
}

export function buildRuleSql(
  dialect: SqlDialect,
  column: string,
  operator: string,
  value: string,
  oid: number
): string {
  const op = assertFilterOperator(operator);
  const colIdent = dialect.quoteIdent(column);

  if (op === 'IS NULL' || op === 'IS NOT NULL') {
    return `${colIdent} ${op}`;
  }

  if (op === 'LIKE' || op === 'NOT LIKE' || op === 'ILIKE' || op === 'NOT ILIKE') {
    let escaped = value.replace(/'/g, "''");
    if (!escaped.includes('%')) escaped = `%${escaped}%`;
    const effectiveOperator =
      dialect.id === 'mysql' && op.includes('ILIKE') ? op.replace('ILIKE', 'LIKE') : op;
    return `${dialect.textCast(colIdent)} ${effectiveOperator} ${dialect.stringLiteral(escaped)}`;
  }

  if (op === 'IN' || op === 'NOT IN') {
    const parts = value.split(',').map((part) => part.trim());
    const literals = parts.map((part) => {
      if (NUMERIC_OIDS.has(oid)) {
        const numeric = Number(part);
        return Number.isNaN(numeric) ? dialect.stringLiteral(part) : String(numeric);
      }
      if (BOOL_OIDS.has(oid)) {
        return /^(true|t|1|yes|y)$/i.test(part) ? 'TRUE' : 'FALSE';
      }
      return dialect.stringLiteral(part);
    });
    return `${colIdent} ${op} (${literals.join(', ')})`;
  }

  let sqlValue = '';
  if (NUMERIC_OIDS.has(oid)) {
    const numeric = Number(value);
    sqlValue = Number.isNaN(numeric) ? dialect.stringLiteral(value) : String(numeric);
  } else if (BOOL_OIDS.has(oid)) {
    sqlValue = /^(true|t|1|yes|y)$/i.test(value) ? 'TRUE' : 'FALSE';
  } else {
    sqlValue = dialect.stringLiteral(value);
  }

  return `${colIdent} ${op} ${sqlValue}`;
}

export interface FilterRule {
  id: string;
  column: string;
  operator: string;
  value: string;
}

export interface FilterGroup {
  id: string;
  conjunction: 'AND' | 'OR';
  rules: FilterRule[];
}

export function buildFilterGroupsSql(
  dialect: SqlDialect,
  groups: FilterGroup[],
  outerConjunction: 'AND' | 'OR',
  columns: { column_name: string; data_type: string }[],
  oidByColumn?: Map<string, number>
): { sql: string | undefined; label: string } {
  const outer = assertConjunction(outerConjunction);
  const groupSqls: string[] = [];
  const groupLabels: string[] = [];

  for (const group of groups) {
    const groupConjunction = assertConjunction(group.conjunction);
    const ruleSqls: string[] = [];
    const ruleLabels: string[] = [];

    for (const rule of group.rules) {
      if (!rule.column) continue;
      const info = columns.find((c) => c.column_name === rule.column);
      const guessed = info ? dataTypeToOid(info.data_type) : 25;
      const oid = oidByColumn?.get(rule.column) ?? guessed;

      ruleSqls.push(buildRuleSql(dialect, rule.column, rule.operator, rule.value, oid));
      if (rule.operator.toUpperCase() === 'IS NULL' || rule.operator.toUpperCase() === 'IS NOT NULL') {
        ruleLabels.push(`${rule.column} ${rule.operator}`);
      } else {
        ruleLabels.push(`${rule.column} ${rule.operator} ${rule.value}`);
      }
    }

    if (ruleSqls.length > 0) {
      const joined = ruleSqls.join(` ${groupConjunction} `);
      groupSqls.push(ruleSqls.length > 1 ? `(${joined})` : joined);
      const joinedLabels = ruleLabels.join(` ${groupConjunction} `);
      groupLabels.push(ruleLabels.length > 1 ? `(${joinedLabels})` : joinedLabels);
    }
  }

  const sql =
    groupSqls.length > 0
      ? groupSqls.length > 1
        ? groupSqls.join(` ${outer} `)
        : groupSqls[0]
      : undefined;
  const label =
    groupLabels.length > 0
      ? groupLabels.length > 1
        ? groupLabels.join(` ${outer} `)
        : groupLabels[0]
      : '';
  return { sql, label };
}

export interface JoinConfig {
  id: string;
  type: 'INNER JOIN' | 'LEFT JOIN' | 'RIGHT JOIN' | 'FULL JOIN';
  schema: string;
  table: string;
  sourceColumn: string;
  targetColumn: string;
}

export function buildJoinsClause(
  dialect: SqlDialect,
  joins: JoinConfig[],
  mainSchema: string,
  mainTable: string
): string {
  return joins
    .map((join) => {
      const main = dialect.quoteQualified(mainSchema, mainTable);
      const target = dialect.quoteQualified(join.schema, join.table);
      return `${join.type} ${target} ON ${main}.${dialect.quoteIdent(join.sourceColumn)} = ${target}.${dialect.quoteIdent(
        join.targetColumn
      )}`;
    })
    .join(' ');
}

export function isAutoUuidColumn(column: ColumnInfo): boolean {
  const name = column.column_name.toLowerCase();
  const type = column.data_type.toLowerCase();
  if (name !== 'id' && name !== 'uuid') return false;
  const looksTyped = [
    'int',
    'serial',
    'bool',
    'date',
    'time',
    'timestamp',
    'double',
    'float',
    'real',
    'numeric',
    'decimal',
  ].some((part) => type.includes(part));
  if (looksTyped) return false;
  if (column.character_maximum_length !== null && column.character_maximum_length < 32) {
    return false;
  }
  return type.includes('uuid') || type.includes('char') || type.includes('text') || type.includes('string');
}

export function formatColumnValue(value: string, column: ColumnInfo, dialect: SqlDialect): string {
  const trimmed = value.trim();
  const type = column.data_type.toLowerCase();
  const isNull = trimmed === '' || trimmed.toUpperCase() === 'NULL';

  if (isNull) {
    return isAutoUuidColumn(column) ? dialect.uuidExpr() : 'NULL';
  }
  if (type.includes('bool')) {
    return trimmed === '1' || /^(true|t|y|yes)$/i.test(trimmed) ? 'TRUE' : 'FALSE';
  }
  if (
    type.includes('int') ||
    type.includes('num') ||
    type.includes('double') ||
    type.includes('float') ||
    type.includes('dec') ||
    type.includes('real')
  ) {
    const numeric = Number(trimmed);
    return Number.isNaN(numeric) ? 'NULL' : String(numeric);
  }
  if (type.includes('json')) {
    return dialect.jsonCast(dialect.stringLiteral(trimmed));
  }
  return dialect.stringLiteral(trimmed);
}

export function buildInsertSql(
  dialect: SqlDialect,
  schema: string,
  table: string,
  columns: ColumnInfo[],
  data: Record<string, string>,
  enabled: Record<string, boolean>
): string {
  const insertColumns: string[] = [];
  const insertValues: string[] = [];

  for (const column of columns) {
    const name = column.column_name;
    const autoUuid = isAutoUuidColumn(column);
    if (!enabled[name]) {
      if (autoUuid) {
        insertColumns.push(dialect.quoteIdent(name));
        insertValues.push(dialect.uuidExpr());
      }
      continue;
    }
    const value = data[name] ?? '';
    insertColumns.push(dialect.quoteIdent(name));
    if (autoUuid && (value === '' || value.toUpperCase() === 'NULL')) {
      insertValues.push(dialect.uuidExpr());
    } else {
      insertValues.push(formatColumnValue(value, column, dialect));
    }
  }

  const target = dialect.quoteQualified(schema, table);
  if (insertColumns.length === 0) {
    return `INSERT INTO ${target} DEFAULT VALUES;`;
  }
  return `INSERT INTO ${target} (${insertColumns.join(', ')})\nVALUES (${insertValues.join(', ')});`;
}
