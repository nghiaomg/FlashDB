/**
 * Pure FK-aware relational seed generator. No imports, no randomness from
 * global state: identical seeds always produce identical data and SQL.
 */

export type SeedValueKind =
  | 'uuid'
  | 'email'
  | 'full_name'
  | 'phone'
  | 'ipv4'
  | 'iso_date'
  | 'decimal'
  | 'boolean'
  | 'json'
  | 'enum';

export interface SeedForeignKey {
  column: string;
  refTable: string;
  refColumn: string;
}

export interface SeedColumnSpec {
  name: string;
  kind?: SeedValueKind | string;
  nullable?: boolean;
  isPrimaryKey?: boolean;
  enumValues?: string[];
  min?: number;
  max?: number;
  references?: { table: string; column: string };
}

export interface SeedTableSpec {
  name: string;
  columns: SeedColumnSpec[];
  foreignKeys?: SeedForeignKey[];
  rows?: number;
}

export interface SeedDataResult {
  tables: Record<string, Record<string, unknown>[]>;
  insertSql: string[];
}

const BATCH_SIZE = 100;

const FIRST_NAMES = ['alex', 'bailey', 'casey', 'devon', 'emily', 'fiona', 'gabriel', 'hana'];
const LAST_NAMES = ['nguyen', 'smith', 'tran', 'johnson', 'le', 'williams', 'pham', 'brown'];
const DOMAINS = ['example.com', 'sample.net', 'test.org'];

/** Deterministic linear-congruential PRNG over unsigned 32-bit state. */
function makeRandom(seed: number): () => number {
  let state = (Math.floor(Number(seed) || 0) >>> 0) || 1;
  return () => {
    state = (state * 1664525 + 1013904223) >>> 0;
    return state / 4294967296;
  };
}

function q(value: string): string {
  return '"' + String(value).replace(/"/g, '""') + '"';
}

function lit(value: unknown): string {
  if (value === null || value === undefined) return 'NULL';
  if (typeof value === 'boolean') return value ? 'TRUE' : 'FALSE';
  if (typeof value === 'number') return isFinite(value) ? String(value) : 'NULL';
  if (typeof value === 'object') return "'" + JSON.stringify(value).replace(/'/g, "''") + "'";
  return "'" + String(value).replace(/'/g, "''") + "'";
}

function pick<T>(items: T[], random: () => number): T {
  return items[Math.floor(random() * items.length) % items.length];
}

/**
 * Orders tables so referenced parents come first. Cycles are reported and
 * their members are appended in input order, never reordered unsafely.
 */
export function topologicalSortTables(tables: SeedTableSpec[]): { order: string[]; hasCycle: boolean } {
  const names: string[] = [];
  for (let i = 0; i < tables.length; i += 1) {
    if (names.indexOf(tables[i].name) === -1) names.push(tables[i].name);
  }
  const edges: Record<string, string[]> = {};
  for (let i = 0; i < names.length; i += 1) edges[names[i]] = [];
  for (let i = 0; i < tables.length; i += 1) {
    const table = tables[i];
    for (const fk of table.foreignKeys ?? []) {
      if (fk.refTable === table.name) continue;
      if (names.indexOf(fk.refTable) === -1) continue;
      if (edges[table.name].indexOf(fk.refTable) === -1) edges[table.name].push(fk.refTable);
    }
  }

  const order: string[] = [];
  const state: Record<string, number> = {};
  let hasCycle = false;
  const visit = (name: string, stack: string[]): void => {
    if (state[name] === 2) return;
    if (state[name] === 1) {
      hasCycle = true;
      return;
    }
    state[name] = 1;
    const deps = edges[name] ?? [];
    for (let i = 0; i < deps.length; i += 1) visit(deps[i], stack.concat([name]));
    state[name] = 2;
    order.push(name);
  };
  for (let i = 0; i < names.length; i += 1) visit(names[i], []);

  for (let i = 0; i < names.length; i += 1) {
    if (order.indexOf(names[i]) === -1) order.push(names[i]);
  }
  return { order, hasCycle };
}

function generateValue(
  column: SeedColumnSpec,
  index: number,
  random: () => number
): unknown {
  const kind = String(column.kind ?? 'text').toLowerCase();
  if (kind === 'uuid') {
    const hex = '0123456789abcdef';
    let out = '';
    for (let i = 0; i < 32; i += 1) out += hex.charAt(Math.floor(random() * 16));
    return `${out.slice(0, 8)}-${out.slice(8, 12)}-${out.slice(12, 16)}-${out.slice(16, 20)}-${out.slice(20)}`;
  }
  if (kind === 'email' || column.name.toLowerCase().indexOf('email') !== -1) {
    return `${pick(FIRST_NAMES, random)}.${index + 1}@${pick(DOMAINS, random)}`;
  }
  if (kind === 'full_name' || column.name.toLowerCase().indexOf('name') !== -1) {
    return `${pick(FIRST_NAMES, random)} ${pick(LAST_NAMES, random)}`;
  }
  if (kind === 'phone') return '+1-555-01' + ('0' + String(index % 100)).slice(-2);
  if (kind === 'ipv4') {
    const octet = () => 1 + Math.floor(random() * 254);
    return `${octet()}.${octet()}.${octet()}.${octet()}`;
  }
  if (kind === 'iso_date') {
    const start = Date.UTC(2024, 0, 1);
    const day = Math.floor(random() * 365);
    return new Date(start + day * 86400000).toISOString().slice(0, 10);
  }
  if (kind === 'decimal') {
    const low = column.min === undefined ? 1 : column.min;
    const high = column.max === undefined ? 1000 : column.max;
    const value = low + random() * (high - low);
    return Math.round(value * 100) / 100;
  }
  if (kind === 'boolean') return random() > 0.5;
  if (kind === 'json') {
    return { key: pick(FIRST_NAMES, random), value: Math.floor(random() * 1000) };
  }
  if (kind === 'enum' && column.enumValues && column.enumValues.length > 0) {
    return pick(column.enumValues, random);
  }
  if (column.isPrimaryKey) return index + 1;
  const low = column.min === undefined ? 1 : column.min;
  const high = column.max === undefined ? 1000000 : column.max;
  return `${column.name}_${low + Math.floor(random() * Math.max(1, high - low))}`;
}

/**
 * Generates parent rows before children and fills every FK column strictly
 * from the parent primary-key pool that was produced in this run.
 */
export function generateRelationalSeedData(
  tables: SeedTableSpec[],
  rowsPerTable: number,
  seed = 42
): SeedDataResult {
  const random = makeRandom(seed);
  const count = Math.max(0, Math.floor(Number(rowsPerTable) || 0));
  const sorted = topologicalSortTables(tables);
  const byName: Record<string, SeedTableSpec> = {};
  for (let i = 0; i < tables.length; i += 1) byName[tables[i].name] = tables[i];

  const data: Record<string, Record<string, unknown>[]> = {};
  const pools: Record<string, Record<string, unknown[]>> = {};

  for (const name of sorted.order) {
    const table = byName[name];
    const rows: Record<string, unknown>[] = [];
    const total = table.rows === undefined ? count : Math.max(0, Math.floor(Number(table.rows) || 0));
    const fkByColumn: Record<string, SeedForeignKey> = {};
    for (const fk of table.foreignKeys ?? []) fkByColumn[fk.column] = fk;

    for (let index = 0; index < total; index += 1) {
      const row: Record<string, unknown> = {};
      for (const column of table.columns) {
        const fk = column.references
          ? { column: column.name, refTable: column.references.table, refColumn: column.references.column }
          : fkByColumn[column.name];
        if (fk) {
          const parentPool = pools[fk.refTable] && pools[fk.refTable][fk.refColumn];
          row[column.name] = parentPool && parentPool.length > 0 ? pick(parentPool, random) : null;
        } else {
          row[column.name] = generateValue(column, index, random);
        }
      }
      rows.push(row);
    }

    data[name] = rows;
    const columns: Record<string, unknown[]> = {};
    for (const column of table.columns) columns[column.name] = [];
    for (const row of rows) {
      for (const column of table.columns) columns[column.name].push(row[column.name]);
    }
    pools[name] = columns;
  }

  const insertSql: string[] = [];
  for (const name of sorted.order) {
    const rows = data[name] ?? [];
    const table = byName[name];
    if (!table || rows.length === 0) continue;
    const columns = table.columns.map((column) => column.name);
    const columnList = columns.map(q).join(', ');
    for (let offset = 0; offset < rows.length; offset += BATCH_SIZE) {
      const batch = rows.slice(offset, offset + BATCH_SIZE);
      const tuples: string[] = [];
      for (const row of batch) {
        tuples.push('(' + columns.map((column) => lit(row[column])).join(', ') + ')');
      }
      insertSql.push(`INSERT INTO ${q(name)} (${columnList}) VALUES ${tuples.join(', ')};`);
    }
  }

  return { tables: data, insertSql };
}

/** Serializes generated rows as a portable JSON document. */
export function seedDataToJson(data: Record<string, Record<string, unknown>[]>): string {
  return JSON.stringify(data, null, 2);
}
