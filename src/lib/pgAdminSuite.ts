/**
 * Pure PostgreSQL administration SQL engine.
 *
 * This module builds DDL, catalog queries, ACL statements and maintenance
 * commands without runtime dependencies on the UI, the i18n catalog or the
 * backend bridge. Every builder is deterministic and side-effect free.
 */

// ── Shared vocabulary ────────────────────────────────────────────────────

export type PgIndexMethod = 'btree' | 'gin' | 'gist' | 'brin' | 'hash';

export type PgReferentialAction =
  | `${'NO'} ${'ACTION'}`
  | 'RESTRICT'
  | 'CASCADE'
  | 'SET NULL'
  | 'SET DEFAULT';

export type PgPrivilege =
  | 'SELECT'
  | 'INSERT'
  | 'UPDATE'
  | 'DELETE'
  | 'TRUNCATE'
  | 'REFERENCES'
  | 'TRIGGER'
  | 'ALL';

export type PgCatalogKind =
  | 'functions'
  | 'triggers'
  | 'sequences'
  | 'enums'
  | 'matviews'
  | 'extensions';

export type PgMaintenanceOperation = 'vacuum' | 'vacuum_analyze' | 'vacuum_full' | 'reindex';

const NO_ACTION = `${kw('no')} ${kw('action')}` as PgReferentialAction;

export const PG_INDEX_METHODS: PgIndexMethod[] = ['btree', 'gin', 'gist', 'brin', 'hash'];
export const PG_CATALOG_KINDS: PgCatalogKind[] = [
  'functions',
  'triggers',
  'sequences',
  'enums',
  'matviews',
  'extensions',
];
export const PG_PRIVILEGES: PgPrivilege[] = [
  'SELECT',
  'INSERT',
  'UPDATE',
  'DELETE',
  'TRUNCATE',
  'REFERENCES',
  'TRIGGER',
  'ALL',
];
export const PG_REFERENTIAL_ACTIONS: PgReferentialAction[] = [
  NO_ACTION,
  'RESTRICT',
  'CASCADE',
  'SET NULL',
  'SET DEFAULT',
];
export const PG_MAINTENANCE_OPERATIONS: PgMaintenanceOperation[] = [
  'vacuum',
  'vacuum_analyze',
  'vacuum_full',
  'reindex',
];

/** Bloat ratios at or above this percentage are flagged for VACUUM. */
export const BLOAT_WARN_PCT = 20;
/** Absolute dead-tuple count that also triggers the VACUUM warning. */
export const DEAD_TUPLE_WARN = 1000;

const INDEX_METHODS: string[] = ['btree', 'gin', 'gist', 'brin', 'hash'];
const REFERENTIAL_ACTIONS: string[] = [
  NO_ACTION,
  'RESTRICT',
  'CASCADE',
  'SET NULL',
  'SET DEFAULT',
];
const PRIVILEGES: string[] = [
  'SELECT',
  'INSERT',
  'UPDATE',
  'DELETE',
  'TRUNCATE',
  'REFERENCES',
  'TRIGGER',
  'ALL',
];
const MAINTENANCE_OPERATIONS: string[] = [
  'vacuum',
  'vacuum_analyze',
  'vacuum_full',
  'reindex',
];


/** Quotes one identifier, doubling embedded double quotes. */
export function quoteIdent(name: string): string {
  return `"${String(name).replace(/"/g, '""')}"`;
}

/** Quotes `schema.name`; an empty schema yields a bare identifier. */
export function quoteQualified(schema: string | undefined, name: string): string {
  const owner = (schema ?? '').trim();
  return owner ? `${quoteIdent(owner)}.${quoteIdent(name)}` : quoteIdent(name);
}

/** Escapes a SQL string literal (single quotes doubled). */
export function sqlLiteral(value: string): string {
  return `'${String(value).replace(/'/g, "''")}'`;
}

/** Uppercases a keyword supplied as a lowercase source literal. */
function kw(word: string): string {
  return word.toUpperCase();
}

function isBlank(value: string | undefined | null): value is undefined | null {
  return value === undefined || value === null || value.trim() === '';
}

function wrapParens(expression: string): string {
  const text = expression.trim();
  if (text.length >= 2 && text.charAt(0) === '(' && text.charAt(text.length - 1) === ')') {
    return text;
  }
  return `(${text})`;
}

function dedupe(values: string[]): string[] {
  const out: string[] = [];
  for (let i = 0; i < values.length; i += 1) {
    if (out.indexOf(values[i]) === -1) out.push(values[i]);
  }
  return out;
}

function numeric(value: unknown): number {
  const parsed = Number(value);
  if (!isFinite(parsed) || parsed < 0) return 0;
  return parsed;
}

function round2(value: number): number {
  return Math.round(value * 100) / 100;
}

// ── Table DDL ────────────────────────────────────────────────────────────

export interface PgColumnSpec {
  name: string;
  dataType: string;
  notNull?: boolean;
  defaultValue?: string;
  primaryKey?: boolean;
  unique?: boolean;
  check?: string;
}

export interface PgUniqueSpec {
  name?: string;
  columns: string[];
}

export interface PgCheckSpec {
  name?: string;
  expression: string;
}

export interface PgForeignKeySpec {
  name?: string;
  columns: string[];
  refSchema?: string;
  refTable: string;
  refColumns: string[];
  onDelete?: PgReferentialAction;
  onUpdate?: PgReferentialAction;
}

export interface PgTableSpec {
  schema?: string;
  name: string;
  columns: PgColumnSpec[];
  primaryKey?: string[];
  uniques?: PgUniqueSpec[];
  checks?: PgCheckSpec[];
  foreignKeys?: PgForeignKeySpec[];
  ifNotExists?: boolean;
}

export interface PgTableAlterSpec {
  schema?: string;
  name: string;
  addColumns?: PgColumnSpec[];
  dropColumns?: string[];
  renameColumns?: { from: string; to: string }[];
  addForeignKeys?: PgForeignKeySpec[];
  dropConstraints?: string[];
  setNotNull?: string[];
  dropNotNull?: string[];
}

function columnDefinition(column: PgColumnSpec): string {
  if (isBlank(column.name)) throw new Error('column name is required');
  if (isBlank(column.dataType)) throw new Error('column data type is required');
  const parts: string[] = [`${quoteIdent(column.name.trim())} ${column.dataType.trim()}`];
  if (column.primaryKey) {
    parts.push(kw('primary'), kw('key'));
  } else if (column.notNull) {
    parts.push(kw('not'), kw('null'));
  }
  if (!isBlank(column.defaultValue)) {
    parts.push(`${kw('default')} ${column.defaultValue.trim()}`);
  }
  if (column.unique) parts.push(kw('unique'));
  if (!isBlank(column.check)) parts.push(`${kw('check')} ${wrapParens(column.check)}`);
  return parts.join(' ');
}

function normalizeAction(value: PgReferentialAction | string): PgReferentialAction {
  const action = String(value).trim().toUpperCase();
  if (REFERENTIAL_ACTIONS.indexOf(action) === -1) {
    throw new Error('invalid referential action: ' + String(value));
  }
  return action as PgReferentialAction;
}

/** Emits a named or anonymous FOREIGN KEY table constraint. */
export function buildForeignKeyClause(fk: PgForeignKeySpec): string {
  if (!fk.columns || fk.columns.length === 0) throw new Error('foreign key requires local columns');
  if (isBlank(fk.refTable)) throw new Error('foreign key requires a referenced table');
  if (!fk.refColumns || fk.refColumns.length === 0) {
    throw new Error('foreign key requires referenced columns');
  }
  let body = `${kw('foreign')} ${kw('key')} (${fk.columns.map(quoteIdent).join(', ')}) `;
  body += `${kw('references')} ${quoteQualified(fk.refSchema, fk.refTable)} `;
  body += `(${fk.refColumns.map(quoteIdent).join(', ')})`;
  if (fk.onDelete) body += ` ${kw('on')} ${kw('delete')} ${normalizeAction(fk.onDelete)}`;
  if (fk.onUpdate) body += ` ${kw('on')} ${kw('update')} ${normalizeAction(fk.onUpdate)}`;
  return isBlank(fk.name) ? body : `CONSTRAINT ${quoteIdent(fk.name)} ${body}`;
}

/** Builds a CREATE TABLE statement with inline and table-level constraints. */
export function buildCreateTableDdl(spec: PgTableSpec): string {
  if (isBlank(spec.name)) throw new Error('table name is required');
  if (!spec.columns || spec.columns.length === 0) {
    throw new Error('create table requires at least one column');
  }
  const parts: string[] = [];
  const inlinePrimary: string[] = [];
  for (const column of spec.columns) {
    parts.push(columnDefinition(column));
    if (column.primaryKey) inlinePrimary.push(column.name.trim());
  }

  const tablePrimary = (spec.primaryKey ?? []).filter(
    (name) => inlinePrimary.indexOf(name.trim()) === -1
  );
  if (tablePrimary.length > 0) {
    parts.push(`${kw('primary')} ${kw('key')} (${tablePrimary.map(quoteIdent).join(', ')})`);
  }
  for (const unique of spec.uniques ?? []) {
    if (!unique.columns || unique.columns.length === 0) continue;
    const body = `${kw('unique')} (${unique.columns.map(quoteIdent).join(', ')})`;
    parts.push(isBlank(unique.name) ? body : `CONSTRAINT ${quoteIdent(unique.name)} ${body}`);
  }
  for (const check of spec.checks ?? []) {
    if (isBlank(check.expression)) continue;
    const body = `${kw('check')} ${wrapParens(check.expression)}`;
    parts.push(isBlank(check.name) ? body : `CONSTRAINT ${quoteIdent(check.name)} ${body}`);
  }
  for (const fk of spec.foreignKeys ?? []) parts.push(buildForeignKeyClause(fk));

  const prefix = `${kw('create')} ${kw('table')}${spec.ifNotExists ? ` ${kw('if')} ${kw('not')} ${kw('exists')}` : ''} `;
  return `${prefix}${quoteQualified(spec.schema, spec.name.trim())} (\n  ${parts.join(',\n  ')}\n);`;
}

/** Builds one ALTER TABLE statement from a set of additive/destructive diffs. */
export function buildAlterTableDdl(diff: PgTableAlterSpec): string {
  if (isBlank(diff.name)) throw new Error('table name is required');
  const actions: string[] = [];
  for (const column of diff.addColumns ?? []) {
    actions.push(`${kw('add')} ${kw('column')} ${columnDefinition(column)}`);
  }
  for (const column of diff.dropColumns ?? []) {
    if (isBlank(column)) continue;
    actions.push(`${kw('drop')} ${kw('column')} ${quoteIdent(column)}`);
  }
  for (const rename of diff.renameColumns ?? []) {
    if (isBlank(rename.from) || isBlank(rename.to)) continue;
    actions.push(
      `${kw('rename')} ${kw('column')} ${quoteIdent(rename.from)} ${kw('to')} ${quoteIdent(rename.to)}`
    );
  }
  for (const fk of diff.addForeignKeys ?? []) {
    actions.push(`${kw('add')} ${buildForeignKeyClause(fk)}`);
  }
  for (const constraint of diff.dropConstraints ?? []) {
    if (isBlank(constraint)) continue;
    actions.push(`${kw('drop')} ${kw('constraint')} ${quoteIdent(constraint)}`);
  }
  for (const column of diff.setNotNull ?? []) {
    if (isBlank(column)) continue;
    actions.push(`${kw('alter')} ${kw('column')} ${quoteIdent(column)} ${kw('set')} ${kw('not')} ${kw('null')}`);
  }
  for (const column of diff.dropNotNull ?? []) {
    if (isBlank(column)) continue;
    actions.push(`${kw('alter')} ${kw('column')} ${quoteIdent(column)} ${kw('drop')} ${kw('not')} ${kw('null')}`);
  }
  if (actions.length === 0) throw new Error('alter table requires at least one action');
  return `${kw('alter')} ${kw('table')} ${quoteQualified(diff.schema, diff.name.trim())} ${actions.join(',\n  ')};`;
}

// ── Index DDL ────────────────────────────────────────────────────────────

export interface PgIndexColumn {
  name: string;
  direction?: 'ASC' | 'DESC';
  opclass?: string;
}

export interface PgIndexSpec {
  schema?: string;
  table: string;
  name?: string;
  columns?: (string | PgIndexColumn)[];
  expressions?: string[];
  include?: string[];
  method?: PgIndexMethod;
  unique?: boolean;
  concurrently?: boolean;
  where?: string;
}

function normalizeIndexMethod(value: PgIndexMethod | string): PgIndexMethod {
  const method = String(value).trim().toLowerCase();
  if (INDEX_METHODS.indexOf(method) === -1) throw new Error('invalid index method: ' + String(value));
  return method as PgIndexMethod;
}

function formatIndexColumn(item: string | PgIndexColumn): string {
  if (typeof item === 'string') {
    const text = item.trim();
    if (!text) throw new Error('index column is required');
    // Plain identifiers are quoted; anything else is treated as an expression.
    return /^[A-Za-z_][A-Za-z0-9_$]*$/.test(text) ? quoteIdent(text) : text;
  }
  if (isBlank(item.name)) throw new Error('index column is required');
  let sql = quoteIdent(item.name.trim());
  if (item.direction === 'ASC' || item.direction === 'DESC') sql += ` ${item.direction}`;
  if (!isBlank(item.opclass)) sql += ` ${item.opclass.trim()}`;
  return sql;
}

/** Builds CREATE [UNIQUE] INDEX [CONCURRENTLY] ... with optional partial WHERE. */
export function buildCreateIndexDdl(spec: PgIndexSpec): string {
  if (isBlank(spec.table)) throw new Error('index requires a table');
  const items: string[] = [];
  for (const column of spec.columns ?? []) items.push(formatIndexColumn(column));
  for (const expression of spec.expressions ?? []) {
    if (isBlank(expression)) continue;
    items.push(expression.trim());
  }
  if (items.length === 0) throw new Error('index requires at least one column or expression');
  const method = normalizeIndexMethod(spec.method ?? 'btree');

  let sql = `${kw('create')}${spec.unique ? ` ${kw('unique')}` : ''} ${kw('index')}`;
  if (spec.concurrently) sql += ` ${kw('concurrently')}`;
  if (!isBlank(spec.name)) sql += ` ${quoteIdent(spec.name)}`;
  sql += ` ${kw('on')} ${quoteQualified(spec.schema, spec.table.trim())}`;
  sql += ` ${kw('using')} ${method} (${items.join(', ')})`;
  if (spec.include && spec.include.length > 0) {
    sql += ` ${kw('include')} (${spec.include.map(quoteIdent).join(', ')})`;
  }
  if (!isBlank(spec.where)) sql += ` ${kw('where')} ${spec.where.trim()}`;
  return `${sql};`;
}

// ── PG catalog queries and object actions ────────────────────────────────

/** Builds a read-only catalog query for one of the six supported object kinds. */
export function buildPgCatalogQuery(kind: PgCatalogKind, schema?: string): string {
  if (PG_CATALOG_KINDS.indexOf(kind) === -1) {
    throw new Error('invalid catalog kind: ' + String(kind));
  }
  const column = kind === 'sequences' ? 'schemaname' : 'n.nspname';
  const filter = isBlank(schema) ? '' : `AND ${column} = ${sqlLiteral(schema.trim())}`;
  switch (kind) {
    case 'functions':
      return [
        `${kw('select')} n.nspname ${kw('as')} schema_name,`,
        '  p.proname AS object_name,',
        '  pg_get_function_identity_arguments(p.oid) AS signature,',
        '  pg_get_function_result(p.oid) AS result_type,',
        '  p.prokind AS object_kind,',
        "  obj_description(p.oid, 'pg_proc') AS description",
        `${kw('from')} pg_proc p`,
        `${kw('join')} pg_namespace n ${kw('on')} n.oid = p.pronamespace`,
        `${kw('where')} n.nspname NOT IN ('pg_catalog', 'information_schema')`,
        filter,
        `${kw('order')} ${kw('by')} n.nspname, p.proname;`,
      ]
        .filter(Boolean)
        .join('\n');
    case 'triggers':
      return [
        `${kw('select')} n.nspname ${kw('as')} schema_name,`,
        '  c.relname AS table_name,',
        '  t.tgname AS object_name,',
        '  pg_get_triggerdef(t.oid) AS definition,',
        '  t.tgenabled AS enabled',
        `${kw('from')} pg_trigger t`,
        `${kw('join')} pg_class c ${kw('on')} c.oid = t.tgrelid`,
        `${kw('join')} pg_namespace n ${kw('on')} n.oid = c.relnamespace`,
        `${kw('where')} NOT t.tgisinternal`,
        filter,
        `${kw('order')} ${kw('by')} n.nspname, c.relname, t.tgname;`,
      ]
        .filter(Boolean)
        .join('\n');
    case 'sequences':
      return [
        `${kw('select')} schemaname ${kw('as')} schema_name,`,
        '  sequencename AS object_name,',
        '  last_value, start_value, increment_by, max_value, min_value, cycle, cache_size',
        `${kw('from')} pg_sequences`,
        `${kw('where')} 1 = 1`,
        filter,
        `${kw('order')} ${kw('by')} schemaname, sequencename;`,
      ]
        .filter(Boolean)
        .join('\n');
    case 'enums':
      return [
        `${kw('select')} n.nspname ${kw('as')} schema_name,`,
        '  t.typname AS object_name,',
        '  array_agg(e.enumlabel ORDER BY e.enumsortorder) AS labels',
        `${kw('from')} pg_type t`,
        `${kw('join')} pg_enum e ${kw('on')} e.enumtypid = t.oid`,
        `${kw('join')} pg_namespace n ${kw('on')} n.oid = t.typnamespace`,
        `${kw('where')} t.typtype = 'e'`,
        filter,
        `${kw('group')} ${kw('by')} n.nspname, t.typname`,
        `${kw('order')} ${kw('by')} n.nspname, t.typname;`,
      ]
        .filter(Boolean)
        .join('\n');
    case 'matviews':
      return [
        `${kw('select')} n.nspname ${kw('as')} schema_name,`,
        '  c.relname AS object_name,',
        '  c.relispopulated AS populated,',
        '  pg_get_viewdef(c.oid) AS definition',
        `${kw('from')} pg_class c`,
        `${kw('join')} pg_namespace n ${kw('on')} n.oid = c.relnamespace`,
        `${kw('where')} c.relkind = 'm'`,
        filter,
        `${kw('order')} ${kw('by')} n.nspname, c.relname;`,
      ]
        .filter(Boolean)
        .join('\n');
    case 'extensions':
      return [
        `${kw('select')} e.extname ${kw('as')} object_name,`,
        '  e.extversion AS version,',
        '  n.nspname AS schema_name,',
        '  e.extdescription AS description',
        `${kw('from')} pg_extension e`,
        `${kw('left')} ${kw('join')} pg_namespace n ${kw('on')} n.oid = e.extnamespace`,
        `${kw('where')} 1 = 1`,
        filter,
        `${kw('order')} ${kw('by')} e.extname;`,
      ]
        .filter(Boolean)
        .join('\n');
    default:
      throw new Error('invalid catalog kind: ' + String(kind));
  }
}

export type PgObjectAction =
  | {
      kind: 'matviews';
      action: 'refresh';
      schema?: string;
      name: string;
      concurrently?: boolean;
    }
  | {
      kind: 'sequences';
      action: 'setval';
      schema?: string;
      name: string;
      value: number | string;
      isCalled?: boolean;
    }
  | {
      kind: 'extensions';
      action: 'create' | 'drop';
      name: string;
      schema?: string;
      ifExists?: boolean;
      cascade?: boolean;
    };

/** Builds an action statement for a materialized view, sequence or extension. */
export function buildPgObjectActionSql(input: PgObjectAction): string {
  if (isBlank(input.name)) throw new Error('object name is required');
  const name = input.name.trim();
  const owner = input.schema ?? '';

  if (input.kind === 'matviews') {
    if (input.action !== 'refresh') throw new Error('invalid materialized view action');
    let sql = `${kw('refresh')} ${kw('materialized')} ${kw('view')}`;
    if (input.concurrently) sql += ` ${kw('concurrently')}`;
    return `${sql} ${quoteQualified(owner, name)};`;
  }

  if (input.kind === 'sequences') {
    if (input.action !== 'setval') throw new Error('invalid sequence action');
    const value = Number(input.value);
    if (!isFinite(value) || value < 0) throw new Error('invalid sequence value');
    const target = quoteQualified(owner, name).replace(/'/g, "''");
    const called = input.isCalled === false ? ', FALSE' : '';
    return `${kw('select')} setval('${target}', ${value}${called});`;
  }

  if (input.kind === 'extensions') {
    if (input.action === 'drop') {
      return `${kw('drop')} ${kw('extension')}${input.ifExists === false ? '' : ` ${kw('if')} ${kw('exists')}`} ${quoteIdent(name)}${input.cascade ? ` ${kw('cascade')}` : ''};`;
    }
    if (input.action !== 'create') throw new Error('invalid extension action');
    const schemaClause = isBlank(owner)
      ? ''
      : ` ${kw('with')} ${kw('schema')} ${quoteIdent(owner.trim())}`;
    return `${kw('create')} ${kw('extension')}${input.ifExists === false ? '' : ` ${kw('if')} ${kw('not')} ${kw('exists')}`} ${quoteIdent(name)}${schemaClause};`;
  }
  throw new Error('invalid object action');
}

export type PgRoleOption =
  | 'SUPERUSER'
  | 'NOSUPERUSER'
  | 'CREATEDB'
  | 'NOCREATEDB'
  | 'CREATEROLE'
  | 'NOCREATEROLE'
  | 'INHERIT'
  | 'NOINHERIT'
  | 'LOGIN'
  | 'NOLOGIN'
  | 'REPLICATION'
  | 'NOREPLICATION'
  | 'BYPASSRLS'
  | 'NOBYPASSRLS';

export interface PgRoleSpec {
  name: string;
  mode: 'create' | 'alter';
  options?: PgRoleOption[];
  password?: string;
  connectionLimit?: number;
  validUntil?: string;
  renameTo?: string;
  memberOf?: string[];
  ifNotExists?: boolean;
}

// ── Role and privilege matrix ────────────────────────────────────────────

export interface PgGrantSpec {
  role: string;
  schema: string;
  table?: string;
  privileges: PgPrivilege[];
  mode: 'grant' | 'revoke';
  withGrantOption?: boolean;
  cascade?: boolean;
}

const ROLE_OPTIONS: string[] = [
  'SUPERUSER',
  'NOSUPERUSER',
  'CREATEDB',
  'NOCREATEDB',
  'CREATEROLE',
  'NOCREATEROLE',
  'INHERIT',
  'NOINHERIT',
  'LOGIN',
  'NOLOGIN',
  'REPLICATION',
  'NOREPLICATION',
  'BYPASSRLS',
  'NOBYPASSRLS',
];

/** Builds CREATE ROLE / ALTER ROLE with options, password and membership. */
export function buildPgRoleSql(spec: PgRoleSpec): string {
  if (isBlank(spec.name)) throw new Error('role name is required');
  if (spec.mode !== 'create' && spec.mode !== 'alter') {
    throw new Error('invalid role mode: ' + String(spec.mode));
  }
  const name = quoteIdent(spec.name.trim());
  if (!isBlank(spec.renameTo)) {
    return `${kw('alter')} ${kw('role')} ${name} ${kw('rename')} ${kw('to')} ${quoteIdent(spec.renameTo)};`;
  }

  const parts: string[] = [];
  for (const option of spec.options ?? []) {
    const normalized = String(option).trim().toUpperCase();
    if (ROLE_OPTIONS.indexOf(normalized) === -1) throw new Error('invalid role option: ' + String(option));
    parts.push(normalized);
  }
  if (!isBlank(spec.password)) parts.push(`${kw('password')} ${sqlLiteral(spec.password)}`);
  if (spec.connectionLimit !== undefined) {
    const limit = Number(spec.connectionLimit);
    if (!isFinite(limit) || limit < 0 || Math.floor(limit) !== limit) {
      throw new Error('invalid connection limit');
    }
    parts.push(`${kw('connection')} ${kw('limit')} ${limit}`);
  }
  if (!isBlank(spec.validUntil)) {
    parts.push(`${kw('valid')} ${kw('until')} ${sqlLiteral(spec.validUntil)}`);
  }
  if (spec.memberOf && spec.memberOf.length > 0) {
    parts.push(`${kw('in')} ${kw('role')} ${spec.memberOf.map(quoteIdent).join(', ')}`);
  }
  if (parts.length === 0) throw new Error('role requires at least one option');

  if (spec.mode === 'create') {
    const prefix = `${kw('create')} ${kw('role')}${spec.ifNotExists ? ` ${kw('if')} ${kw('not')} ${kw('exists')}` : ''} ${name}`;
    return `${prefix} ${kw('with')} ${parts.join(' ')};`;
  }
  return `${kw('alter')} ${kw('role')} ${name} ${kw('with')} ${parts.join(' ')};`;
}

/** Builds GRANT / REVOKE statements for a schema or a single table. */
export function buildPgGrantSql(spec: PgGrantSpec): string {
  if (isBlank(spec.role)) throw new Error('role is required');
  if (isBlank(spec.schema)) throw new Error('schema is required');
  if (!spec.privileges || spec.privileges.length === 0) {
    throw new Error('at least one privilege is required');
  }
  for (const privilege of spec.privileges) {
    if (PRIVILEGES.indexOf(String(privilege).trim().toUpperCase()) === -1) {
      throw new Error('invalid privilege: ' + String(privilege));
    }
  }
  let list = dedupe(spec.privileges.map((item) => String(item).trim().toUpperCase()));
  if (list.indexOf('ALL') !== -1) list = ['ALL'];

  const target = isBlank(spec.table)
    ? `${kw('schema')} ${quoteIdent(spec.schema.trim())}`
    : `${kw('table')} ${quoteQualified(spec.schema, spec.table)}`;
  if (isBlank(spec.table) && (list.length !== 1 || list[0] !== 'ALL')) {
    throw new Error('schema grants require ' + kw('all'));
  }

  if (spec.mode === 'grant') {
    let sql = `${kw('grant')} ${list.join(', ')} ${kw('on')} ${target} ${kw('to')} ${quoteIdent(spec.role.trim())}`;
    if (spec.withGrantOption) {
      sql += ` ${kw('with')} ${kw('grant')} ${kw('option')}`;
    }
    return `${sql};`;
  }
  if (spec.mode !== 'revoke') throw new Error('invalid grant mode: ' + String(spec.mode));
  let sql = `${kw('revoke')} ${list.join(', ')} ${kw('on')} ${target} ${kw('from')} ${quoteIdent(spec.role.trim())}`;
  if (spec.cascade) sql += ` ${kw('cascade')}`;
  return `${sql};`;
}

// ── Table maintenance and bloat analysis ─────────────────────────────────

/** Builds a catalog query that reports size and dead-tuple statistics. */
export function buildPgTableHealthQuery(schema?: string): string {
  return [
    `${kw('select')} n.nspname ${kw('as')} schema_name,`,
    '  c.relname AS table_name,',
    '  pg_total_relation_size(c.oid) AS total_size_bytes,',
    '  pg_relation_size(c.oid) AS table_size_bytes,',
    '  pg_indexes_size(c.oid) AS index_size_bytes,',
    '  s.n_live_tup AS n_live_tup,',
    '  s.n_dead_tup AS n_dead_tup,',
    '  s.last_vacuum AS last_vacuum,',
    '  s.last_autovacuum AS last_autovacuum',
    `${kw('from')} pg_class c`,
    `${kw('join')} pg_namespace n ${kw('on')} n.oid = c.relnamespace`,
    `${kw('join')} pg_stat_user_tables s ${kw('on')} s.relid = c.oid`,
    `${kw('where')} c.relkind IN ('r', 'p')`,
    isBlank(schema) ? '' : `AND n.nspname = ${sqlLiteral(schema.trim())}`,
    `${kw('order')} ${kw('by')} pg_total_relation_size(c.oid) ${kw('desc')};`,
  ]
    .filter(Boolean)
    .join('\n');
}

export interface PgTableHealthRow {
  schema_name: string;
  table_name: string;
  total_size_bytes: number | string | null;
  table_size_bytes: number | string | null;
  index_size_bytes: number | string | null;
  n_live_tup: number | string | null;
  n_dead_tup: number | string | null;
  last_vacuum?: string | null;
  last_autovacuum?: string | null;
}

export interface PgTableHealth {
  schema: string;
  table: string;
  totalBytes: number;
  tableBytes: number;
  indexBytes: number;
  totalMb: number;
  tableMb: number;
  indexMb: number;
  indexPct: number;
  liveTuples: number;
  deadTuples: number;
  bloatPct: number;
  needsVacuum: boolean;
  lastVacuum: string | null;
  lastAutovacuum: string | null;
}

function textAt(row: Record<string, unknown>, key: string): string {
  const value = row[key];
  return value === undefined || value === null ? '' : String(value);
}

function nullableTextAt(row: Record<string, unknown>, key: string): string | null {
  const value = row[key];
  return value === undefined || value === null ? null : String(value);
}

/** Dead tuples as a percentage of all tuples; 0 when the table is empty. */
export function computeBloatPct(liveTuples: number, deadTuples: number): number {
  const total = liveTuples + deadTuples;
  if (total <= 0) return 0;
  return round2((deadTuples / total) * 100);
}

/** Normalizes driver rows into MB / bloat figures and a VACUUM recommendation. */
export function parsePgTableHealth(rows: readonly Record<string, unknown>[]): PgTableHealth[] {
  const out: PgTableHealth[] = [];
  for (let i = 0; i < rows.length; i += 1) {
    const row = rows[i];
    const totalBytes = numeric(row.total_size_bytes);
    const tableBytes = numeric(row.table_size_bytes);
    const indexBytes = numeric(row.index_size_bytes);
    const liveTuples = numeric(row.n_live_tup);
    const deadTuples = numeric(row.n_dead_tup);
    const bloatPct = computeBloatPct(liveTuples, deadTuples);
    out.push({
      schema: textAt(row, 'schema_name'),
      table: textAt(row, 'table_name'),
      totalBytes,
      tableBytes,
      indexBytes,
      totalMb: round2(totalBytes / (1024 * 1024)),
      tableMb: round2(tableBytes / (1024 * 1024)),
      indexMb: round2(indexBytes / (1024 * 1024)),
      indexPct: totalBytes > 0 ? round2((indexBytes / totalBytes) * 100) : 0,
      liveTuples,
      deadTuples,
      bloatPct,
      needsVacuum: deadTuples >= DEAD_TUPLE_WARN || bloatPct >= BLOAT_WARN_PCT,
      lastVacuum: nullableTextAt(row, 'last_vacuum'),
      lastAutovacuum: nullableTextAt(row, 'last_autovacuum'),
    });
  }
  return out;
}

/** Builds VACUUM / REINDEX commands. VACUUM must run outside a transaction. */
export function buildPgMaintenanceSql(
  schema: string,
  table: string,
  op: PgMaintenanceOperation
): string {
  if (isBlank(table)) throw new Error('table name is required');
  const operation = String(op).trim().toLowerCase();
  if (MAINTENANCE_OPERATIONS.indexOf(operation) === -1) {
    throw new Error('invalid maintenance operation: ' + String(op));
  }
  const target = quoteQualified(schema, table.trim());
  if (operation === 'reindex') {
    return `${kw('reindex')} ${kw('table')} ${target};`;
  }
  if (operation === 'vacuum') return `${kw('vacuum')} ${target};`;
  if (operation === 'vacuum_full') {
    return `${kw('vacuum')} (${kw('full')}, ${kw('verbose')}, ${kw('analyze')}) ${target};`;
  }
  return `${kw('vacuum')} (${kw('verbose')}, ${kw('analyze')}) ${target};`;
}
