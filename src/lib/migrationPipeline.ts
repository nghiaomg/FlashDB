/**
 * Pure cross-engine migration planning and schema impact analysis.
 *
 * No UI, i18n or bridge imports: the module can be type-checked in isolation
 * and exercised with plain Node. Dialect objects are accepted structurally,
 * so every SqlDialect from `lib/dialect.ts` is a valid argument.
 */

// ── Engine vocabulary ────────────────────────────────────────────────────

export type MigrationEngineId = 'postgresql' | 'mysql' | 'duckdb' | 'mongodb';

/** Structural subset of SqlDialect required by the migration builders. */
export interface MigrationDialect {
  id: string;
  quoteIdent: (name: string) => string;
  quoteQualified: (schema: string, name: string) => string;
  stringLiteral: (value: string) => string;
}

export interface MigrationColumn {
  name: string;
  sourceType: string;
  nullable?: boolean;
  isPrimaryKey?: boolean;
}

export interface CrossEngineMigrationSpec {
  sourceEngine: MigrationDialect | string;
  targetEngine: MigrationDialect | string;
  targetSchema?: string;
  targetTable: string;
  columns: MigrationColumn[];
  rows: Record<string, unknown>[];
  batchSize?: number;
}

export interface MigrationPlan {
  ddlStatements: string[];
  dataStatements: string[];
  rollbackStatements: string[];
  warnings: string[];
}

const ENGINE_IDS: string[] = ['postgresql', 'mysql', 'duckdb', 'mongodb'];
const SQL_ENGINES: string[] = ['postgresql', 'mysql', 'duckdb'];

function kw(word: string): string {
  return word.toUpperCase();
}

function isBlank(value: string | undefined | null): value is undefined | null {
  return value === undefined || value === null || value.trim() === '';
}

function qi(name: string): string {
  return `"${name.replace(/"/g, '""')}"`;
}

function dedupe(values: string[]): string[] {
  const out: string[] = [];
  for (let i = 0; i < values.length; i += 1) {
    if (out.indexOf(values[i]) === -1) out.push(values[i]);
  }
  return out;
}

/** Normalizes both dialect ids (`postgres`, `postgresql`) and bare strings. */
export function migrationEngineId(engine: MigrationDialect | string): MigrationEngineId {
  const id = typeof engine === 'string' ? engine : engine.id;
  const lower = String(id).trim().toLowerCase();
  if (lower === 'postgres' || lower === 'postgresql' || lower === 'pg') return 'postgresql';
  if (lower === 'mysql' || lower === 'mariadb') return 'mysql';
  if (lower === 'duckdb' || lower === 'duck') return 'duckdb';
  if (lower === 'mongodb' || lower === 'mongo') return 'mongodb';
  throw new Error('unsupported migration engine: ' + String(id));
}

function isSqlEngine(id: MigrationEngineId): boolean {
  return SQL_ENGINES.indexOf(id) !== -1;
}

// ── Type normalization and mapping ───────────────────────────────────────

interface NormalizedType {
  category: string;
  length: number | null;
  precision: number | null;
  scale: number | null;
  raw: string;
}

function parseArgs(text: string): { length: number | null; precision: number | null; scale: number | null } {
  const inner = /\(([^)]*)\)/.exec(text);
  if (!inner) return { length: null, precision: null, scale: null };
  const parts = inner[1].split(',');
  const first = Number(String(parts[0]).trim());
  const second = parts.length > 1 ? Number(String(parts[1]).trim()) : NaN;
  return {
    length: isFinite(first) && first > 0 ? Math.floor(first) : null,
    precision: isFinite(first) && first > 0 ? Math.floor(first) : null,
    scale: isFinite(second) && second >= 0 ? Math.floor(second) : null,
  };
}

function normalizeType(sourceType: string): NormalizedType {
  const raw = String(sourceType ?? '').trim();
  const lower = raw.toLowerCase();
  const args = parseArgs(lower);
  const base = lower
    .replace(/\([^)]*\)/g, '')
    .replace(/\[\]/g, '')
    .replace(/\s+/g, ' ')
    .trim();

  let category = base;
  if (base === 'int' || base === 'int4' || base === 'integer') category = 'integer';
  else if (base === 'int8' || base === 'bigint') category = 'bigint';
  else if (base === 'int2' || base === 'smallint') category = 'integer';
  else if (base === 'serial') category = 'integer';
  else if (base === 'bigserial') category = 'bigint';
  else if (base === 'bool' || base === 'boolean' || base === 'tinyint') category = 'boolean';
  else if (base === 'uuid') category = 'uuid';
  else if (base === 'jsonb' || base === 'json' || base === 'object' || base === 'bson') category = 'json';
  else if (base === 'timestamptz' || base.indexOf('timestamp with time zone') !== -1) {
    category = 'timestamptz';
  } else if (base === 'timestamp' || base === 'datetime') category = 'timestamp';
  else if (base === 'date') category = 'date';
  else if (base === 'time') category = 'time';
  else if (
    base === 'bytea' ||
    base === 'blob' ||
    base === 'binary' ||
    base === 'varbinary' ||
    base === 'binData'
  ) {
    category = 'binary';
  } else if (
    base === 'numeric' ||
    base === 'decimal' ||
    base === 'dec' ||
    base === 'double' ||
    base === 'double precision' ||
    base === 'float' ||
    base === 'real'
  ) {
    category = 'numeric';
  } else if (
    base === 'text' ||
    base === 'varchar' ||
    base === 'character varying' ||
    base === 'char' ||
    base === 'character' ||
    base === 'string'
  ) {
    category = 'text';
  }
  return {
    category,
    length: args.length,
    precision: args.precision,
    scale: args.scale,
    raw,
  };
}

const SQL_MAPS: Record<string, Record<string, string>> = {
  postgresql: {
    uuid: 'UUID',
    json: 'JSONB',
    boolean: 'BOOLEAN',
    integer: 'INTEGER',
    bigint: 'BIGINT',
    numeric: 'NUMERIC',
    timestamp: 'TIMESTAMP',
    timestamptz: 'TIMESTAMPTZ',
    date: 'DATE',
    time: 'TIME',
    binary: 'BYTEA',
    text: 'TEXT',
  },
  mysql: {
    uuid: 'CHAR(36)',
    json: 'JSON',
    boolean: 'TINYINT(1)',
    integer: 'INT',
    bigint: 'BIGINT',
    numeric: 'DECIMAL',
    timestamp: 'DATETIME',
    timestamptz: 'DATETIME',
    date: 'DATE',
    time: 'TIME',
    binary: 'BLOB',
    text: 'TEXT',
  },
  duckdb: {
    uuid: 'UUID',
    json: 'JSON',
    boolean: 'BOOLEAN',
    integer: 'INTEGER',
    bigint: 'BIGINT',
    numeric: 'DECIMAL',
    timestamp: 'TIMESTAMP',
    timestamptz: 'TIMESTAMPTZ',
    date: 'DATE',
    time: 'TIME',
    binary: 'BLOB',
    text: 'VARCHAR',
  },
  mongodb: {
    uuid: 'string',
    json: 'object',
    boolean: 'bool',
    integer: 'int',
    bigint: 'long',
    numeric: 'double',
    timestamp: 'date',
    timestamptz: 'date',
    date: 'date',
    time: 'string',
    binary: 'binData',
    text: 'string',
  },
};

/**
 * Maps one source type onto a target engine type. Unknown types fall back to
 * TEXT / VARCHAR for SQL targets and `string` for MongoDB.
 */
export function mapColumnTypeAcrossEngines(
  sourceType: string,
  sourceEngine: MigrationDialect | string,
  targetEngine: MigrationDialect | string
): string {
  // Source id is validated even though mapping is driven by the target.
  migrationEngineId(sourceEngine);
  const target = migrationEngineId(targetEngine);
  const normalized = normalizeType(sourceType);
  const table = SQL_MAPS[target];
  const mapped = table[normalized.category] ?? (target === 'mongodb' ? 'string' : table.text);

  if (normalized.category === 'text' && normalized.length !== null && target !== 'mongodb') {
    if (target === 'postgresql') return `${kw('varchar')}(${normalized.length})`;
    if (target === 'mysql') return `VARCHAR(${normalized.length})`;
  }
  if (normalized.category === 'numeric' && normalized.precision !== null && target !== 'mongodb') {
    const scale = normalized.scale === null ? 0 : normalized.scale;
    return `${mapped}(${normalized.precision}, ${scale})`;
  }
  return mapped;
}

function mappingWarnings(sourceType: string, target: MigrationEngineId): string[] {
  const normalized = normalizeType(sourceType);
  const out: string[] = [];
  if (!SQL_MAPS[target] || SQL_MAPS[target][normalized.category] === undefined) {
    out.push('unmapped type ' + qi(normalized.raw || sourceType) + ' falls back to text');
  }
  if (normalized.category === 'timestamptz' && target === 'mysql') {
    out.push('timezone information is lost for ' + kw('timestamp') + ' on mysql');
  }
  if (normalized.category === 'uuid' && target === 'mysql') {
    out.push('uuid is stored as char(36) on mysql');
  }
  if (normalized.category === 'binary' && target === 'mongodb') {
    out.push('binary values require base64 encoding for mongodb');
  }
  if (normalized.category === 'json' && target === 'mysql') {
    out.push('json values are validated by mysql on insert');
  }
  return out;
}

// ── Value rendering ──────────────────────────────────────────────────────

function jsonText(value: unknown): string {
  try {
    return JSON.stringify(value) ?? 'null';
  } catch {
    return 'null';
  }
}

function sqlValue(
  value: unknown,
  category: string,
  target: MigrationEngineId,
  engine: MigrationDialect
): string {
  if (value === null || value === undefined) return kw('null');
  if (typeof value === 'boolean') {
    if (target === 'mysql') return value ? '1' : '0';
    return value ? kw('true') : kw('false');
  }
  if (typeof value === 'number') {
    return isFinite(value) ? String(value) : kw('null');
  }
  if (typeof value === 'object') {
    const literal = engine.stringLiteral(jsonText(value));
    if (target === 'postgresql' && category === 'json') {
      return `${literal}::jsonb`;
    }
    return literal;
  }
  const text = String(value);
  if (target === 'postgresql' && category === 'json') {
    return `${engine.stringLiteral(text)}::jsonb`;
  }
  if (category === 'binary' && target === 'postgresql') {
    return `${kw('decode')}(${engine.stringLiteral(text)}, ${engine.stringLiteral('hex')})`;
  }
  return engine.stringLiteral(text);
}

function mongoValue(value: unknown): unknown {
  if (value === null || value === undefined) return null;
  if (typeof value === 'number') return isFinite(value) ? value : null;
  if (typeof value === 'object') return value;
  return String(value);
}

function targetQualified(spec: CrossEngineMigrationSpec, engine: MigrationDialect): string {
  return isBlank(spec.targetSchema)
    ? engine.quoteIdent(spec.targetTable)
    : engine.quoteQualified(spec.targetSchema, spec.targetTable);
}

// ── Migration plan ───────────────────────────────────────────────────────

/** Produces DDL, batched data statements and a rollback script for a migration. */
export function buildCrossEngineMigrationPlan(spec: CrossEngineMigrationSpec): MigrationPlan {
  if (isBlank(spec.targetTable)) throw new Error('target table is required');
  if (!spec.columns || spec.columns.length === 0) throw new Error('migration requires columns');
  const target = migrationEngineId(spec.targetEngine);
  const engine = spec.targetEngine;
  const engineLike: MigrationDialect =
    typeof engine === 'string'
      ? {
          id: engine,
          quoteIdent: qi,
          quoteQualified: (schema: string, name: string) => `${qi(schema)}.${qi(name)}`,
          stringLiteral: (value: string) => `'${value.replace(/'/g, "''")}'`,
        }
      : engine;

  const targetName = targetQualified(spec, engineLike);
  const warnings: string[] = [];
  for (const column of spec.columns) {
    if (isBlank(column.name)) throw new Error('column name is required');
    for (const warning of mappingWarnings(column.sourceType, target)) warnings.push(warning);
  }
  if (!isSqlEngine(target)) {
    warnings.push('mongodb target is schema-less; no ddl emitted');
  }

  const ddlStatements: string[] = [];
  const rollbackStatements: string[] = [];
  if (isSqlEngine(target)) {
    const defs: string[] = [];
    const primaryKeys: string[] = [];
    for (const column of spec.columns) {
      const type = mapColumnTypeAcrossEngines(column.sourceType, spec.sourceEngine, target);
      let definition = `${engineLike.quoteIdent(column.name)} ${type}`;
      if (column.nullable === false || column.isPrimaryKey) {
        definition += ` ${kw('not')} ${kw('null')}`;
      }
      defs.push(definition);
      if (column.isPrimaryKey) primaryKeys.push(column.name);
    }
    if (primaryKeys.length > 0) {
      defs.push(`${kw('primary')} ${kw('key')} (${primaryKeys.map(engineLike.quoteIdent).join(', ')})`);
    }
    ddlStatements.push(
      `${kw('create')} ${kw('table')} ${kw('if')} ${kw('not')} ${kw('exists')} ${targetName} (\n  ${defs.join(',\n  ')}\n);`
    );
    rollbackStatements.push(`${kw('drop')} ${kw('table')} ${kw('if')} ${kw('exists')} ${targetName};`);
  } else {
    const database = isBlank(spec.targetSchema) ? '' : spec.targetSchema.trim();
    rollbackStatements.push(
      jsonText({
        database,
        collection: spec.targetTable,
        operation: 'dropCollection',
      })
    );
  }

  const dataStatements: string[] = [];
  const batchSize = Math.max(1, Math.floor(Number(spec.batchSize) || 100));
  const rows = spec.rows ?? [];
  const columnNames = spec.columns.map((column) => column.name);

  if (isSqlEngine(target)) {
    const columnList = columnNames.map(engineLike.quoteIdent).join(', ');
    for (let offset = 0; offset < rows.length; offset += batchSize) {
      const batch = rows.slice(offset, offset + batchSize);
      const tuples: string[] = [];
      for (const row of batch) {
        const values: string[] = [];
        for (const column of spec.columns) {
          const category = normalizeType(column.sourceType).category;
          values.push(sqlValue(row[column.name], category, target, engineLike));
        }
        tuples.push(`(${values.join(', ')})`);
      }
      dataStatements.push(
        `${kw('insert')} ${kw('into')} ${targetName} (${columnList}) ${kw('values')} ${tuples.join(', ')};`
      );
    }
  } else {
    const database = isBlank(spec.targetSchema) ? '' : spec.targetSchema.trim();
    for (let offset = 0; offset < rows.length; offset += batchSize) {
      const batch = rows.slice(offset, offset + batchSize);
      const documents = batch.map((row) => {
        const document: Record<string, unknown> = {};
        for (const column of spec.columns) document[column.name] = mongoValue(row[column.name]);
        return document;
      });
      dataStatements.push(
        jsonText({ database, collection: spec.targetTable, operation: 'insertMany', documents })
      );
    }
  }

  return {
    ddlStatements,
    dataStatements,
    rollbackStatements,
    warnings: dedupe(warnings),
  };
}

// ── Dependency / destructive impact analysis ─────────────────────────────

export interface ImpactForeignKey {
  constraintName: string;
  fromTable: string;
  fromColumn: string;
  toTable: string;
  toColumn: string;
  onDelete?: string;
}

export interface ImpactView {
  name: string;
  definitionSql: string;
}

export interface ImpactTrigger {
  name: string;
  tableName: string;
}

export interface ImpactIndex {
  name: string;
  tableName: string;
  definitionSql?: string;
}

export interface ImpactGraph {
  targetTable: string;
  targetColumn?: string;
  foreignKeys: ImpactForeignKey[];
  views: ImpactView[];
  triggers: ImpactTrigger[];
  /** Optional index inventory; indexes are reported with kind INDEX. */
  indexes?: ImpactIndex[];
}

export type ImpactKind = 'FK' | 'VIEW' | 'TRIGGER' | 'INDEX';
export type ImpactRisk = 'none' | 'warn' | 'critical';

export interface ImpactDependent {
  kind: ImpactKind;
  name: string;
  detail: string;
}

export interface ObjectImpactAnalysis {
  riskLevel: ImpactRisk;
  dependents: ImpactDependent[];
  recommendedOrder: string[];
}

function bareName(name: string): string {
  const text = String(name ?? '').trim();
  const dot = text.lastIndexOf('.');
  return dot === -1 ? text : text.slice(dot + 1);
}

function sameName(left: string, right: string): boolean {
  return bareName(left).toLowerCase() === bareName(right).toLowerCase();
}

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function mentions(text: string, name: string): boolean {
  if (isBlank(name)) return false;
  return new RegExp(
    `(^|[^a-z0-9_])${escapeRegExp(bareName(name))}([^a-z0-9_]|$)`,
    'i'
  ).test(String(text ?? ''));
}

interface RankedForeignKey {
  fk: ImpactForeignKey;
  depth: number;
}

/** Computes direct and transitive blast radius for a DROP or ALTER target. */
export function analyzeObjectImpact(graph: ImpactGraph): ObjectImpactAnalysis {
  if (isBlank(graph.targetTable)) throw new Error('target table is required');
  const target = graph.targetTable.trim();
  const targetColumn = graph.targetColumn ? graph.targetColumn.trim() : '';
  const foreignKeys = graph.foreignKeys ?? [];
  const views = graph.views ?? [];
  const triggers = graph.triggers ?? [];
  const indexes = graph.indexes ?? [];

  const affected: string[] = [bareName(target).toLowerCase()];
  const frontier: { name: string; depth: number }[] = [{ name: bareName(target), depth: 0 }];
  const ranked: RankedForeignKey[] = [];
  const seenConstraints: string[] = [];

  while (frontier.length > 0) {
    const current = frontier.shift() as { name: string; depth: number };
    for (const fk of foreignKeys) {
      if (!sameName(fk.toTable, current.name)) continue;
      if (seenConstraints.indexOf(fk.constraintName) === -1) {
        seenConstraints.push(fk.constraintName);
        ranked.push({ fk, depth: current.depth + 1 });
      }
      const from = bareName(fk.fromTable).toLowerCase();
      if (affected.indexOf(from) === -1) {
        affected.push(from);
        frontier.push({ name: bareName(fk.fromTable), depth: current.depth + 1 });
      }
    }
  }

  const dependents: ImpactDependent[] = [];
  const order: string[] = [];

  for (const view of views) {
    const text = `${view.name} ${view.definitionSql}`;
    if (!mentions(text, target)) continue;
    if (targetColumn && !mentions(text, targetColumn)) continue;
    dependents.push({
      kind: 'VIEW',
      name: view.name,
      detail: 'definition references ' + qi(bareName(target)),
    });
    order.push(`${kw('drop')} ${kw('view')} ${kw('if')} ${kw('exists')} ${qi(view.name)};`);
  }

  for (const trigger of triggers) {
    if (!sameName(trigger.tableName, target)) continue;
    dependents.push({
      kind: 'TRIGGER',
      name: trigger.name,
      detail: 'declared on ' + qi(bareName(trigger.tableName)),
    });
    order.push(
      `${kw('drop')} ${kw('trigger')} ${kw('if')} ${kw('exists')} ${qi(trigger.name)} ${kw('on')} ${qi(bareName(trigger.tableName))};`
    );
  }

  for (const index of indexes) {
    if (!sameName(index.tableName, target)) continue;
    const text = `${index.name} ${index.definitionSql ?? ''}`;
    if (targetColumn && index.definitionSql && !mentions(index.definitionSql, targetColumn)) continue;
    dependents.push({
      kind: 'INDEX',
      name: index.name,
      detail: 'defined on ' + qi(bareName(index.tableName)),
    });
    order.push(`${kw('drop')} ${kw('index')} ${kw('if')} ${kw('exists')} ${qi(index.name)};`);
  }

  ranked.sort((a, b) => b.depth - a.depth);
  for (const rankedFk of ranked) {
    const fk = rankedFk.fk;
    const columnMatch =
      !targetColumn || sameName(fk.toColumn, targetColumn) || sameName(fk.fromColumn, targetColumn);
    if (!columnMatch) continue;
    const action = isBlank(fk.onDelete) ? '' : ` ${kw('on')} ${kw('delete')} ${String(fk.onDelete).toUpperCase()}`;
    dependents.push({
      kind: 'FK',
      name: fk.constraintName,
      detail:
        (rankedFk.depth > 1 ? 'transitive ' : '') +
        `${qi(bareName(fk.fromTable))}.${qi(bareName(fk.fromColumn))} -> ${qi(bareName(fk.toTable))}.${qi(bareName(fk.toColumn))}${action}`,
    });
    order.push(
      `${kw('alter')} ${kw('table')} ${qi(bareName(fk.fromTable))} ${kw('drop')} ${kw('constraint')} ${kw('if')} ${kw('exists')} ${qi(fk.constraintName)};`
    );
  }

  let riskLevel: ImpactRisk = 'none';
  if (dependents.length > 0) {
    const hasDirectFk = ranked.some(
      (item) => item.depth === 1 &&
        (!targetColumn ||
          sameName(item.fk.toColumn, targetColumn) ||
          sameName(item.fk.fromColumn, targetColumn))
    );
    const hasView = dependents.some((item) => item.kind === 'VIEW');
    riskLevel = hasDirectFk || hasView ? 'critical' : 'warn';
  }

  order.push(
    targetColumn
      ? `${kw('alter')} ${kw('table')} ${qi(bareName(target))} ${kw('drop')} ${kw('column')} ${qi(targetColumn)};`
      : `${kw('drop')} ${kw('table')} ${kw('if')} ${kw('exists')} ${qi(bareName(target))};`
  );

  return { riskLevel, dependents, recommendedOrder: order };
}
