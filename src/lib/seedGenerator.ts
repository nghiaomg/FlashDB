import { dialectFor, type SqlDialect } from '@/lib/dialect';
import { buildInsertSql } from '@/lib/sqlBuilders';
import type { ColumnInfo, Driver } from '@/types';

export interface SeedColumn {
  name: string;
  dataType: string;
  nullable?: boolean;
}

const FIRST = ['alice', 'bao', 'chi', 'dung', 'emma', 'frank', 'giau', 'hung'];
const LAST = ['nguyen', 'tran', 'le', 'pham', 'smith', 'brown', 'davis', 'wilson'];

function mulberry32(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let result = state;
    result = Math.imul(result ^ (result >>> 15), result | 1);
    result ^= result + Math.imul(result ^ (result >>> 7), result | 61);
    return ((result ^ (result >>> 14)) >>> 0) / 4294967296;
  };
}

function hex(random: () => number, length: number): string {
  let out = '';
  while (out.length < length) out += Math.floor(random() * 16).toString(16);
  return out.slice(0, length);
}

function uuid(random: () => number): string {
  const body = hex(random, 32);
  return `${body.slice(0, 8)}-${body.slice(8, 12)}-4${body.slice(13, 16)}-a${body.slice(17, 20)}-${body.slice(20, 32)}`;
}

function title(value: string): string {
  return value.replace(/\b\w/g, (char) => char.toUpperCase());
}

function pick<T>(random: () => number, values: T[]): T {
  return values[Math.floor(random() * values.length)];
}

function generateValue(column: SeedColumn, index: number, random: () => number, nullable: boolean): unknown {
  const name = column.name.toLowerCase();
  const type = column.dataType.toLowerCase();
  if (nullable && random() < 0.08) return null;
  if (name.includes('uuid') || type.includes('uuid')) return uuid(random);
  if (name.includes('email')) {
    return `${pick(random, FIRST)}.${pick(random, LAST)}${index}@example.com`;
  }
  if (name.includes('phone') || name.includes('mobile')) {
    return `+1-555-${String(Math.floor(random() * 900) + 100)}-${String(Math.floor(random() * 9000) + 1000)}`;
  }
  if (name.includes('name') || name.includes('full')) {
    return `${title(pick(random, FIRST))} ${title(pick(random, LAST))}`;
  }
  if (type.includes('bool')) return random() > 0.5;
  if (type.includes('int')) return Math.floor(random() * 10000) + index;
  if (type.includes('num') || type.includes('double') || type.includes('float') || type.includes('dec')) {
    return Math.round(random() * 100000) / 100;
  }
  if (type.includes('time') || type.includes('date')) {
    const ms = Date.UTC(2024, 0, 1) + Math.floor(random() * 365 * 24 * 3600 * 1000);
    return new Date(ms).toISOString();
  }
  if (type.includes('json')) {
    return JSON.stringify({ id: index, active: random() > 0.5, score: Math.floor(random() * 100) });
  }
  return `value-${index}-${hex(random, 6)}`;
}

/** Deterministic seed rows: the same columns/count/seed always produce identical values. */
export function generateSeedRows(
  columns: SeedColumn[],
  rowCount: number,
  seed = 42
): Record<string, unknown>[] {
  const safeColumns = Array.isArray(columns)
    ? columns.filter((column) => column && typeof column.name === 'string' && column.name.length > 0)
    : [];
  const count = Math.max(0, Math.min(10000, Math.trunc(Number.isFinite(rowCount) ? rowCount : 0)));
  const random = mulberry32(Number.isFinite(seed) ? seed : 42);
  const rows: Record<string, unknown>[] = [];
  for (let index = 0; index < count; index += 1) {
    const row: Record<string, unknown> = {};
    for (const column of safeColumns) {
      row[column.name] = generateValue(column, index, random, column.nullable === true);
    }
    rows.push(row);
  }
  return rows;
}

function asColumnInfo(column: SeedColumn, index: number): ColumnInfo {
  return {
    column_name: column.name,
    data_type: column.dataType,
    is_nullable: column.nullable ? 'YES' : 'NO',
    column_default: null,
    character_maximum_length: null,
    ordinal_position: index + 1,
  };
}

/** Build dialect-quoted INSERT statements from generated seed rows. */
export function buildSeedInsertSql(
  columns: SeedColumn[],
  rowCount: number,
  seed: number | undefined,
  schema: string,
  table: string,
  driver: Driver | string | SqlDialect = 'duckdb'
): string {
  const dialect = typeof driver === 'object' ? driver : dialectFor(driver);
  const safeColumns = Array.isArray(columns) ? columns : [];
  const rows = generateSeedRows(safeColumns, rowCount, seed);
  const infos = safeColumns.map(asColumnInfo);
  const enabled = Object.fromEntries(safeColumns.map((column) => [column.name, true]));
  return rows
    .map((row) => {
      const data = Object.fromEntries(
        safeColumns.map((column) => [column.name, row[column.name] === null ? 'NULL' : String(row[column.name])])
      );
      return buildInsertSql(dialect, schema, table, infos, data, enabled);
    })
    .join('\n');
}
