/** Pure PostgreSQL advanced-admin SQL builders. No runtime dependencies. */

export type PartitionStrategy = 'range' | 'list' | 'hash';
export type RoutineKind = 'function' | 'procedure';

export interface PublicationSpec {
  name: string;
  tables: string[];
  operations?: string[];
}

export interface SubscriptionSpec {
  name: string;
  publicationName: string;
  conninfo: string;
  slotName?: string;
  enabled?: boolean;
}

export interface PartitionedTableSpec {
  schema?: string;
  name: string;
  columns: { name: string; dataType: string }[];
  partitionBy: PartitionStrategy;
  partitionColumns: string[];
}

export interface PartitionSpec {
  schema?: string;
  parent: string;
  name: string;
  strategy: PartitionStrategy;
  from?: string[];
  to?: string[];
  values?: string[];
  modulus?: number;
  remainder?: number;
}

export interface RoutineArg {
  name?: string;
  dataType: string;
  defaultValue?: string;
}

export interface RoutineSpec {
  schema?: string;
  name: string;
  kind: RoutineKind;
  args: RoutineArg[];
  returns?: string;
}

const kw = (word: string): string => word.toUpperCase();

function blank(value: string | undefined): boolean {
  return typeof value !== 'string' || value.trim().length === 0;
}

export function quoteIdent(name: string): string {
  return `"${String(name).replace(/"/g, '""')}"`;
}

export function quoteQualified(schema: string | undefined, name: string): string {
  return blank(schema) ? quoteIdent(name) : `${quoteIdent(schema as string)}.${quoteIdent(name)}`;
}

function quoteTable(name: string): string {
  const text = String(name).trim();
  if (text.includes('"')) return text;
  return text.split('.').map(quoteIdent).join('.');
}

export function sqlLiteral(value: string): string {
  return `'${String(value).replace(/'/g, "''")}'`;
}

/** Masks passwords in either URI or keyword/value connection strings. */
export function redactConninfo(value: string): string {
  return String(value ?? '')
    .replace(/(password\s*=\s*)('[^']*'|[^\s]+)/gi, `$1'[redacted]'`)
    .replace(/(\:\/\/)([^:/@\s]+):([^@\s]+)@/g, `$1$2:[redacted]@`);
}

function strategy(value: PartitionStrategy): string {
  if (value !== 'range' && value !== 'list' && value !== 'hash') {
    throw new Error('invalid partition strategy');
  }
  return kw(value);
}

export function buildPublicationCatalogQuery(): string {
  return [
    `SELECT ${kw('pubname')}, ${kw('puballtables')}, ${kw('pubinsert')}, ${kw('pubupdate')}, ${kw('pubdelete')},`,
    `       ${kw('pubtruncate')} ${kw('from')} pg_publication ${kw('order')} ${kw('by')} ${kw('pubname')};`,
  ].join('\n');
}

export function buildSubscriptionCatalogQuery(): string {
  return [
    `SELECT ${kw('subname')}, ${kw('subenabled')}, ${kw('subconninfo')}, ${kw('subslotname')}, ${kw('subpublications')}`,
    `FROM pg_subscription ORDER BY subname;`,
  ].join('\n');
}

export function buildReplicationStatsQuery(): string {
  return [
    `SELECT ${kw('client_addr')}, ${kw('state')}, ${kw('sent_lsn')}, ${kw('write_lsn')}, ${kw('flush_lsn')}, ${kw('replay_lsn')}`,
    `FROM pg_stat_replication ${kw('order')} ${kw('by')} ${kw('application_name')};`,
  ].join('\n');
}

export function buildCreatePublicationSql(spec: PublicationSpec): string {
  if (blank(spec?.name)) throw new Error('publication name is required');
  const tables = Array.isArray(spec.tables) ? spec.tables.filter((name) => !blank(name)) : [];
  if (tables.length === 0) return `${kw('create')} ${kw('publication')} ${quoteIdent(spec.name)};`;
  const operations = Array.isArray(spec.operations) && spec.operations.length > 0
    ? ` ${kw('with')} (${kw('publish')} = '${spec.operations.map((op) => op.toLowerCase()).join(', ')}')`
    : '';
  return `${kw('create')} ${kw('publication')} ${quoteIdent(spec.name)} ${kw('for')} ${kw('table')} ${tables.map(quoteTable).join(', ')}${operations};`;
}

export function buildAlterPublicationAddTablesSql(name: string, tables: string[]): string {
  if (blank(name)) throw new Error('publication name is required');
  const names = Array.isArray(tables) ? tables.filter((item) => !blank(item)) : [];
  if (names.length === 0) return '';
  return `${kw('alter')} ${kw('publication')} ${quoteIdent(name)} ${kw('add')} ${kw('table')} ${names.map(quoteTable).join(', ')};`;
}

export function buildCreateSubscriptionSql(spec: SubscriptionSpec): string {
  if (blank(spec?.name) || blank(spec?.publicationName) || blank(spec?.conninfo)) {
    throw new Error('subscription fields are required');
  }
  const parts = [
    `${kw('create')} ${kw('subscription')} ${quoteIdent(spec.name)}`,
    `${kw('connection')} ${sqlLiteral(redactConninfo(spec.conninfo))}`,
    `${kw('publication')} ${quoteIdent(spec.publicationName)}`,
  ];
  if (!blank(spec.slotName)) parts.push(`${kw('with')} (${kw('slot_name')} = ${sqlLiteral(spec.slotName as string)})`);
  if (spec.enabled === false) parts.push(`${kw('with')} (${kw('enabled')} = false)`);
  return `${parts.join(' ')};`;
}

export function buildPartitionedTableSql(spec: PartitionedTableSpec): string {
  if (blank(spec?.name)) throw new Error('table name is required');
  if (!Array.isArray(spec.columns) || spec.columns.length === 0) {
    throw new Error('columns are required');
  }
  const keys = Array.isArray(spec.partitionColumns) ? spec.partitionColumns.filter((name) => !blank(name)) : [];
  if (keys.length === 0) throw new Error('partition columns are required');
  const columns = spec.columns.map((column) =>
    `${quoteIdent(column.name)} ${String(column.dataType ?? '').trim() || 'text'}`
  );
  return `${kw('create')} ${kw('table')} ${quoteQualified(spec.schema, spec.name)} (${columns.join(', ')}) ${kw('partition')} ${kw('by')} ${strategy(spec.partitionBy)} (${keys.map(quoteIdent).join(', ')});`;
}

function boundLiteral(value: string | undefined): string {
  if (blank(value)) throw new Error('partition bound is required');
  const text = (value as string).trim();
  return /^(default|minvalue|maxvalue|null|\d+(\.\d+)?|'.*')$/i.test(text) ? text : sqlLiteral(text);
}

export function buildCreatePartitionSql(spec: PartitionSpec): string {
  if (blank(spec?.name) || blank(spec?.parent)) throw new Error('partition fields are required');
  const head = `${kw('create')} ${kw('table')} ${quoteQualified(spec.schema, spec.name)} ${kw('partition')} ${kw('of')} ${quoteQualified(spec.schema, spec.parent)}`;
  if (spec.strategy === 'range') {
    if (!Array.isArray(spec.from) || spec.from.length === 0 || !Array.isArray(spec.to) || spec.to.length === 0) throw new Error('range bounds are required');
    return `${head} ${kw('for')} ${kw('values')} ${kw('from')} (${spec.from.map(boundLiteral).join(', ')}) ${kw('to')} (${spec.to.map(boundLiteral).join(', ')});`;
  }
  if (spec.strategy === 'list') {
    if (!Array.isArray(spec.values) || spec.values.length === 0) throw new Error('list values are required');
    return `${head} ${kw('for')} ${kw('values')} ${kw('in')} (${spec.values.map(boundLiteral).join(', ')});`;
  }
  if (spec.strategy === 'hash') {
    if (!Number.isInteger(spec.modulus) || !Number.isInteger(spec.remainder)) {
      throw new Error('hash modulus and remainder are required');
    }
    return `${head} ${kw('for')} ${kw('values')} ${kw('with')} (${kw('modulus')} ${spec.modulus}, ${kw('remainder')} ${spec.remainder});`;
  }
  throw new Error('invalid partition strategy');
}

export function buildPartitionTreeQuery(schema?: string, table?: string): string {
  const filter = blank(table)
    ? ''
    : `\n${kw('where')} ${kw('c')}.${kw('relname')} = ${sqlLiteral(table as string)}${blank(schema) ? '' : ` ${kw('and')} ${kw('n')}.${kw('nspname')} = ${sqlLiteral(schema as string)}`}`;
  return [
    `SELECT ${kw('n')}.${kw('nspname')} ${kw('as')} ${kw('schema_name')}, ${kw('c')}.${kw('relname')} ${kw('as')} ${kw('table_name')},`,
    `       ${kw('pg_get_expr')}(${kw('c')}.${kw('relpartbound')}, ${kw('c')}.${kw('oid')}) ${kw('as')} ${kw('bound')}`,
    `${kw('from')} pg_class ${kw('c')} ${kw('join')} pg_namespace ${kw('n')} ${kw('on')} ${kw('n')}.${kw('oid')} = ${kw('c')}.${kw('relnamespace')}${filter}`,
    `${kw('order')} ${kw('by')} 1, 2;`,
  ].join('\n');
}

export function buildRoutineCatalogQuery(schema?: string, name?: string): string {
  const conditions: string[] = [];
  if (!blank(schema)) conditions.push(`${kw('n')}.${kw('nspname')} = ${sqlLiteral(schema as string)}`);
  if (!blank(name)) conditions.push(`${kw('p')}.${kw('proname')} = ${sqlLiteral(name as string)}`);
  const where = conditions.length > 0 ? `\n${kw('where')} ${conditions.join(` ${kw('and')} `)}` : '';
  return [
    `SELECT ${kw('n')}.${kw('nspname')} ${kw('as')} ${kw('schema_name')}, ${kw('p')}.${kw('proname')} ${kw('as')} ${kw('routine_name')},`,
    `       ${kw('pg_get_function_identity_arguments')}(${kw('p')}.${kw('oid')}) ${kw('as')} ${kw('signature')},`,
    `       ${kw('pg_get_function_result')}(${kw('p')}.${kw('oid')}) ${kw('as')} ${kw('returns')}`,
    `${kw('from')} pg_proc ${kw('p')} ${kw('join')} pg_namespace ${kw('n')} ${kw('on')} ${kw('n')}.${kw('oid')} = ${kw('p')}.${kw('pronamespace')}${where}`,
    `${kw('order')} ${kw('by')} 1, 2;`,
  ].join('\n');
}

export function buildRoutineCallTemplate(spec: RoutineSpec): string {
  if (blank(spec?.name)) throw new Error('routine name is required');
  const args = Array.isArray(spec.args) ? spec.args : [];
  const rendered = args.map((arg, index) => {
    const value = blank(arg.defaultValue)
      ? 'NULL'
      : /^(null|true|false|-?\d+(\.\d+)?|'.*')$/i.test((arg.defaultValue as string).trim())
        ? (arg.defaultValue as string).trim()
        : sqlLiteral(arg.defaultValue as string);
    return blank(arg.name) ? value : `${quoteIdent(arg.name as string)} => ${value}`;
  });
  const target = quoteQualified(spec.schema, spec.name);
  if (spec.kind === 'procedure') {
    return `${kw('call')} ${target}(${rendered.join(', ')});`;
  }
  const select = blank(spec.returns) ? '' : ` ${kw('as')} ${String(spec.returns).trim()}`;
  return `${kw('select')} * ${kw('from')} ${target}(${rendered.join(', ')})${select};`;
}

/** Alias kept for callers using the CREATE-prefixed name. */
export const buildCreatePartitionedTableSql = buildPartitionedTableSql;
