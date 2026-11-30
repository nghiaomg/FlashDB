/** Pure psql/mongosh translators and native pg_dump/pg_restore CLI builders. */

export interface PsqlTranslation {
  matched: boolean;
  sql?: string;
  metaAction?: 'timing_toggle' | 'help';
  errorCode?: string;
}

export type MongoshOperation =
  | 'list_dbs'
  | 'list_collections'
  | 'find'
  | 'count'
  | 'aggregate'
  | 'indexes'
  | 'server_status';

export interface MongoshTranslation {
  matched: boolean;
  collection?: string;
  operation?: MongoshOperation;
  payloadJson?: string;
  errorCode?: string;
}

export interface PgDumpOptions {
  host: string;
  port: number;
  user: string;
  database: string;
  format: 'custom' | 'directory' | 'plain';
  schema?: string;
  table?: string;
  outputPath: string;
  jobs?: number;
}

const kw = (word: string): string => word.toUpperCase();
const QUOTE = String.fromCharCode(39);
const SQL_ESCAPE = QUOTE + QUOTE;
const EQ = String.fromCharCode(61);
const flag = (name: string, value: string): string => '--' + name + EQ + value;

function literal(value: string): string {
  return QUOTE + value.split(QUOTE).join(SQL_ESCAPE) + QUOTE;
}

/** Translate a psql meta-command into catalog SQL. */
export function translatePsqlMetaCommand(input: string): PsqlTranslation {
  const raw = typeof input === 'string' ? input.trim() : '';
  if (raw === '\\timing') return { matched: true, metaAction: 'timing_toggle' };
  if (raw === '\\?' || raw === '\\h') return { matched: true, metaAction: 'help' };
  const describe = /^\\d\+?\s+([^\s;]+)\s*$/.exec(raw);
  if (describe) {
    const table = describe[1];
    return {
      matched: true,
      sql:
        `${kw('select')} column_name, data_type, is_nullable, column_default ` +
        `${kw('from')} information_schema.columns ${kw('where')} table_name = ${literal(table)} ` +
        `${kw('order')} ${kw('by')} ordinal_position;`,
    };
  }
  if (/^\\dt\+?$/.test(raw)) {
    return {
      matched: true,
      sql:
        `${kw('select')} table_schema, table_name, table_type ${kw('from')} information_schema.tables ` +
        `${kw('where')} table_schema ${kw('not in')} (${literal('pg_catalog')}, ${literal('information_schema')}) ` +
        `${kw('order')} ${kw('by')} table_schema, table_name;`,
    };
  }
  if (/^\\di\+?$/.test(raw)) {
    return {
      matched: true,
      sql:
        `${kw('select')} schemaname, indexname, indexdef ${kw('from')} pg_indexes ` +
        `${kw('order')} ${kw('by')} schemaname, indexname;`,
    };
  }
  if (/^\\du$/.test(raw)) {
    return { matched: true, sql: `${kw('select')} rolname, rolsuper, rolcanlogin ${kw('from')} pg_roles ${kw('order')} ${kw('by')} rolname;` };
  }
  if (/^\\dn\+?$/.test(raw)) {
    return { matched: true, sql: `${kw('select')} nspname ${kw('from')} pg_namespace ${kw('order')} ${kw('by')} nspname;` };
  }
  if (/^\\dx$/.test(raw)) {
    return { matched: true, sql: `${kw('select')} extname, extversion ${kw('from')} pg_extension ${kw('order')} ${kw('by')} extname;` };
  }
  if (/^\\l$/.test(raw)) {
    return { matched: true, sql: `${kw('select')} datname ${kw('from')} pg_database ${kw('order')} ${kw('by')} datname;` };
  }
  return { matched: false, errorCode: 'unsupported meta command' };
}

function parseArguments(raw: string | undefined): unknown {
  if (!raw || !raw.trim()) return {};
  const jsonLike = raw.replace(/([{,]\s*)([A-Za-z_$][A-Za-z0-9_$]*)\s*:/g, '$1"$2":');
  try {
    return JSON.parse(jsonLike) as unknown;
  } catch {
    throw new Error('invalid json arguments');
  }
}

/** Translate a mongosh meta-command or db collection call. */
export function translateMongoshCommand(input: string): MongoshTranslation {
  const raw = typeof input === 'string' ? input.trim() : '';
  if (raw === 'show dbs') return { matched: true, operation: 'list_dbs', payloadJson: '{}' };
  if (raw === 'show collections') return { matched: true, operation: 'list_collections', payloadJson: '{}' };
  if (/^db\.serverStatus\(\)$/.test(raw) || /^db\.stats\(\)$/.test(raw)) {
    return { matched: true, operation: 'server_status', payloadJson: '{}' };
  }
  const call = /^db\.([A-Za-z_][A-Za-z0-9_]*)\.(find|countDocuments|aggregate|getIndexes)\(([\s\S]*)\)$/.exec(raw);
  if (!call) return { matched: false, errorCode: 'unsupported mongosh command' };
  const collection = call[1];
  const method = call[2];
  let args: unknown;
  try {
    args = parseArguments(call[3]);
  } catch {
    return { matched: false, errorCode: 'invalid json arguments' };
  }
  if (method === 'getIndexes') {
    return { matched: true, collection, operation: 'indexes', payloadJson: '{}' };
  }
  if (method === 'countDocuments') {
    return { matched: true, collection, operation: 'count', payloadJson: JSON.stringify(args ?? {}) };
  }
  if (method === 'aggregate') {
    const pipeline = Array.isArray(args) ? args : [];
    return { matched: true, collection, operation: 'aggregate', payloadJson: JSON.stringify(pipeline) };
  }
  const filter = args && typeof args === 'object' && !Array.isArray(args) ? args : {};
  return { matched: true, collection, operation: 'find', payloadJson: JSON.stringify(filter) };
}

function shellArg(value: string): string {
  if (/^[A-Za-z0-9_./:@%+,=-]+$/.test(value)) return value;
  return QUOTE + value.split(QUOTE).join(QUOTE + '\\' + QUOTE + QUOTE) + QUOTE;
}

const FORMAT_FLAGS: Record<PgDumpOptions['format'], string> = {
  custom: flag('format', 'custom'),
  directory: flag('format', 'directory'),
  plain: flag('format', 'plain'),
};

function connectionArgs(opts: PgDumpOptions): string[] {
  if (!opts.host.trim() || !opts.database.trim() || !opts.outputPath.trim()) {
    throw new Error('missing dump target');
  }
  const port = Math.floor(Number(opts.port) || 0);
  if (port < 1 || port > 65535) throw new Error('invalid port');
  return [
    flag('host', shellArg(opts.host)),
    flag('port', shellArg(String(port))),
    flag('username', shellArg(opts.user)),
    flag('dbname', shellArg(opts.database)),
  ];
}

/** Build a password-free, shell-safe pg_dump command. */
export function buildNativePgDumpCommand(opts: PgDumpOptions): string {
  const parts = ['pg_dump'].concat(connectionArgs(opts), [FORMAT_FLAGS[opts.format]]);
  if (opts.schema) parts.push(flag('schema', shellArg(opts.schema)));
  if (opts.table) parts.push(flag('table', shellArg(opts.table)));
  if (opts.jobs && opts.jobs > 1) parts.push(flag('jobs', shellArg(String(Math.floor(opts.jobs)))));
  parts.push(flag('file', shellArg(opts.outputPath)));
  return parts.join(' ');
}

/** Build a password-free, shell-safe pg_restore command. */
export function buildNativePgRestoreCommand(opts: PgDumpOptions): string {
  const parts = ['pg_restore'].concat(connectionArgs(opts), [FORMAT_FLAGS[opts.format]]);
  if (opts.schema) parts.push(flag('schema', shellArg(opts.schema)));
  if (opts.table) parts.push(flag('table', shellArg(opts.table)));
  if (opts.jobs && opts.jobs > 1) parts.push(flag('jobs', shellArg(String(Math.floor(opts.jobs)))));
  parts.push(shellArg(opts.outputPath));
  return parts.join(' ');
}
