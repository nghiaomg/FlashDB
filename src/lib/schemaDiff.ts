import type { SqlDialect } from '@/lib/dialect';

export interface DiffColumn {
  name: string;
  dataType: string;
  nullable?: boolean;
  isPk?: boolean;
  defaultValue?: string | null;
}

export interface DiffTable {
  schema?: string;
  name: string;
  columns: DiffColumn[];
}

export interface SchemaDiffOptions {
  dialect: SqlDialect;
  includeDrops?: boolean;
  caseInsensitiveNames?: boolean;
}

export type SchemaChangeKind =
  | 'create_table'
  | 'drop_table'
  | 'add_column'
  | 'drop_column'
  | 'alter_column_type'
  | 'alter_column_nullability'
  | 'alter_column_default';

export interface SchemaDiffStep {
  kind: SchemaChangeKind;
  table: string;
  column?: string;
  destructive: boolean;
  sql: string;
}

export interface SchemaDiffResult {
  dialect: SqlDialect;
  hasChanges: boolean;
  summary: {
    tablesAdded: number;
    tablesDropped: number;
    columnsAdded: number;
    columnsDropped: number;
    columnsModified: number;
  };
  warnings: string[];
  steps: SchemaDiffStep[];
}

const kw = (word: string): string => word.toUpperCase();

const TYPE_SYNONYMS: Record<string, string> = {
  int4: 'integer',
  integer: 'integer',
  int2: 'smallint',
  smallint: 'smallint',
  int8: 'bigint',
  bigint: 'bigint',
  bool: 'boolean',
  boolean: 'boolean',
  float4: 'real',
  real: 'real',
  float8: 'double precision',
  'double precision': 'double precision',
  decimal: 'numeric',
  numeric: 'numeric',
  varchar: 'varchar',
  'character varying': 'varchar',
  timestamp: 'timestamp',
  'timestamp without time zone': 'timestamp',
  timestamptz: 'timestamptz',
  'timestamp with time zone': 'timestamptz',
};

function normalizeType(value: string): string {
  const raw = typeof value === 'string' ? value.trim().toLowerCase() : '';
  const match = /^([a-z][a-z0-9_ ]*)\s*(\(\d+(,\d+)?\))?$/.exec(raw);
  if (!match) return 'text';
  const base = TYPE_SYNONYMS[match[1]] ?? match[1];
  return `${base}${match[2] ?? ''}`;
}

function sqlType(value: string): string {
  const raw = typeof value === 'string' ? value.trim() : '';
  return /^[a-z][a-z0-9_ ]*(\(\d+(,\d+)?\))?$/i.test(raw) ? raw : 'text';
}

function normalizeName(value: string, insensitive: boolean): string {
  return insensitive ? value.trim().toLowerCase() : value.trim();
}

function tableKey(table: DiffTable, insensitive: boolean): string {
  const schema = normalizeName(table.schema ?? '', insensitive);
  const name = normalizeName(table.name, insensitive);
  return schema ? `${schema}.${name}` : name;
}

function defaultKey(value: string | null | undefined): string | null {
  if (value === null || value === undefined || String(value).trim() === '') return null;
  return String(value).trim().toLowerCase();
}

function defaultLiteral(dialect: SqlDialect, value: string): string {
  const raw = value.trim();
  if (/^-?\d+(\.\d+)?$/.test(raw)) return raw;
  if (/^(true|false|null)$/i.test(raw)) return kw(raw);
  if (/^[a-z_][a-z0-9_]*\(\)$/i.test(raw)) return raw;
  return dialect.stringLiteral(raw);
}

function qualified(dialect: SqlDialect, table: DiffTable): string {
  return table.schema
    ? dialect.quoteQualified(table.schema, table.name)
    : dialect.quoteIdent(table.name);
}

function createTableSql(dialect: SqlDialect, table: DiffTable): string {
  const parts = table.columns.map((column) => {
    const nullability = column.nullable === false ? ` ${kw('not null')}` : '';
    return `${dialect.quoteIdent(column.name)} ${sqlType(column.dataType)}${nullability}`;
  });
  const keys = table.columns.filter((column) => column.isPk).map((column) => column.name);
  if (keys.length > 0) {
    parts.push(`${kw('primary key')} (${keys.map((key) => dialect.quoteIdent(key)).join(', ')})`);
  }
  return `${kw('create table')} ${qualified(dialect, table)} (${parts.join(', ')});`;
}

function addColumnSql(dialect: SqlDialect, table: DiffTable, column: DiffColumn): string {
  const nullability = column.nullable === false ? ` ${kw('not null')}` : '';
  const defaultValue =
    column.defaultValue === null || column.defaultValue === undefined
      ? ''
      : ` ${kw('default')} ${defaultLiteral(dialect, String(column.defaultValue))}`;
  return `${kw('alter table')} ${qualified(dialect, table)} ${kw('add column')} ${dialect.quoteIdent(
    column.name
  )} ${sqlType(column.dataType)}${nullability}${defaultValue};`;
}

function dropColumnSql(dialect: SqlDialect, table: DiffTable, column: DiffColumn): string {
  return `${kw('alter table')} ${qualified(dialect, table)} ${kw('drop column')} ${dialect.quoteIdent(
    column.name
  )};`;
}

function alterSteps(
  dialect: SqlDialect,
  table: DiffTable,
  before: DiffColumn,
  after: DiffColumn
): { kind: SchemaChangeKind; sql: string }[] {
  const name = dialect.quoteIdent(after.name);
  const target = qualified(dialect, table);
  const out: { kind: SchemaChangeKind; sql: string }[] = [];

  if (normalizeType(before.dataType) !== normalizeType(after.dataType)) {
    if (dialect.id === 'mysql') {
      // mysql combines type/nullability/default in one MODIFY COLUMN clause below
    } else {
      out.push({
        kind: 'alter_column_type',
        sql: `${kw('alter table')} ${target} ${kw('alter column')} ${name} ${kw('type')} ${sqlType(
          after.dataType
        )};`,
      });
    }
  }
  if (Boolean(before.nullable) !== Boolean(after.nullable)) {
    if (dialect.id !== 'mysql') {
      out.push({
        kind: 'alter_column_nullability',
        sql: `${kw('alter table')} ${target} ${kw('alter column')} ${name} ${
          after.nullable === false ? kw('set') + ' ' + kw('not null') : kw('drop') + ' ' + kw('not null')
        };`,
      });
    }
  }
  if (defaultKey(before.defaultValue) !== defaultKey(after.defaultValue)) {
    if (dialect.id !== 'mysql') {
      out.push({
        kind: 'alter_column_default',
        sql:
          defaultKey(after.defaultValue) === null
            ? `${kw('alter table')} ${target} ${kw('alter column')} ${name} ${kw('drop default')};`
            : `${kw('alter table')} ${target} ${kw('alter column')} ${name} ${kw('set')} ${kw(
                'default'
              )} ${defaultLiteral(dialect, String(after.defaultValue))};`,
      });
    }
  }

  const typeChanged = normalizeType(before.dataType) !== normalizeType(after.dataType);
  const nullableChanged = Boolean(before.nullable) !== Boolean(after.nullable);
  const defaultChanged = defaultKey(before.defaultValue) !== defaultKey(after.defaultValue);
  if (dialect.id === 'mysql' && (typeChanged || nullableChanged || defaultChanged)) {
    const nullability = after.nullable === false ? ` ${kw('not null')}` : ` ${kw('null')}`;
    const defaultValue =
      defaultKey(after.defaultValue) === null
        ? ''
        : ` ${kw('default')} ${defaultLiteral(dialect, String(after.defaultValue))}`;
    out.push({
      kind: typeChanged
        ? 'alter_column_type'
        : nullableChanged
          ? 'alter_column_nullability'
          : 'alter_column_default',
      sql: `${kw('alter table')} ${target} ${kw('modify column')} ${name} ${sqlType(
        after.dataType
      )}${nullability}${defaultValue};`,
    });
  }
  return out;
}

export function diffSchemas(
  sourceTables: DiffTable[],
  targetTables: DiffTable[],
  options: SchemaDiffOptions
): SchemaDiffResult {
  const insensitive = options.caseInsensitiveNames ?? false;
  const includeDrops = options.includeDrops ?? false;
  const source = [...(sourceTables ?? [])].sort((a, b) =>
    tableKey(a, insensitive).localeCompare(tableKey(b, insensitive))
  );
  const target = [...(targetTables ?? [])].sort((a, b) =>
    tableKey(a, insensitive).localeCompare(tableKey(b, insensitive))
  );
  const steps: SchemaDiffStep[] = [];
  const warnings: string[] = [];
  const summary = {
    tablesAdded: 0,
    tablesDropped: 0,
    columnsAdded: 0,
    columnsDropped: 0,
    columnsModified: 0,
  };

  if (source.length === 0) warnings.push('empty source schema');
  if (target.length === 0) warnings.push('empty target schema');

  const sourceMap = new Map(source.map((table) => [tableKey(table, insensitive), table]));
  const targetMap = new Map(target.map((table) => [tableKey(table, insensitive), table]));

  for (const table of target) {
    const existing = sourceMap.get(tableKey(table, insensitive));
    if (!existing) {
      steps.push({
        kind: 'create_table',
        table: table.name,
        destructive: false,
        sql: createTableSql(options.dialect, table),
      });
      summary.tablesAdded++;
      continue;
    }
    const before = new Map(
      [...existing.columns].sort((a, b) =>
        normalizeName(a.name, insensitive).localeCompare(normalizeName(b.name, insensitive))
      ).map((column) => [normalizeName(column.name, insensitive), column])
    );
    const after = new Map(
      [...table.columns].sort((a, b) =>
        normalizeName(a.name, insensitive).localeCompare(normalizeName(b.name, insensitive))
      ).map((column) => [normalizeName(column.name, insensitive), column])
    );
    for (const [key, column] of after) {
      const prior = before.get(key);
      if (!prior) {
        steps.push({
          kind: 'add_column',
          table: table.name,
          column: column.name,
          destructive: false,
          sql: addColumnSql(options.dialect, table, column),
        });
        summary.columnsAdded++;
        continue;
      }
      for (const step of alterSteps(options.dialect, table, prior, column)) {
        steps.push({
          ...step,
          table: table.name,
          column: column.name,
          destructive: false,
        });
        summary.columnsModified++;
      }
    }
    for (const [key, column] of before) {
      if (after.has(key)) continue;
      if (includeDrops) {
        steps.push({
          kind: 'drop_column',
          table: table.name,
          column: column.name,
          destructive: true,
          sql: dropColumnSql(options.dialect, table, column),
        });
        warnings.push('destructive drop detected');
      } else {
        warnings.push('drops excluded');
      }
      summary.columnsDropped++;
    }
  }

  for (const table of source) {
    if (targetMap.has(tableKey(table, insensitive))) continue;
    summary.tablesDropped++;
    if (includeDrops) {
      steps.push({
        kind: 'drop_table',
        table: table.name,
        destructive: true,
        sql: `${kw('drop table if exists')} ${qualified(options.dialect, table)};`,
      });
      warnings.push('destructive drop detected');
    } else {
      warnings.push('drops excluded');
    }
  }

  const uniqueWarnings = [...new Set(warnings)];
  return {
    dialect: options.dialect,
    hasChanges: steps.length > 0,
    summary,
    warnings: uniqueWarnings,
    steps,
  };
}
