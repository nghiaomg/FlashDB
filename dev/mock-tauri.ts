import type {
  ColumnInfo,
  ConnectionConfig,
  IndexInfo,
  QueryField,
  TableInfo,
} from '../src/types';

/**
 * Dev-only mock of the Rust backend. The page installs
 * `window.__TAURI_INTERNALS__` before the renderer boots, so the real UI runs
 * in a plain browser. Every command is appended to `window.__mockLog`; call
 * `window.__mockReset()` from the console to restore the seeded fixtures.
 */

interface MockLogEntry {
  command: string;
  args: Record<string, unknown>;
  at: string;
}

interface FileSave {
  fileName: string;
  content: string;
}

interface MockTable {
  schema: string;
  name: string;
  type: string;
  columns: ColumnInfo[];
  primaryKeys: string[];
  indexes: IndexInfo[];
  rows: Record<string, unknown>[];
}

interface MockDataset {
  schemas: string[];
  tables: MockTable[];
}

type Handler = (args: Record<string, unknown>) => unknown;

declare global {
  interface Window {
    __mockLog: MockLogEntry[];
    __mockFileSaves: FileSave[];
    __mockReset: () => void;
  }
}

const STORE_KEY = 'flashdb:mock-store';
const NOW = 1_760_000_000_000;

const CONNECTIONS: ConnectionConfig[] = [
  {
    id: 'mock-postgres',
    name: 'App Postgres',
    driver: 'postgres',
    host: 'localhost',
    port: 5432,
    database: 'app_dev',
    user: 'postgres',
    password: '',
    ssl: false,
    env: 'local',
    connectionTimeoutMillis: 5000,
    statementTimeout: 30000,
  },
  {
    id: 'mock-mysql',
    name: 'Shop MySQL',
    driver: 'mysql',
    host: 'localhost',
    port: 3306,
    database: 'app',
    user: 'root',
    password: '',
    ssl: false,
    env: 'dev',
    connectionTimeoutMillis: 5000,
    statementTimeout: 30000,
  },
  {
    id: 'mock-duckdb',
    name: 'Analytics DuckDB',
    driver: 'duckdb',
    host: 'localhost',
    port: 0,
    database: ':memory:',
    user: '',
    password: '',
    ssl: false,
    env: 'staging',
    connectionTimeoutMillis: 5000,
    statementTimeout: 30000,
  },
  {
    id: 'mock-mongo',
    name: 'Events MongoDB',
    driver: 'mongodb',
    host: 'localhost',
    port: 27017,
    database: 'analytics',
    user: '',
    password: '',
    ssl: false,
    env: 'local',
    connectionTimeoutMillis: 5000,
    statementTimeout: 30000,
  },
  {
    id: 'mock-redis',
    name: 'Cache Redis',
    driver: 'redis',
    host: 'localhost',
    port: 6379,
    database: '0',
    user: '',
    password: '',
    ssl: false,
    env: 'dev',
    connectionTimeoutMillis: 5000,
    statementTimeout: 30000,
  },
];

const DEFAULT_SNIPPETS = [
  {
    id: 'snip-default-tables-size',
    name: 'Top 20 largest tables',
    folder: 'schema',
    sql: '-- Top 20 largest tables by total size\nSELECT\n  schemaname,\n  relname,\n  pg_size_pretty(pg_total_relation_size(relid)) AS total_size\nFROM pg_stat_user_tables\nORDER BY pg_total_relation_size(relid) DESC\nLIMIT 20;',
    description: 'Quickly find heavy tables in a database.',
    createdAt: NOW,
    updatedAt: NOW,
  },
  {
    id: 'snip-default-active-queries',
    name: 'Currently running queries',
    folder: 'monitor',
    sql: '-- Currently running queries (with duration in seconds)\nSELECT pid, now() - query_start AS duration, state, query\nFROM pg_stat_activity\nWHERE state IS NOT NULL\nORDER BY duration DESC;',
    description: 'Inspect long-running queries blocking your app.',
    createdAt: NOW,
    updatedAt: NOW,
  },
  {
    id: 'snip-default-kill',
    name: 'Kill query by pid',
    folder: 'monitor',
    sql: '-- Replace <pid> with the target process id\nSELECT pg_cancel_backend(<pid>);\n-- Forceful termination if cancel does not work:\n-- SELECT pg_terminate_backend(<pid>);',
    description: 'Cancel a running query without restarting the server.',
    createdAt: NOW,
    updatedAt: NOW,
  },
  {
    id: 'snip-default-explain',
    name: 'EXPLAIN ANALYZE wrapper',
    folder: 'debug',
    sql: '-- Paste your query below\nEXPLAIN (ANALYZE, BUFFERS, FORMAT TEXT)\nSELECT 1;',
    description: 'Standard EXPLAIN ANALYZE for performance debugging.',
    createdAt: NOW,
    updatedAt: NOW,
  },
  {
    id: 'snip-default-locks',
    name: 'Active locks',
    folder: 'monitor',
    sql: '-- Lock contention\nSELECT blocked_locks.pid AS blocked_pid, blocking_locks.pid AS blocking_pid\nFROM pg_catalog.pg_locks blocked_locks\nJOIN pg_catalog.pg_locks blocking_locks ON blocking_locks.pid != blocked_locks.pid\nWHERE NOT blocked_locks.granted;',
    description: 'Find which query is blocking another.',
    createdAt: NOW,
    updatedAt: NOW,
  },
];

const SEED_STORE: Record<string, unknown> = {
  connections: CONNECTIONS,
  activeConnectionId: null,
  snippets: DEFAULT_SNIPPETS,
  'preferences.theme': 'light',
  'preferences.language': 'en',
  'preferences.queryHistory': [],
  'preferences.deleteHistory': [],
  'preferences.renameHistory': [],
  'preferences.sidebarWidth': 280,
  'preferences.sidebarHeight': 220,
};

type ColumnSpec = [
  name: string,
  type: string,
  nullable: 'YES' | 'NO',
  defaultValue?: string | null,
  maxLength?: number | null,
];

function columns(specs: ColumnSpec[]): ColumnInfo[] {
  return specs.map(([column_name, data_type, is_nullable, column_default, length], index) => ({
    column_name,
    data_type,
    is_nullable,
    column_default: column_default ?? null,
    character_maximum_length: length ?? null,
    ordinal_position: index + 1,
  }));
}

function indexes(...definitions: Array<[string, string]>): IndexInfo[] {
  return definitions.map(([indexname, indexdef]) => ({ indexname, indexdef }));
}

const POSTGRES: MockDataset = {
  schemas: ['public', 'analytics'],
  tables: [
    {
      schema: 'public',
      name: 'users',
      type: 'BASE TABLE',
      columns: columns([
        ['id', 'integer', 'NO', "nextval('users_id_seq'::regclass)"],
        ['name', 'text', 'NO'],
        ['email', 'text', 'NO'],
        ['is_active', 'boolean', 'NO', 'true'],
        ['created_at', 'timestamp', 'NO', 'now()'],
      ]),
      primaryKeys: ['id'],
      indexes: indexes(
        ['users_pkey', 'CREATE UNIQUE INDEX users_pkey ON public.users USING btree (id)'],
        ['users_email_key', 'CREATE UNIQUE INDEX users_email_key ON public.users USING btree (email)']
      ),
      rows: [
        {
          id: 1,
          name: 'Alice Nguyen',
          email: 'alice@example.com',
          is_active: true,
          created_at: '2026-09-01 09:12:00',
        },
        {
          id: 2,
          name: 'Bao Tran',
          email: 'bao@example.com',
          is_active: true,
          created_at: '2026-09-03 14:20:00',
        },
        {
          id: 3,
          name: 'Chi Le',
          email: 'chi@example.com',
          is_active: false,
          created_at: '2026-09-12 08:05:00',
        },
      ],
    },
    {
      schema: 'public',
      name: 'orders',
      type: 'BASE TABLE',
      columns: columns([
        ['id', 'integer', 'NO', "nextval('orders_id_seq'::regclass)"],
        ['user_id', 'integer', 'NO'],
        ['status', 'text', 'NO', "'pending'"],
        ['total', 'numeric', 'NO', '0'],
        ['created_at', 'timestamp', 'NO', 'now()'],
      ]),
      primaryKeys: ['id'],
      indexes: indexes(
        ['orders_pkey', 'CREATE UNIQUE INDEX orders_pkey ON public.orders USING btree (id)'],
        ['orders_user_id_idx', 'CREATE INDEX orders_user_id_idx ON public.orders USING btree (user_id)']
      ),
      rows: [
        {
          id: 1,
          user_id: 1,
          status: 'paid',
          total: '120.50',
          created_at: '2026-09-15 10:00:00',
        },
        {
          id: 2,
          user_id: 2,
          status: 'pending',
          total: '89.00',
          created_at: '2026-09-16 11:30:00',
        },
        {
          id: 3,
          user_id: 1,
          status: 'paid',
          total: '42.00',
          created_at: '2026-09-18 16:45:00',
        },
      ],
    },
    {
      schema: 'public',
      name: 'events',
      type: 'BASE TABLE',
      columns: columns([
        ['id', 'bigint', 'NO', "nextval('events_id_seq'::regclass)"],
        ['event_name', 'text', 'NO'],
        ['payload', 'jsonb', 'YES'],
        ['occurred_at', 'timestamptz', 'NO', 'now()'],
      ]),
      primaryKeys: ['id'],
      indexes: indexes(
        ['events_pkey', 'CREATE UNIQUE INDEX events_pkey ON public.events USING btree (id)']
      ),
      rows: [
        {
          id: '9001',
          event_name: 'user.login',
          payload: { browser: 'Firefox', ok: true },
          occurred_at: '2026-09-20 08:00:00+00',
        },
        {
          id: '9002',
          event_name: 'order.paid',
          payload: { order_id: 3, amount: '42.00' },
          occurred_at: '2026-09-20 09:15:00+00',
        },
        {
          id: '9003',
          event_name: 'user.logout',
          payload: { idle_minutes: 12 },
          occurred_at: '2026-09-20 10:40:00+00',
        },
      ],
    },
    {
      schema: 'public',
      name: 'recent_orders',
      type: 'VIEW',
      columns: columns([
        ['id', 'integer', 'YES'],
        ['status', 'text', 'YES'],
        ['total', 'numeric', 'YES'],
      ]),
      primaryKeys: [],
      indexes: [],
      rows: [
        { id: 1, status: 'paid', total: '120.50' },
        { id: 3, status: 'paid', total: '42.00' },
      ],
    },
    {
      schema: 'analytics',
      name: 'page_views',
      type: 'BASE TABLE',
      columns: columns([
        ['id', 'integer', 'NO'],
        ['path', 'text', 'NO'],
        ['views', 'integer', 'NO', '0'],
      ]),
      primaryKeys: ['id'],
      indexes: indexes(
        ['page_views_pkey', 'CREATE UNIQUE INDEX page_views_pkey ON analytics.page_views USING btree (id)']
      ),
      rows: [
        { id: 1, path: '/', views: 1240 },
        { id: 2, path: '/pricing', views: 386 },
        { id: 3, path: '/docs', views: 921 },
      ],
    },
  ],
};

const MYSQL: MockDataset = {
  schemas: ['app', 'shop'],
  tables: [
    {
      schema: 'app',
      name: 'customers',
      type: 'BASE TABLE',
      columns: columns([
        ['id', 'int', 'NO', undefined],
        ['name', 'varchar', 'NO', undefined, 120],
        ['email', 'varchar', 'YES', undefined, 190],
        ['city', 'varchar', 'YES', undefined, 80],
        ['signed_up_at', 'datetime', 'NO'],
        ['lifetime_value', 'decimal', 'NO', '0.00'],
        ['notes', 'text', 'YES'],
      ]),
      primaryKeys: ['id'],
      indexes: indexes(
        ['PRIMARY', 'ALTER TABLE `app`.`customers` ADD PRIMARY KEY (`id`)'],
        ['idx_customers_name', 'CREATE INDEX `idx_customers_name` ON `app`.`customers` (`name`)']
      ),
      rows: [
        {
          id: 1,
          name: 'Customer One',
          email: 'one@example.com',
          city: 'Hanoi',
          signed_up_at: '2026-08-01 10:00:00',
          lifetime_value: '120.00',
          notes: null,
        },
        {
          id: 2,
          name: 'Customer Two',
          email: 'two@example.com',
          city: 'Da Nang',
          signed_up_at: '2026-08-04 11:30:00',
          lifetime_value: '250.50',
          notes: 'priority',
        },
        {
          id: 3,
          name: 'Customer Three',
          email: 'three@example.com',
          city: null,
          signed_up_at: '2026-08-09 09:15:00',
          lifetime_value: '0.00',
          notes: null,
        },
      ],
    },
    {
      schema: 'app',
      name: 'orders',
      type: 'BASE TABLE',
      columns: columns([
        ['id', 'int', 'NO'],
        ['customer_id', 'int', 'NO'],
        ['status', 'varchar', 'NO', undefined, 32],
        ['amount', 'decimal', 'NO', '0.00'],
        ['placed_at', 'datetime', 'NO'],
      ]),
      primaryKeys: ['id'],
      indexes: indexes(['PRIMARY', 'ALTER TABLE `app`.`orders` ADD PRIMARY KEY (`id`)']),
      rows: [
        {
          id: 1,
          customer_id: 1,
          status: 'shipped',
          amount: '60.00',
          placed_at: '2026-09-02 09:00:00',
        },
        {
          id: 2,
          customer_id: 2,
          status: 'pending',
          amount: '250.50',
          placed_at: '2026-09-05 15:20:00',
        },
      ],
    },
    {
      schema: 'shop',
      name: 'products',
      type: 'BASE TABLE',
      columns: columns([
        ['id', 'int', 'NO'],
        ['sku', 'varchar', 'NO', undefined, 40],
        ['title', 'varchar', 'NO', undefined, 160],
        ['price', 'decimal', 'NO', '0.00'],
        ['stock', 'int', 'NO', '0'],
      ]),
      primaryKeys: ['id'],
      indexes: indexes(
        ['PRIMARY', 'ALTER TABLE `shop`.`products` ADD PRIMARY KEY (`id`)'],
        ['uniq_products_sku', 'CREATE UNIQUE INDEX `uniq_products_sku` ON `shop`.`products` (`sku`)']
      ),
      rows: [
        { id: 1, sku: 'KB-01', title: 'Mechanical Keyboard', price: '89.00', stock: 14 },
        { id: 2, sku: 'MS-02', title: 'Wireless Mouse', price: '35.00', stock: 42 },
      ],
    },
  ],
};

const DUCKDB: MockDataset = {
  schemas: ['main'],
  tables: [
    {
      schema: 'main',
      name: 'events',
      type: 'BASE TABLE',
      columns: columns([
        ['id', 'bigint', 'NO'],
        ['event_type', 'varchar', 'NO'],
        ['ok', 'boolean', 'NO'],
        ['payload', 'json', 'YES'],
        ['occurred_at', 'timestamp', 'NO'],
      ]),
      primaryKeys: ['id'],
      indexes: [],
      rows: [
        {
          id: '1',
          event_type: 'click',
          ok: true,
          payload: { target: 'cta' },
          occurred_at: '2026-09-20 08:00:00',
        },
        {
          id: '2',
          event_type: 'view',
          ok: true,
          payload: { path: '/docs' },
          occurred_at: '2026-09-20 08:01:00',
        },
        {
          id: '3',
          event_type: 'error',
          ok: false,
          payload: { code: 500 },
          occurred_at: '2026-09-20 08:02:00',
        },
      ],
    },
    {
      schema: 'main',
      name: 'metrics',
      type: 'BASE TABLE',
      columns: columns([
        ['metric', 'varchar', 'NO'],
        ['value', 'double', 'NO'],
        ['captured_at', 'timestamp', 'NO'],
      ]),
      primaryKeys: [],
      indexes: [],
      rows: [
        { metric: 'cpu', value: 0.42, captured_at: '2026-09-20 08:00:00' },
        { metric: 'memory', value: 0.71, captured_at: '2026-09-20 08:00:00' },
        { metric: 'rps', value: 128.0, captured_at: '2026-09-20 08:00:00' },
      ],
    },
  ],
};

const MONGO: MockDataset = {
  schemas: ['admin', 'analytics'],
  tables: [
    {
      schema: 'analytics',
      name: 'users',
      type: 'COLLECTION',
      columns: columns([
        ['_id', 'objectId', 'NO'],
        ['name', 'string', 'NO'],
        ['email', 'string', 'NO'],
        ['plan', 'string', 'YES'],
        ['created_at', 'date', 'NO'],
      ]),
      primaryKeys: ['_id'],
      indexes: indexes(
        ['_id_', '{\n  "key": { "_id": 1 },\n  "name": "_id_",\n  "unique": true\n}'],
        ['email_1', '{\n  "key": { "email": 1 },\n  "name": "email_1",\n  "unique": true\n}']
      ),
      rows: [
        {
          _id: '66f1a0c2f1c2b3a4d5e6f701',
          name: 'Alice Nguyen',
          email: 'alice@example.com',
          plan: 'pro',
          created_at: '2026-09-01T09:12:00Z',
        },
        {
          _id: '66f1a0c2f1c2b3a4d5e6f702',
          name: 'Bao Tran',
          email: 'bao@example.com',
          plan: 'free',
          created_at: '2026-09-03T14:20:00Z',
        },
        {
          _id: '66f1a0c2f1c2b3a4d5e6f703',
          name: 'Chi Le',
          email: 'chi@example.com',
          plan: null,
          created_at: '2026-09-12T08:05:00Z',
        },
      ],
    },
    {
      schema: 'analytics',
      name: 'events',
      type: 'COLLECTION',
      columns: columns([
        ['_id', 'objectId', 'NO'],
        ['type', 'string', 'NO'],
        ['payload', 'object', 'YES'],
        ['at', 'date', 'NO'],
      ]),
      primaryKeys: ['_id'],
      indexes: indexes(
        ['_id_', '{\n  "key": { "_id": 1 },\n  "name": "_id_",\n  "unique": true\n}'],
        ['type_1_at_-1', '{\n  "key": { "type": 1, "at": -1 },\n  "name": "type_1_at_-1"\n}']
      ),
      rows: [
        {
          _id: '66f1a1000000000000000001',
          type: 'user.login',
          payload: { browser: 'Firefox', ok: true },
          at: '2026-09-20T08:00:00Z',
        },
        {
          _id: '66f1a1000000000000000002',
          type: 'order.paid',
          payload: { order_id: 3, amount: 42 },
          at: '2026-09-20T09:15:00Z',
        },
      ],
    },
  ],
};

const REDIS: MockDataset = {
  schemas: ['db0', 'db1'],
  tables: [
    {
      schema: 'db0',
      name: 'user:1',
      type: 'KEY',
      columns: columns([
        ['field', 'string', 'NO'],
        ['value', 'string', 'NO'],
      ]),
      primaryKeys: [],
      indexes: [],
      rows: [
        { field: 'name', value: 'Alice Nguyen' },
        { field: 'email', value: 'alice@example.com' },
        { field: 'role', value: 'admin' },
      ],
    },
    {
      schema: 'db0',
      name: 'session:abc123',
      type: 'KEY',
      columns: columns([['value', 'string', 'NO']]),
      primaryKeys: [],
      indexes: [],
      rows: [{ value: 'user=1;role=admin' }],
    },
    {
      schema: 'db0',
      name: 'queue:jobs',
      type: 'KEY',
      columns: columns([
        ['index', 'integer', 'NO'],
        ['value', 'string', 'NO'],
      ]),
      primaryKeys: [],
      indexes: [],
      rows: [
        { index: 0, value: '{"job":"send-email","to":"alice@example.com"}' },
        { index: 1, value: '{"job":"rebuild-index"}' },
      ],
    },
    {
      schema: 'db0',
      name: 'metrics:daily',
      type: 'KEY',
      columns: columns([
        ['member', 'string', 'NO'],
        ['score', 'double', 'NO'],
      ]),
      primaryKeys: [],
      indexes: [],
      rows: [
        { member: 'views', score: 1280 },
        { member: 'orders', score: 42 },
      ],
    },
  ],
};

const DATASETS: Record<string, MockDataset> = {
  'mock-postgres': POSTGRES,
  'mock-mysql': MYSQL,
  'mock-duckdb': DUCKDB,
  'mock-mongo': MONGO,
  'mock-redis': REDIS,
};

const TYPE_OIDS: Record<string, number> = {
  int: 23,
  integer: 23,
  bigint: 20,
  smallint: 21,
  numeric: 1700,
  decimal: 1700,
  boolean: 16,
  bool: 16,
  text: 25,
  varchar: 1043,
  char: 1042,
  timestamp: 1114,
  timestamptz: 1184,
  datetime: 1114,
  date: 1082,
  time: 1083,
  json: 114,
  jsonb: 3802,
  double: 701,
  real: 700,
};

function loadStore(): Record<string, unknown> {
  const raw = localStorage.getItem(STORE_KEY);
  if (!raw) return structuredClone(SEED_STORE);
  try {
    return { ...structuredClone(SEED_STORE), ...(JSON.parse(raw) as Record<string, unknown>) };
  } catch {
    return structuredClone(SEED_STORE);
  }
}

let persistedStore = loadStore();

function persistStore(): void {
  localStorage.setItem(STORE_KEY, JSON.stringify(persistedStore));
}

function storeGet(key: string): unknown {
  return key in persistedStore ? persistedStore[key] : null;
}

function storeSet(key: string, value: unknown): void {
  persistedStore[key] = value;
  persistStore();
}

function storeDelete(key: string): void {
  delete persistedStore[key];
  persistStore();
}

function asString(value: unknown): string {
  return typeof value === 'string' ? value : '';
}

function asNumber(value: unknown, fallback: number): number {
  const number = typeof value === 'number' ? value : Number(value);
  return Number.isFinite(number) ? number : fallback;
}

function connectionConfig(id: string): ConnectionConfig | undefined {
  const list = (storeGet('connections') as ConnectionConfig[] | null) ?? [];
  return list.find((config) => config.id === id);
}

function datasetFor(connectionId: string): MockDataset | undefined {
  return DATASETS[connectionId];
}

function serverVersion(driver: string): string {
  if (driver === 'mysql') return 'MySQL 8.4.2 (mock)';
  if (driver === 'duckdb') return 'DuckDB v1.1.3 (mock)';
  if (driver === 'mongodb') return 'MongoDB 7.0.14 (mock)';
  if (driver === 'redis') return 'Redis 7.4.1 (mock)';
  return 'PostgreSQL 16.3 (mock)';
}

function fail(error: string): { ok: false; error: string } {
  return { ok: false, error };
}

function typeOid(connectionId: string, column: ColumnInfo): number {
  if (connectionId === 'mock-mysql') return 0;
  return TYPE_OIDS[column.data_type.toLowerCase()] ?? 25;
}

function fieldsFor(connectionId: string, table: MockTable): QueryField[] {
  return table.columns.map((column) => ({
    name: column.column_name,
    dataTypeID: typeOid(connectionId, column),
  }));
}

function findTable(
  dataset: MockDataset,
  schema: string,
  table: string
): MockTable | undefined {
  return dataset.tables.find((item) => item.schema === schema && item.name === table);
}

function parseQualified(input: string): { schema?: string; table: string } {
  const parts = input
    .trim()
    .split('.')
    .map((part) =>
      part
        .trim()
        .replace(/^[`"]/, '')
        .replace(/[`"]$/, '')
        .replace(/``/g, '`')
        .replace(/""/g, '"')
    );
  if (parts.length >= 2) return { schema: parts[parts.length - 2], table: parts[parts.length - 1] };
  return { table: parts[0] ?? '' };
}

/** Find a table by a qualified or bare name, preferring the supplied schema. */
function resolveTable(
  dataset: MockDataset,
  input: string,
  preferredSchema?: string
): MockTable | undefined {
  const parsed = parseQualified(input);
  if (parsed.schema) return findTable(dataset, parsed.schema, parsed.table);
  return (
    (preferredSchema ? findTable(dataset, preferredSchema, parsed.table) : undefined) ??
    dataset.tables.find((item) => item.name === parsed.table)
  );
}

function splitTopLevel(text: string): string[] {
  const parts: string[] = [];
  let current = '';
  let depth = 0;
  let quote: string | null = null;
  for (let i = 0; i < text.length; i++) {
    const char = text[i];
    if (quote) {
      current += char;
      if (char === '\\') {
        current += text[i + 1] ?? '';
        i++;
      } else if (char === quote) {
        quote = null;
      }
      continue;
    }
    if (char === "'" || char === '"' || char === '`') {
      quote = char;
      current += char;
      continue;
    }
    if (char === '(') depth++;
    if (char === ')') depth = Math.max(0, depth - 1);
    if (char === ',' && depth === 0) {
      parts.push(current);
      current = '';
      continue;
    }
    current += char;
  }
  if (current.trim()) parts.push(current);
  return parts;
}

function parseLiteral(raw: string): unknown {
  let value = raw
    .trim()
    .replace(/;+\s*$/, '')
    .trim();
  value = value.replace(/::[A-Za-z_][A-Za-z_0-9 ]*$/i, '').trim();
  if (/^null$/i.test(value)) return null;
  if (/^true$/i.test(value)) return true;
  if (/^false$/i.test(value)) return false;
  if (value.startsWith("'") && value.endsWith("'")) {
    return value
      .slice(1, -1)
      .replace(/''/g, "'")
      .replace(/\\'/g, "'")
      .replace(/\\\\/g, '\\');
  }
  if (/^-?\d+(\.\d+)?$/.test(value)) return Number(value);
  return value;
}

function likeToRegExp(pattern: string): RegExp {
  const escaped = pattern.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  return new RegExp(`^${escaped.replace(/%/g, '.*').replace(/_/g, '.')}$`, 'i');
}

function rowMatches(row: Record<string, unknown>, where: string | undefined): boolean {
  if (!where || !where.trim()) return true;
  const matches = [
    ...where.matchAll(
      /(?:"([^"]+)"|`([^`]+)`|([A-Za-z_][A-Za-z_0-9]*))\s*(IS NOT NULL|IS NULL|NOT ILIKE|ILIKE|NOT LIKE|LIKE|=|!=|<>|>=|<=|>|<)\s*(?:'((?:[^']|'')*)'|([^\s)]+))?/gi
    ),
  ];
  if (matches.length === 0) return true;
  return matches.every((match) => {
    const column = match[1] ?? match[2] ?? match[3];
    const operator = match[4].toUpperCase();
    const raw = match[5] !== undefined ? match[5].replace(/''/g, "'") : match[6];
    const current = row[column];
    if (operator === 'IS NULL') return current === null || current === undefined;
    if (operator === 'IS NOT NULL') return current !== null && current !== undefined;
    if (raw === undefined) return true;
    const literal = match[5] !== undefined ? raw : parseLiteral(raw);
    if (operator === 'ILIKE' || operator === 'LIKE' || operator === 'NOT LIKE' || operator === 'NOT ILIKE') {
      const positive = operator === 'ILIKE' || operator === 'LIKE';
      const matched = likeToRegExp(String(literal)).test(String(current ?? ''));
      return positive ? matched : !matched;
    }
    if (operator === '=') return String(current) === String(literal);
    if (operator === '!=' || operator === '<>') return String(current) !== String(literal);
    if (typeof current === 'number' && typeof literal === 'number') {
      if (operator === '>') return current > literal;
      if (operator === '<') return current < literal;
      if (operator === '>=') return current >= literal;
      if (operator === '<=') return current <= literal;
    }
    return true;
  });
}

function filterRows(
  rows: Record<string, unknown>[],
  where: string | undefined
): Record<string, unknown>[] {
  return where ? rows.filter((row) => rowMatches(row, where)) : [...rows];
}

function orderRows(
  rows: Record<string, unknown>[],
  orderBy: string | undefined,
  orderDir: string | undefined
): Record<string, unknown>[] {
  if (!orderBy) return rows;
  const column = parseQualified(orderBy).table;
  const direction = (orderDir ?? 'ASC').toUpperCase() === 'DESC' ? -1 : 1;
  return [...rows].sort((left, right) => {
    const a = left[column];
    const b = right[column];
    if (a === b) return 0;
    if (a === null || a === undefined) return 1;
    if (b === null || b === undefined) return -1;
    if (typeof a === 'number' && typeof b === 'number') return (a - b) * direction;
    return String(a).localeCompare(String(b)) * direction;
  });
}

function applyUpdate(dataset: MockDataset, sql: string): number {
  const match =
    /UPDATE\s+((?:[`"]?[A-Za-z_0-9$]+[`"]?\.)?[`"]?[A-Za-z_0-9$]+[`"]?)\s+SET\s+([\s\S]+?)\s+WHERE\s+([\s\S]+?)\s*$/i.exec(
      sql.trim()
    );
  if (!match) return 0;
  const table = resolveTable(dataset, match[1]);
  if (!table) return 0;
  const assignments = splitTopLevel(match[2]).map((assignment) => {
    const parsed = /^(.+?)\s*=\s*([\s\S]+)$/.exec(assignment.trim());
    if (!parsed) return null;
    return { column: parseQualified(parsed[1]).table, value: parseLiteral(parsed[2]) };
  });
  const updates = assignments.filter(
    (item): item is { column: string; value: unknown } => item !== null
  );
  let affected = 0;
  for (const row of table.rows) {
    if (!rowMatches(row, match[3])) continue;
    for (const update of updates) row[update.column] = update.value;
    affected++;
  }
  return affected;
}

function applyDelete(dataset: MockDataset, sql: string): number {
  const match =
    /DELETE\s+FROM\s+((?:[`"]?[A-Za-z_0-9$]+[`"]?\.)?[`"]?[A-Za-z_0-9$]+[`"]?)(?:\s+WHERE\s+([\s\S]+?))?\s*$/i.exec(
      sql.trim()
    );
  if (!match) return 0;
  const table = resolveTable(dataset, match[1]);
  if (!table) return 0;
  const before = table.rows.length;
  table.rows = table.rows.filter((row) => !rowMatches(row, match[2]));
  return before - table.rows.length;
}

function applyInsert(dataset: MockDataset, sql: string): number {
  const match =
    /INSERT\s+INTO\s+((?:[`"]?[A-Za-z_0-9$]+[`"]?\.)?[`"]?[A-Za-z_0-9$]+[`"]?)\s*\(([\s\S]+?)\)\s*VALUES\s*\(([\s\S]+?)\)\s*$/i.exec(
      sql.trim()
    );
  if (!match) return 0;
  const table = resolveTable(dataset, match[1]);
  if (!table) return 0;
  const names = splitTopLevel(match[2]).map((name) => parseQualified(name).table);
  const values = splitTopLevel(match[3]).map(parseLiteral);
  const row: Record<string, unknown> = {};
  for (const column of table.columns) {
    const index = names.indexOf(column.column_name);
    if (index >= 0) {
      row[column.column_name] = values[index];
      continue;
    }
    if (table.primaryKeys.includes(column.column_name)) {
      const numericIds = table.rows
        .map((item) => Number(item[column.column_name]))
        .filter((value) => Number.isFinite(value));
      row[column.column_name] = numericIds.length > 0 ? Math.max(...numericIds) + 1 : 1;
      continue;
    }
    if (/^'.*'$/.test(column.column_default ?? '')) {
      row[column.column_name] = parseLiteral(column.column_default ?? '');
      continue;
    }
    if (/^-?\d+(\.\d+)?$/.test(column.column_default ?? '')) {
      row[column.column_name] = Number(column.column_default);
      continue;
    }
    if (/^true$/i.test(column.column_default ?? '')) {
      row[column.column_name] = true;
      continue;
    }
    if (/^false$/i.test(column.column_default ?? '')) {
      row[column.column_name] = false;
      continue;
    }
    row[column.column_name] = null;
  }
  table.rows.push(row);
  return 1;
}

function applyStatement(dataset: MockDataset, sql: string): number | null {
  const text = sql.trim().replace(/;+\s*$/, '').trim();
  if (/^UPDATE\b/i.test(text)) return applyUpdate(dataset, text);
  if (/^INSERT\b/i.test(text)) return applyInsert(dataset, text);
  if (/^DELETE\b/i.test(text)) return applyDelete(dataset, text);
  return null;
}

function diagnosticsResult(sql: string): Record<string, unknown>[] | null {
  const text = sql.toLowerCase();
  if (text.includes('pg_extension') && text.includes('pg_stat_statements')) {
    return [{ enabled: true }];
  }
  if (text.includes('information_schema.columns') && text.includes('total_exec_time')) {
    return [{ column_name: 'total_exec_time' }];
  }
  if (text.includes('from pg_stat_statements')) {
    return [
      {
        Calls: 1420,
        'Total Time (ms)': 5120.42,
        'Mean Time (ms)': 3.61,
        Rows: 9800,
        'Query Template': 'SELECT * FROM public.orders WHERE status = $1',
      },
      {
        Calls: 88,
        'Total Time (ms)': 2450.9,
        'Mean Time (ms)': 27.85,
        Rows: 120,
        'Query Template': 'SELECT * FROM public.events ORDER BY occurred_at DESC',
      },
    ];
  }
  if (text.includes('blocked_locks')) {
    return [
      {
        'Blocked PID': 8421,
        'Blocked User': 'app_reader',
        'Blocked Query': 'SELECT * FROM public.orders FOR UPDATE',
        'Blocking PID': 8390,
        'Blocking User': 'app_writer',
        'Blocking Query': 'UPDATE public.orders SET status = $1 WHERE id = $2',
        'Lock Mode': 'ShareLock',
        'Wait Time': '00:00:12',
      },
    ];
  }
  if (text.includes('from pg_locks')) {
    return [
      {
        PID: 8390,
        User: 'app_writer',
        'Lock Type': 'relation',
        'Lock Mode': 'RowExclusiveLock',
        Granted: true,
        'Active Query': 'UPDATE public.orders SET status = $1 WHERE id = $2',
      },
    ];
  }
  if (text.includes('pg_stat_activity')) {
    return [
      {
        PID: 8421,
        User: 'app_reader',
        'Client IP': '10.0.0.14',
        Duration: '00:00:12',
        State: 'active',
        Query: 'SELECT * FROM public.orders FOR UPDATE',
      },
      {
        PID: 8455,
        User: 'analytics',
        'Client IP': '10.0.0.21',
        Duration: '00:00:02',
        State: 'active',
        Query: 'SELECT count(*) FROM analytics.page_views',
      },
    ];
  }
  if (text.includes('pg_stat_user_tables')) {
    return [
      {
        Schema: 'public',
        'Table Name': 'events',
        'Total Size': '23 MB',
        'Table Size': '19 MB',
        'Index Size': '4 MB',
        'Row Estimate': 128400,
      },
      {
        Schema: 'public',
        'Table Name': 'orders',
        'Total Size': '8192 kB',
        'Table Size': '6144 kB',
        'Index Size': '2048 kB',
        'Row Estimate': 3200,
      },
    ];
  }
  if (text.includes('pg_stat_user_indexes')) {
    return [
      {
        Schema: 'public',
        Table: 'orders',
        'Index Name': 'orders_user_id_idx',
        'Index Scans': 0,
      },
    ];
  }
  if (text.includes('pg_statio_user_indexes')) {
    return [
      { Metric: 'Index Hit Rate', 'Rate (%)': 99.42 },
      { Metric: 'Table Cache Hit Rate', 'Rate (%)': 98.71 },
    ];
  }
  if (text.includes('pg_cancel_backend') || text.includes('pg_terminate_backend')) {
    return [{ pg_cancel_backend: true }];
  }
  return null;
}

type MongoCondition = {
  $regex?: string;
  $options?: string;
  $eq?: unknown;
  $ne?: unknown;
};

function matchesMongoFilter(row: Record<string, unknown>, filter: Record<string, unknown>): boolean {
  return Object.entries(filter).every(([field, spec]) => {
    if (field === '$or') {
      return Array.isArray(spec) && spec.some((condition) => matchesMongoFilter(row, condition));
    }
    if (field === '$and') {
      return Array.isArray(spec) && spec.every((condition) => matchesMongoFilter(row, condition));
    }
    const value = row[field];
    if (spec && typeof spec === 'object' && !Array.isArray(spec)) {
      const condition = spec as MongoCondition;
      let matches = true;
      if (condition.$regex !== undefined) {
        try {
          matches = new RegExp(condition.$regex, condition.$options ?? '').test(String(value ?? ''));
        } catch {
          matches = false;
        }
      }
      if ('$eq' in condition) matches = matches && value === condition.$eq;
      if ('$ne' in condition) matches = matches && value !== condition.$ne;
      return matches;
    }
    return value === spec;
  });
}

function filterMongoRows(
  rows: Record<string, unknown>[],
  where: string | undefined
): Record<string, unknown>[] {
  if (!where) return [...rows];
  try {
    const filter = JSON.parse(where) as Record<string, unknown>;
    if (filter && typeof filter === 'object' && !Array.isArray(filter)) {
      return rows.filter((row) => matchesMongoFilter(row, filter));
    }
  } catch {
    // Not a JSON filter; fall back to the SQL-ish matcher.
  }
  return filterRows(rows, where);
}

function queryResult(
  rows: Record<string, unknown>[],
  fields: QueryField[],
  command?: string
): Record<string, unknown> {
  return {
    ok: true,
    rows,
    fields: rows.length > 0 ? fields : [],
    rowCount: rows.length,
    elapsedMs: 3,
    command,
  };
}

function runQuery(connectionId: string, sql: string): Record<string, unknown> {
  const dataset = datasetFor(connectionId);
  if (!dataset) return fail('No active connection. Connect first.');

  if (connectionId === 'mock-mongo') return runMongoQuery(dataset, sql);
  if (connectionId === 'mock-redis') return runRedisQuery(dataset, sql);

  if (connectionId === 'mock-postgres') {
    const diagnostics = diagnosticsResult(sql);
    if (diagnostics) {
      const fields = diagnostics.length > 0 ? Object.keys(diagnostics[0]).map((name) => ({ name, dataTypeID: 25 })) : [];
      return queryResult(diagnostics, fields);
    }
  }

  if (/^\s*CREATE\s+EXTENSION/i.test(sql)) {
    return queryResult([], [], 'CREATE');
  }

  const affected = applyStatement(dataset, sql);
  if (affected !== null) return queryResult([], [], 'DML');

  const selected = /^\s*SELECT\b/i.test(sql) || /^\s*WITH\b/i.test(sql) || /^\s*EXPLAIN\b/i.test(sql);
  if (!selected) return queryResult([], []);

  if (/^\s*EXPLAIN\b/i.test(sql)) {
    return queryResult(
      [{ 'QUERY PLAN': 'Seq Scan on public.orders  (cost=0.00..42.10 rows=3200 width=48)' }],
      [{ name: 'QUERY PLAN', dataTypeID: 25 }]
    );
  }

  const fromMatch = /FROM\s+([`"]?[A-Za-z_0-9$]+[`"]?(?:\.[`"]?[A-Za-z_0-9$]+[`"]?)?)/i.exec(sql);
  const table = fromMatch ? resolveTable(dataset, fromMatch[1]) : undefined;
  if (table) {
    const where = /WHERE\s+([\s\S]+?)(?:ORDER BY|GROUP BY|LIMIT|$)/i.exec(sql)?.[1];
    const limit = Number(/LIMIT\s+(\d+)/i.exec(sql)?.[1] ?? table.rows.length);
    const rows = filterRows(table.rows, where).slice(0, Number.isFinite(limit) ? limit : undefined);
    return queryResult(rows, fieldsFor(connectionId, table), 'SELECT');
  }

  if (/SELECT\s+count\(\*\)/i.test(sql)) {
    return queryResult([{ count: 0 }], [{ name: 'count', dataTypeID: 20 }], 'SELECT');
  }

  return queryResult([{ '?column?': 1 }], [{ name: '?column?', dataTypeID: 23 }], 'SELECT');
}

function fieldsFromRows(rows: Record<string, unknown>[]): QueryField[] {
  if (rows.length === 0) return [];
  return Object.keys(rows[0]).map((name) => ({ name, dataTypeID: 0 }));
}

function mongoTable(dataset: MockDataset, database: string, collection: string): MockTable | undefined {
  return findTable(dataset, database, collection);
}

function runMongoQuery(dataset: MockDataset, text: string): Record<string, unknown> {
  let command: Record<string, unknown>;
  try {
    const parsed = JSON.parse(text) as unknown;
    const first = Array.isArray(parsed) ? parsed[0] : parsed;
    if (!first || typeof first !== 'object' || Array.isArray(first)) {
      return fail('Expected a JSON command object');
    }
    command = first as Record<string, unknown>;
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    return fail(`Invalid JSON command: ${message}`);
  }

  const database =
    typeof command.database === 'string'
      ? command.database
      : typeof command.$db === 'string'
        ? command.$db
        : 'analytics';
  const rawKey = Object.keys(command)[0] ?? '';
  let operation = typeof command.operation === 'string' ? command.operation : '';
  if (!operation && ['find', 'aggregate', 'count', 'distinct', 'listIndexes'].includes(rawKey)) {
    operation = rawKey;
  }
  const collection =
    typeof command.collection === 'string'
      ? command.collection
      : ['find', 'aggregate', 'count', 'distinct', 'listIndexes'].includes(rawKey) &&
          typeof command[rawKey] === 'string'
        ? (command[rawKey] as string)
        : '';
  const table = collection ? mongoTable(dataset, database, collection) : undefined;
  const limit = typeof command.limit === 'number' ? command.limit : 50;
  const okRow = [{ acknowledged: true, ok: 1 }];

  switch (operation) {
    case 'find':
    case 'aggregate': {
      if (!table) return fail('Collection not found');
      const filter =
        command.filter && typeof command.filter === 'object'
          ? JSON.stringify(command.filter)
          : undefined;
      let rows = filterMongoRows(table.rows, filter);
      const sortSpec =
        command.sort && typeof command.sort === 'object'
          ? (command.sort as Record<string, unknown>)
          : null;
      const sortEntry = sortSpec ? Object.entries(sortSpec)[0] : undefined;
      if (sortEntry) {
        const [field, direction] = sortEntry;
        const sign = Number(direction) < 0 ? -1 : 1;
        rows = [...rows].sort((a, b) => {
          const left = a[field];
          const right = b[field];
          if (left === right) return 0;
          return (left ?? '') > (right ?? '') ? sign : -sign;
        });
      }
      const projection =
        command.projection && typeof command.projection === 'object'
          ? Object.entries(command.projection as Record<string, unknown>)
              .filter(([, value]) => Number(value) === 1)
              .map(([field]) => field)
          : [];
      if (projection.length > 0) {
        rows = rows.map((row) =>
          Object.fromEntries(projection.filter((field) => field in row).map((field) => [field, row[field]]))
        );
      }
      return queryResult(rows.slice(0, limit), fieldsFromRows(table.rows), operation.toUpperCase());
    }
    case 'findOne': {
      if (!table) return fail('Collection not found');
      const filter =
        command.filter && typeof command.filter === 'object'
          ? JSON.stringify(command.filter)
          : undefined;
      const rows = filterMongoRows(table.rows, filter).slice(0, 1);
      return queryResult(rows, fieldsFromRows(table.rows), 'FINDONE');
    }
    case 'count':
    case 'countDocuments':
      return queryResult(
        [{ count: table?.rows.length ?? 0 }],
        [{ name: 'count', dataTypeID: 0 }],
        'COUNT'
      );
    case 'distinct': {
      const field = typeof command.field === 'string' ? command.field : '';
      const values = [...new Set((table?.rows ?? []).map((row) => row[field]))];
      const rows = values.map((value) => ({ value }));
      return queryResult(rows, [{ name: 'value', dataTypeID: 0 }], 'DISTINCT');
    }
    case 'listIndexes': {
      const rows = (table?.indexes ?? []).map((index) => ({
        name: index.indexname,
        definition: index.indexdef,
      }));
      return queryResult(rows, [
        { name: 'name', dataTypeID: 0 },
        { name: 'definition', dataTypeID: 0 },
      ], 'LISTINDEXES');
    }
    case 'insertOne':
      return queryResult([{ acknowledged: true, insertedId: `mock-${Date.now()}` }], [
        { name: 'acknowledged', dataTypeID: 0 },
        { name: 'insertedId', dataTypeID: 0 },
      ], 'INSERTONE');
    case 'insertMany': {
      const documents = Array.isArray(command.documents) ? command.documents : [];
      return queryResult([{ acknowledged: true, insertedCount: documents.length }], [
        { name: 'acknowledged', dataTypeID: 0 },
        { name: 'insertedCount', dataTypeID: 0 },
      ], 'INSERTMANY');
    }
    case 'updateOne':
    case 'updateMany':
    case 'replaceOne':
      return queryResult([{ acknowledged: true, matchedCount: 1, modifiedCount: 1 }], [
        { name: 'acknowledged', dataTypeID: 0 },
        { name: 'matchedCount', dataTypeID: 0 },
        { name: 'modifiedCount', dataTypeID: 0 },
      ], operation.toUpperCase());
    case 'deleteOne':
    case 'deleteMany':
      return queryResult([{ acknowledged: true, deletedCount: 1 }], [
        { name: 'acknowledged', dataTypeID: 0 },
        { name: 'deletedCount', dataTypeID: 0 },
      ], operation.toUpperCase());
    case 'drop':
    case 'rename':
    case 'createIndex':
    case 'dropIndexes':
      return queryResult(okRow, fieldsFromRows(okRow), operation.toUpperCase());
    default:
      break;
  }

  if (rawKey === 'ping') {
    return queryResult([{ ok: 1 }], [{ name: 'ok', dataTypeID: 0 }], 'PING');
  }
  if (rawKey === 'buildInfo') {
    return queryResult([{ version: '7.0.14', ok: 1 }], [
      { name: 'version', dataTypeID: 0 },
      { name: 'ok', dataTypeID: 0 },
    ], 'BUILDINFO');
  }
  if (rawKey === 'listCollections') {
    const rows = dataset.tables
      .filter((item) => item.schema === database)
      .map((item) => ({ name: item.name, type: 'collection' }));
    return queryResult(rows, [
      { name: 'name', dataTypeID: 0 },
      { name: 'type', dataTypeID: 0 },
    ], 'LISTCOLLECTIONS');
  }
  if (rawKey === 'listDatabases') {
    const rows = dataset.schemas.map((name) => ({ name }));
    return queryResult(rows, [{ name: 'name', dataTypeID: 0 }], 'LISTDATABASES');
  }

  const rows = [{ ok: 1, command: rawKey || 'unknown', note: 'mock response' }];
  return queryResult(rows, fieldsFromRows(rows), (rawKey || 'COMMAND').toUpperCase());
}

function tokenizeRedis(line: string): string[] {
  const tokens: string[] = [];
  let current = '';
  let quote: string | null = null;
  for (let index = 0; index < line.length; index += 1) {
    const char = line[index];
    if (quote) {
      if (char === '\\' && index + 1 < line.length) {
        current += line[index + 1];
        index += 1;
      } else if (char === quote) {
        quote = null;
      } else {
        current += char;
      }
      continue;
    }
    if (char === '"' || char === "'") {
      quote = char;
      continue;
    }
    if (/\s/.test(char)) {
      if (current) {
        tokens.push(current);
        current = '';
      }
      continue;
    }
    current += char;
  }
  if (current) tokens.push(current);
  return tokens;
}

function runRedisQuery(dataset: MockDataset, text: string): Record<string, unknown> {
  const lines = text
    .split(/\r?\n/)
    .map((line) => line.trim().replace(/;$/, ''))
    .filter((line) => line && !line.startsWith('#'));
  let last = queryResult([{ ok: 1 }], [{ name: 'ok', dataTypeID: 0 }], 'REDIS');

  for (const line of lines) {
    const tokens = tokenizeRedis(line);
    if (tokens.length === 0) continue;
    const command = tokens[0].toUpperCase();
    const args = tokens.slice(1);
    const tableFor = (key: string) => dataset.tables.find((table) => table.schema === 'db0' && table.name === key);
    const simple = (name: string, value: unknown) => {
      const rows = [{ [name]: value }];
      last = queryResult(rows, [{ name, dataTypeID: 0 }], command);
    };

    switch (command) {
      case 'PING':
        simple('PONG', 'PONG');
        break;
      case 'ECHO':
        simple('value', args[0] ?? '');
        break;
      case 'SET':
      case 'MSET':
      case 'HSET':
      case 'HMSET':
      case 'LPUSH':
      case 'RPUSH':
      case 'SADD':
      case 'ZADD':
      case 'EXPIRE':
      case 'SELECT':
        simple('ok', 1);
        break;
      case 'GET': {
        const table = tableFor(args[0] ?? '');
        simple('value', table ? table.rows[0]?.value ?? null : null);
        break;
      }
      case 'HGET':
      case 'HGETALL': {
        const table = tableFor(args[0] ?? '');
        const rows =
          command === 'HGET'
            ? table?.rows.filter((row) => row.field === args[1]).map((row) => ({ value: row.value })) ?? []
            : table?.rows.map((row) => ({ field: row.field, value: row.value })) ?? [];
        last = queryResult(rows, [
          { name: command === 'HGET' ? 'value' : 'field', dataTypeID: 0 },
          ...(command === 'HGETALL' ? [{ name: 'value', dataTypeID: 0 }] : []),
        ], command);
        break;
      }
      case 'DEL':
        simple('deleted', args.length);
        break;
      case 'EXISTS':
        simple('exists', args.filter((key) => tableFor(key)).length);
        break;
      case 'TYPE': {
        const table = tableFor(args[0] ?? '');
        const type = !table
          ? 'none'
          : table.columns.some((column) => column.column_name === 'field')
            ? 'hash'
            : table.columns.some((column) => column.column_name === 'member')
              ? 'zset'
              : table.columns.some((column) => column.column_name === 'index')
                ? 'list'
                : 'string';
        simple('type', type);
        break;
      }
      case 'DBSIZE':
        simple('count', dataset.tables.filter((table) => table.schema === 'db0').length);
        break;
      case 'KEYS':
      case 'SCAN': {
        const cursor = command === 'SCAN' ? '0' : undefined;
        const rows = dataset.tables
          .filter((table) => table.schema === 'db0')
          .map((table) => (cursor ? { key: table.name, cursor } : { key: table.name }));
        last = queryResult(rows, [
          { name: 'key', dataTypeID: 0 },
          ...(cursor ? [{ name: 'cursor', dataTypeID: 0 }] : []),
        ], command);
        break;
      }
      case 'LRANGE':
      case 'SMEMBERS':
      case 'ZRANGE': {
        const table = tableFor(args[0] ?? '');
        const rows = (table?.rows ?? []).map((row) => ({ ...row }));
        last = queryResult(rows, fieldsFromRows(rows), command);
        break;
      }
      case 'INFO': {
        const rows = [
          { parameter: 'redis_version', value: '7.4.1' },
          { parameter: 'connected_clients', value: '4' },
          { parameter: 'used_memory_human', value: '2.14M' },
          { parameter: 'keyspace_hits', value: '18234' },
        ];
        last = queryResult(rows, fieldsFromRows(rows), 'INFO');
        break;
      }
      case 'CONFIG': {
        const rows = [{ parameter: args[1] ?? 'maxmemory', value: '0' }];
        last = queryResult(rows, fieldsFromRows(rows), 'CONFIG');
        break;
      }
      default: {
        const rows = [{ ok: 1, command, note: 'mock response' }];
        last = queryResult(rows, fieldsFromRows(rows), command);
      }
    }
  }

  return last;
}

function explainFor(connectionId: string): { ok: true; plan: unknown } {
  if (connectionId === 'mock-mysql') {
    return {
      ok: true,
      plan: [
        {
          Plan: {
            'Node Type': 'Sort',
            'Total Cost': 214.8,
            'Plan Rows': 7,
            'Plan Width': 84,
            'Sort Key': ['name'],
            Plans: [
              {
                'Node Type': 'Index Scan',
                'Relation Name': 'customers',
                'Index Name': 'idx_customers_name',
                'Total Cost': 196.2,
                'Startup Cost': 0.35,
                'Plan Rows': 7,
                'Plan Width': 84,
                Filter: '(city = $1)',
              },
            ],
          },
        },
      ],
    };
  }
  if (connectionId === 'mock-duckdb') {
    return {
      ok: true,
      plan: [
        {
          Plan: {
            'Node Type': 'Projection',
            'Total Cost': 24.6,
            'Plan Rows': 100,
            'Plan Width': 48,
            Plans: [
              {
                'Node Type': 'Seq Scan',
                'Relation Name': 'events',
                'Total Cost': 20.1,
                'Startup Cost': 0,
                'Plan Rows': 100,
                'Plan Width': 48,
                Filter: '(ok = true)',
              },
            ],
          },
        },
      ],
    };
  }
  return {
    ok: true,
    plan: [
      {
        Plan: {
          'Node Type': 'Aggregate',
          'Total Cost': 47.32,
          'Plan Rows': 1,
          'Plan Width': 16,
          'Startup Cost': 44.1,
          Plans: [
            {
              'Node Type': 'Seq Scan',
              'Relation Name': 'orders',
              'Total Cost': 42.1,
              'Startup Cost': 0,
              'Plan Rows': 1200,
              'Plan Width': 48,
              Filter: "(status = 'paid'::text)",
            },
          ],
        },
      },
    ],
  };
}

function saveTextFile(args: Record<string, unknown>): unknown {
  const fileName = asString(args.fileName);
  const content = asString(args.content);
  window.__mockFileSaves.push({ fileName, content });
  const blob = new Blob([content], { type: 'text/plain;charset=utf-8' });
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement('a');
  anchor.href = url;
  anchor.download = fileName;
  document.body.appendChild(anchor);
  anchor.click();
  setTimeout(() => {
    document.body.removeChild(anchor);
    URL.revokeObjectURL(url);
  }, 0);
  return { ok: true, path: fileName };
}

const handlers: Record<string, Handler> = {
  store_get: (args) => storeGet(asString(args.key)),
  store_set: (args) => {
    storeSet(asString(args.key), args.value);
    return true;
  },
  store_delete: (args) => {
    storeDelete(asString(args.key));
    return true;
  },

  window_minimize: () => true,
  window_maximize: () => true,
  window_close: () => true,
  window_is_maximized: () => false,
  window_show: () => true,
  window_set_background: () => true,
  window_get_initial_theme: () => storeGet('preferences.theme') ?? 'light',

  connection_test: (args) => {
    const config = args.config as ConnectionConfig | undefined;
    return { ok: true, serverVersion: serverVersion(config?.driver ?? 'postgres') };
  },
  connection_connect: (args) => {
    const id = asString(args.id);
    const config = connectionConfig(id);
    if (!config) return { ok: false, error: 'Connection profile not found' };
    storeSet('activeConnectionId', id);
    return { ok: true, serverVersion: serverVersion(config.driver) };
  },
  connection_disconnect: (args) => {
    if (storeGet('activeConnectionId') === asString(args.id)) storeSet('activeConnectionId', null);
    return true;
  },
  connection_list: () => (storeGet('connections') as ConnectionConfig[] | null) ?? [],
  connection_active: () => storeGet('activeConnectionId') ?? null,

  query_run: (args) => runQuery(asString(args.connectionId), asString(args.sql)),
  query_explain: (args) => explainFor(asString(args.connectionId)),
  query_cancel: () => true,
  query_run_batch: (args) => {
    const connectionId = asString(args.connectionId);
    const statements = (args.statements as string[] | undefined) ?? [];
    const results: Record<string, unknown>[] = statements.map((statement) => ({
      ...runQuery(connectionId, statement),
      sql: statement,
    }));
    const failed = results.find((result) => result.ok === false);
    return failed
      ? { ok: false, results, error: failed.error }
      : { ok: true, results };
  },
  query_transaction: (args) => {
    const dataset = datasetFor(asString(args.connectionId));
    if (!dataset) return fail('No active connection. Connect first.');
    const statements = (args.statements as string[] | undefined) ?? [];
    const affectedCounts: number[] = [];
    for (const statement of statements) {
      const affected = applyStatement(dataset, statement);
      if (affected === null) return fail(`Unsupported mock transaction statement: ${statement}`);
      affectedCounts.push(affected);
    }
    return { ok: true, affectedCounts };
  },

  schema_databases: (args) => {
    const dataset = datasetFor(asString(args.connectionId));
    return dataset
      ? { ok: true, rows: dataset.schemas }
      : fail('No active connection. Connect first.');
  },
  schema_schemas: (args) => {
    const dataset = datasetFor(asString(args.connectionId));
    return dataset ? { ok: true, rows: dataset.schemas } : fail('No active connection. Connect first.');
  },
  schema_tables: (args) => {
    const dataset = datasetFor(asString(args.connectionId));
    if (!dataset) return fail('No active connection. Connect first.');
    const schema = asString(args.schema);
    const rows: TableInfo[] = dataset.tables
      .filter((table) => table.schema === schema)
      .map((table) => ({
        table_schema: table.schema,
        table_name: table.name,
        table_type: table.type,
      }));
    return { ok: true, rows };
  },
  schema_columns: (args) => {
    const dataset = datasetFor(asString(args.connectionId));
    if (!dataset) return fail('No active connection. Connect first.');
    const table = findTable(dataset, asString(args.schema), asString(args.table));
    return table ? { ok: true, rows: table.columns } : fail('Relation not found');
  },
  schema_indexes: (args) => {
    const dataset = datasetFor(asString(args.connectionId));
    if (!dataset) return fail('No active connection. Connect first.');
    const table = findTable(dataset, asString(args.schema), asString(args.table));
    return table ? { ok: true, rows: table.indexes } : fail('Relation not found');
  },
  schema_primary_keys: (args) => {
    const dataset = datasetFor(asString(args.connectionId));
    if (!dataset) return fail('No active connection. Connect first.');
    const table = findTable(dataset, asString(args.schema), asString(args.table));
    return table
      ? { ok: true, rows: table.primaryKeys.map((column_name) => ({ column_name })) }
      : fail('Relation not found');
  },
  schema_count: (args) => {
    const dataset = datasetFor(asString(args.connectionId));
    if (!dataset) return fail('No active connection. Connect first.');
    const table = findTable(dataset, asString(args.schema), asString(args.table));
    if (!table) return fail('Relation not found');
    const where = asString(args.whereClause) || undefined;
    const rows =
      asString(args.connectionId) === 'mock-mongo'
        ? filterMongoRows(table.rows, where)
        : filterRows(table.rows, where);
    return { ok: true, total: rows.length };
  },
  schema_preview: (args) => {
    const connectionId = asString(args.connectionId);
    const dataset = datasetFor(connectionId);
    if (!dataset) return fail('No active connection. Connect first.');
    const table = findTable(dataset, asString(args.schema), asString(args.table));
    if (!table) return fail('Relation not found');
    const where = asString(args.whereClause) || undefined;
    const orderBy = asString(args.orderBy) || undefined;
    const orderDir = asString(args.orderDir) || undefined;
    const limit = asNumber(args.limit, 50);
    const offset = asNumber(args.offset, 0);
    const selectFields = (args.selectFields as string[] | undefined) ?? [];
    const matchingRows =
      connectionId === 'mock-mongo'
        ? filterMongoRows(table.rows, where)
        : filterRows(table.rows, where);
    let rows = orderRows(matchingRows, orderBy, orderDir);
    rows = rows.slice(offset, offset + limit);
    if (selectFields.length > 0) {
      rows = rows.map((row) => {
        const projected: Record<string, unknown> = {};
        for (const field of selectFields) {
          const name = field.includes('.') ? field.split('.').pop() ?? field : field;
          if (name in row) projected[name] = row[name];
        }
        return projected;
      });
    }
    const fields =
      selectFields.length > 0
        ? selectFields
            .map((field) => (field.includes('.') ? field.split('.').pop() ?? field : field))
            .filter((name) => table.columns.some((column) => column.column_name === name))
            .map((name) => {
              const column = table.columns.find((item) => item.column_name === name);
              return { name, dataTypeID: column ? typeOid(connectionId, column) : 25 };
            })
        : fieldsFor(connectionId, table);
    return queryResult(rows, fields, 'SELECT');
  },

  save_text_file: saveTextFile,
};

const REDACTED = '[REDACTED]';

/** Copy an IPC argument tree, replacing every `password` field with a placeholder. */
export function redactSecrets(value: unknown, seen = new WeakMap<object, unknown>()): unknown {
  if (value === null || typeof value !== 'object') return value;
  const cached = seen.get(value);
  if (cached !== undefined) return cached;
  if (Array.isArray(value)) {
    const copy: unknown[] = [];
    seen.set(value, copy);
    for (const item of value) copy.push(redactSecrets(item, seen));
    return copy;
  }
  const copy: Record<string, unknown> = {};
  seen.set(value, copy);
  for (const [key, item] of Object.entries(value)) {
    copy[key] = key.toLowerCase() === 'password' ? REDACTED : redactSecrets(item, seen);
  }
  return copy;
}

function record(command: string, args: Record<string, unknown>): void {
  window.__mockLog.push({
    command,
    args: redactSecrets(args) as Record<string, unknown>,
    at: new Date().toISOString(),
  });
}

export function installMockTauri(): void {
  window.__mockLog = [];
  window.__mockFileSaves = [];
  window.__mockReset = () => {
    localStorage.removeItem(STORE_KEY);
    location.reload();
  };

  const internals = {
    invoke: async (command: string, args: Record<string, unknown> = {}) => {
      record(command, args);
      const handler = handlers[command];
      if (!handler) throw new Error(`Mock Tauri has no handler for "${command}"`);
      return handler(args);
    },
  };

  (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = internals;
  console.info(
    '[mock-tauri] backend installed — commands are logged on window.__mockLog. Run window.__mockReset() to reseed.'
  );
}
