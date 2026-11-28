import { bridge } from '@/lib/bridge';
import { isSqlDriver } from '@/lib/dialect';
import { kindOf } from '@/stores/connections.svelte';
import type { ColumnInfo, TableInfo } from '@/types';
import type { SchemaContext } from '@/lib/sqlAutocomplete';

interface ConnectionSchemaCache {
  loaded: boolean;
  failed: boolean;
  schemas: string[];
  tables: TableInfo[];
  columns: Record<string, string[]>;
}

const SEPARATOR = '\u0000';

const caches = $state<Record<string, ConnectionSchemaCache>>({});
const metadataInflight = new Map<string, Promise<SchemaContext>>();
const columnsInflight = new Map<string, Promise<string[]>>();

function valid(value: unknown): value is string {
  return typeof value === 'string' && value.trim().length > 0;
}

function normalize(value: string): string {
  return value.trim().toLowerCase();
}

function keyOf(schema: string, table: string): string {
  return `${normalize(schema)}${SEPARATOR}${normalize(table)}`;
}

function isSqlConnection(connectionId: string): boolean {
  return isSqlDriver(kindOf(connectionId));
}

function emptyCache(): ConnectionSchemaCache {
  return { loaded: false, failed: false, schemas: [], tables: [], columns: {} };
}

function pushUnique(list: string[], value: string): void {
  const needle = normalize(value);
  if (!list.some((item) => normalize(item) === needle)) list.push(value);
}

/** Lazily load schemas and their tables once per connection. Never throws. */
export async function ensureSchemaMetadata(
  connectionId: string | null | undefined
): Promise<SchemaContext> {
  if (!valid(connectionId) || !isSqlConnection(connectionId)) return {};
  const id = connectionId;
  const existing = caches[id];
  if (existing?.loaded) return getSchemaContext(id);
  const pending = metadataInflight.get(id);
  if (pending) return pending;

  const task = (async () => {
    const cache = caches[id] ?? emptyCache();
    caches[id] = cache;
    try {
      const response = await bridge.schema.schemas(id);
      if (response.ok && Array.isArray(response.rows)) {
        cache.schemas = response.rows.filter(valid);
        const batches = await Promise.all(
          cache.schemas.map(async (schema) => {
            try {
              const result = await bridge.schema.tables(id, schema);
              return result.ok && Array.isArray(result.rows) ? result.rows : [];
            } catch {
              return [];
            }
          })
        );
        cache.tables = batches.flat().filter((item) => item && valid(item.table_name));
      } else {
        cache.failed = true;
      }
    } catch {
      cache.failed = true;
    } finally {
      cache.loaded = true;
      metadataInflight.delete(id);
    }
    return getSchemaContext(id);
  })();

  metadataInflight.set(id, task);
  return task;
}

/** Lazily load columns for one table; concurrent tabs share one in-flight call. */
export async function ensureTableColumns(
  connectionId: string | null | undefined,
  schema: string | null | undefined,
  table: string | null | undefined
): Promise<string[]> {
  if (!valid(connectionId) || !valid(schema) || !valid(table)) return [];
  if (!isSqlConnection(connectionId)) return [];
  const id = connectionId;
  const cache = caches[id] ?? emptyCache();
  caches[id] = cache;
  const columnKey = keyOf(schema, table);
  if (columnKey in cache.columns) return cache.columns[columnKey];

  const flightKey = `${id}${SEPARATOR}${columnKey}`;
  const pending = columnsInflight.get(flightKey);
  if (pending) return pending;

  const task = (async () => {
    try {
      const response = await bridge.schema.columns(id, schema, table);
      const names =
        response.ok && Array.isArray(response.rows)
          ? response.rows.map((row) => row.column_name).filter(valid)
          : [];
      cache.columns[columnKey] = names;
      return names;
    } catch {
      cache.columns[columnKey] = [];
      return [];
    } finally {
      columnsInflight.delete(flightKey);
    }
  })();

  columnsInflight.set(flightKey, task);
  return task;
}

/** Snapshot of everything cached so far; safe to call before any metadata exists. */
export function getSchemaContext(connectionId: string | null | undefined): SchemaContext {
  if (!valid(connectionId)) return {};
  const cache = caches[connectionId];
  if (!cache) return {};
  const tables: string[] = [];
  const columns: string[] = [];
  const tableColumns: Record<string, string[]> = {};
  for (const entry of cache.tables) {
    pushUnique(tables, entry.table_name);
    if (valid(entry.table_schema)) {
      pushUnique(tables, `${entry.table_schema}.${entry.table_name}`);
    }
  }
  for (const [key, values] of Object.entries(cache.columns)) {
    const [schemaKey, tableKey] = key.split(SEPARATOR);
    if (!tableKey) continue;
    for (const name of values) pushUnique(columns, name);
    const copy = [...values];
    tableColumns[tableKey] = copy;
    if (schemaKey) tableColumns[`${schemaKey}.${tableKey}`] = copy;
  }
  return { tables, columns, tableColumns };
}

/** Resolve the schema a table belongs to, for callers of `ensureTableColumns`. */
export function schemaForTable(
  connectionId: string | null | undefined,
  table: string | null | undefined
): string | null {
  if (!valid(connectionId) || !valid(table)) return null;
  const cache = caches[connectionId];
  if (!cache) return null;
  const needle = normalize(table);
  const match = cache.tables.find(
    (entry) =>
      normalize(entry.table_name) === needle ||
      normalize(`${entry.table_schema}.${entry.table_name}`) === needle
  );
  return match?.table_schema ?? null;
}

/** Drop cached metadata so the next completion refresh reloads it. */
export function invalidateConnectionSchema(connectionId?: string | null): void {
  if (!valid(connectionId)) return;
  delete caches[connectionId];
  metadataInflight.delete(connectionId);
  const prefix = `${connectionId}${SEPARATOR}`;
  for (const key of [...columnsInflight.keys()]) {
    if (key.startsWith(prefix)) columnsInflight.delete(key);
  }
}
