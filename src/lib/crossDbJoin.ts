import type { SqlDialect } from '@/lib/dialect';

export interface CrossDbDataset {
  alias: string;
  columns: string[];
  rows: Record<string, unknown>[];
}

type InferredType = 'boolean' | 'bigint' | 'double' | 'timestamp' | 'json' | 'varchar';

const BATCH_SIZE = 500;
const ISO_DATE = /^\d{4}-\d{2}-\d{2}([T ]\d{2}:\d{2}(:\d{2}(\.\d+)?)?(Z|[+-]\d{2}:\d{2})?)?$/;

function quoteIdent(name: string): string {
  return `"${name.replace(/"/g, '""')}"`;
}

function isObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value) && !(value instanceof Date);
}

function inferType(values: unknown[]): InferredType {
  const present = values.filter((value) => value !== null && value !== undefined);
  if (present.length === 0) return 'varchar';
  if (present.every((value) => typeof value === 'boolean')) return 'boolean';
  if (present.every((value) => typeof value === 'number')) {
    return present.every((value) => Number.isInteger(value)) ? 'bigint' : 'double';
  }
  if (present.every((value) => value instanceof Date || (typeof value === 'string' && ISO_DATE.test(value.trim())))) {
    return 'timestamp';
  }
  if (present.some((value) => Array.isArray(value) || isObject(value))) return 'json';
  return 'varchar';
}

function escapeSingle(value: string): string {
  return value.replace(/'/g, "''");
}

function toLiteral(value: unknown, type: InferredType): string {
  if (value === null || value === undefined) return 'NULL';
  if (typeof value === 'boolean') return value ? 'true' : 'false';
  if (typeof value === 'number') return Number.isFinite(value) ? String(value) : 'NULL';
  if (typeof value === 'bigint') return value.toString();
  if (value instanceof Date) {
    return Number.isNaN(value.getTime()) ? 'NULL' : `'${escapeSingle(value.toISOString().slice(0, 19).replace('T', ' '))}'`;
  }
  if (Array.isArray(value) || isObject(value)) {
    return `CAST('${escapeSingle(JSON.stringify(value))}' AS JSON)`;
  }
  const text = String(value);
  if (type === 'timestamp' && ISO_DATE.test(text.trim())) {
    return `'${escapeSingle(new Date(text).toISOString().slice(0, 19).replace('T', ' '))}'`;
  }
  return `'${escapeSingle(text)}'`;
}

/**
 * Build a self-contained DuckDB script: one temp table per source tab, batched
 * inserts of its result rows, then the caller's cross-database join query.
 */
export function buildCrossDbDuckDbScript(
  datasets: CrossDbDataset[],
  joinSql: string
): string {
  const chunks: string[] = [];
  for (const dataset of datasets) {
    if (!dataset || typeof dataset.alias !== 'string' || !dataset.alias.trim()) continue;
    const table = quoteIdent(dataset.alias.trim());
    const names = Array.isArray(dataset.columns)
      ? dataset.columns.filter((name): name is string => typeof name === 'string' && name.length > 0)
      : [];
    if (names.length === 0) continue;
    const rows = Array.isArray(dataset.rows) ? dataset.rows : [];
    const types = new Map<string, InferredType>();
    for (const name of names) {
      types.set(name, inferType(rows.map((row) => row?.[name])));
    }
    const ddl = names.map((name) => `${quoteIdent(name)} ${types.get(name)}`).join(', ');
    chunks.push(`CREATE TEMP TABLE ${table} (${ddl});`);
    for (let offset = 0; offset < rows.length; offset += BATCH_SIZE) {
      const batch = rows.slice(offset, offset + BATCH_SIZE);
      const values = batch
        .map((row) => `(${names.map((name) => toLiteral(row?.[name], types.get(name) ?? 'varchar')).join(', ')})`)
        .join(',\n  ');
      chunks.push(`INSERT INTO ${table} (${names.map(quoteIdent).join(', ')}) VALUES\n  ${values};`);
    }
  }
  const query = typeof joinSql === 'string' ? joinSql.trim() : '';
  if (query) chunks.push(query);
  return `${chunks.join('\n\n')}\n`;
}

/** Dialect name is unused by DuckDB staging; kept for callers that carry one. */
export function duckDbDialect(dialect?: SqlDialect): string {
  return dialect?.id ?? 'duckdb';
}
