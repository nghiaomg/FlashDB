import type { ConnectionConfig, Driver, EngineKind } from '@/types';

export type { EngineKind };

export interface SqlDialect {
  id: Driver;
  label: string;
  kind: EngineKind;
  defaultPort: number;
  defaultSchema: (config?: Pick<ConnectionConfig, 'database'>) => string;
  quoteIdent: (name: string) => string;
  quoteQualified: (schema: string, table: string) => string;
  stringLiteral: (value: string) => string;
  textCast: (expression: string) => string;
  jsonCast: (literal: string) => string;
  uuidExpr: () => string;
  supportsIlike: boolean;
  formatLanguage: 'postgresql' | 'mysql' | 'duckdb';
}

function quoteWith(name: string, quote: string, escape: string): string {
  if (name.includes('.')) {
    return name
      .split('.')
      .map((part) => `${quote}${part.replaceAll(quote, escape)}${quote}`)
      .join('.');
  }
  return `${quote}${name.replaceAll(quote, escape)}${quote}`;
}

function singleQuote(value: string): string {
  return value.replace(/'/g, "''");
}

function redisSchema(config?: Pick<ConnectionConfig, 'database'>): string {
  const raw = (config?.database ?? '').trim();
  const body = raw.toLowerCase().startsWith('db') ? raw.slice(2) : raw;
  const index = /^\d+$/.test(body) ? body : '0';
  return `db${index}`;
}

const postgres: SqlDialect = {
  id: 'postgres',
  label: 'PostgreSQL',
  kind: 'sql',
  defaultPort: 5432,
  defaultSchema: () => 'public',
  quoteIdent: (name) => quoteWith(name, '"', '""'),
  quoteQualified: (schema, table) => `${quoteWith(schema, '"', '""')}.${quoteWith(table, '"', '""')}`,
  stringLiteral: (value) => `'${singleQuote(value)}'`,
  textCast: (expression) => `${expression}::text`,
  jsonCast: (literal) => `${literal}::jsonb`,
  uuidExpr: () => 'gen_random_uuid()',
  supportsIlike: true,
  formatLanguage: 'postgresql',
};

const mysql: SqlDialect = {
  id: 'mysql',
  label: 'MySQL',
  kind: 'sql',
  defaultPort: 3306,
  defaultSchema: (config) => config?.database || '',
  quoteIdent: (name) => quoteWith(name, '`', '``'),
  quoteQualified: (schema, table) => `${quoteWith(schema, '`', '``')}.${quoteWith(table, '`', '``')}`,
  stringLiteral: (value) => `'${value.replace(/\\/g, '\\\\').replace(/'/g, "''")}'`,
  textCast: (expression) => `CONVERT(${expression} USING utf8mb4)`,
  jsonCast: (literal) => `CAST(${literal} AS JSON)`,
  uuidExpr: () => 'UUID()',
  supportsIlike: false,
  formatLanguage: 'mysql',
};

const duckdb: SqlDialect = {
  id: 'duckdb',
  label: 'DuckDB',
  kind: 'sql',
  defaultPort: 0,
  defaultSchema: () => 'main',
  quoteIdent: (name) => quoteWith(name, '"', '""'),
  quoteQualified: (schema, table) => `${quoteWith(schema, '"', '""')}.${quoteWith(table, '"', '""')}`,
  stringLiteral: (value) => `'${singleQuote(value)}'`,
  textCast: (expression) => `CAST(${expression} AS VARCHAR)`,
  jsonCast: (literal) => `${literal}::JSON`,
  uuidExpr: () => 'uuid()',
  supportsIlike: true,
  formatLanguage: 'duckdb',
};

const mongodb: SqlDialect = {
  id: 'mongodb',
  label: 'MongoDB',
  kind: 'document',
  defaultPort: 27017,
  defaultSchema: (config) => config?.database || 'test',
  quoteIdent: (name) => name,
  quoteQualified: (schema, table) => `${schema}.${table}`,
  stringLiteral: (value) => `'${singleQuote(value)}'`,
  textCast: (expression) => expression,
  jsonCast: (literal) => literal,
  uuidExpr: () => '',
  supportsIlike: false,
  formatLanguage: 'postgresql',
};

const redis: SqlDialect = {
  id: 'redis',
  label: 'Redis',
  kind: 'keyvalue',
  defaultPort: 6379,
  defaultSchema: (config) => redisSchema(config),
  quoteIdent: (name) => name,
  quoteQualified: (schema, table) => `${schema}:${table}`,
  stringLiteral: (value) => `'${singleQuote(value)}'`,
  textCast: (expression) => expression,
  jsonCast: (literal) => literal,
  uuidExpr: () => '',
  supportsIlike: false,
  formatLanguage: 'postgresql',
};

const dialects: Record<Driver, SqlDialect> = {
  postgres,
  mysql,
  duckdb,
  mongodb,
  redis,
};

export function dialectFor(driver: Driver | string | null | undefined): SqlDialect {
  if (driver === 'mysql') return mysql;
  if (driver === 'duckdb') return duckdb;
  if (driver === 'mongodb') return mongodb;
  if (driver === 'redis') return redis;
  return postgres;
}

export function driverLabel(driver: Driver | string | null | undefined): string {
  return dialectFor(driver).label;
}

export function engineKind(driver: Driver | string | null | undefined): EngineKind {
  return dialectFor(driver).kind;
}

export function isSqlDriver(driver: Driver | string | null | undefined): boolean {
  return dialectFor(driver).kind === 'sql';
}
