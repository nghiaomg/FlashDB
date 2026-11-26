import type { ConnectionConfig, Driver } from '@/types';
import { formatPostgresUrl, parsePostgresUrl, type UrlParseError } from '@/lib/postgresUrl';

export interface ParsedConnectionUrl {
  driver: Driver;
  host: string;
  port: number;
  database: string;
  user: string;
  password: string;
  ssl: boolean | 'require' | 'prefer';
  connectionTimeoutMillis?: number;
  statementTimeout?: number;
  extraQuery: Record<string, string>;
  options: Record<string, string>;
}

export type ConnectionUrlResult = ParsedConnectionUrl | { error: UrlParseError };

function decode(value: string): string {
  try {
    return decodeURIComponent(value);
  } catch {
    return value;
  }
}

function encode(value: string): string {
  return encodeURIComponent(value);
}

function sslEnabled(config: ConnectionConfig): boolean {
  return config.ssl === true || config.ssl === 'require' || config.ssl === 'prefer';
}

function parseMysqlUrl(url: string): ConnectionUrlResult {
  let parsed: URL;
  try {
    parsed = new URL(url.trim());
  } catch (error) {
    return {
      error: { code: 'invalid', detail: error instanceof Error ? error.message : String(error) },
    };
  }
  const extraQuery: Record<string, string> = {};
  const knownKeys = new Set(['ssl', 'sslmode', 'connect_timeout', 'statement_timeout']);
  for (const [key, value] of parsed.searchParams.entries()) {
    if (!knownKeys.has(key)) extraQuery[key] = value;
  }
  const sslmode = parsed.searchParams.get('sslmode') ?? parsed.searchParams.get('ssl');
  const ssl = sslmode === 'require' || sslmode === 'true' || sslmode === 'required';
  const connectTimeout = parsed.searchParams.get('connect_timeout');
  const statementTimeout = parsed.searchParams.get('statement_timeout');
  return {
    driver: 'mysql',
    host: parsed.hostname || 'localhost',
    port: parsed.port ? parseInt(parsed.port, 10) : 3306,
    database: decode(parsed.pathname.replace(/^\//, '')),
    user: decode(parsed.username),
    password: decode(parsed.password),
    ssl,
    connectionTimeoutMillis: connectTimeout ? parseInt(connectTimeout, 10) * 1000 : undefined,
    statementTimeout: statementTimeout ? parseInt(statementTimeout, 10) : undefined,
    extraQuery,
    options: {},
  };
}

function parseMongoUrl(raw: string): ConnectionUrlResult {
  const srv = /^mongodb\+srv:\/\//i.test(raw);
  const normalized = srv ? raw.replace(/^mongodb\+srv:/i, 'mongodb:') : raw;
  let parsed: URL;
  try {
    parsed = new URL(normalized);
  } catch (error) {
    return {
      error: { code: 'invalid', detail: error instanceof Error ? error.message : String(error) },
    };
  }
  if (parsed.hostname.includes(',')) {
    return { error: { code: 'invalid', detail: 'multiple hosts are not supported' } };
  }
  const options: Record<string, string> = {};
  let ssl = srv;
  let timeout: number | undefined;
  for (const [key, value] of parsed.searchParams.entries()) {
    if (key === 'ssl' || key === 'tls') {
      ssl = value !== 'false' && value !== '0';
    } else if (key === 'connectTimeoutMS') {
      const parsedTimeout = parseInt(value, 10);
      if (!Number.isNaN(parsedTimeout)) timeout = parsedTimeout;
    } else {
      options[key] = value;
    }
  }
  if (srv) options.srv = 'true';
  return {
    driver: 'mongodb',
    host: parsed.hostname || 'localhost',
    port: parsed.port ? parseInt(parsed.port, 10) : 27017,
    database: decode(parsed.pathname.replace(/^\//, '')),
    user: decode(parsed.username),
    password: decode(parsed.password),
    ssl,
    connectionTimeoutMillis: timeout,
    extraQuery: {},
    options,
  };
}

function parseRedisUrl(url: string): ConnectionUrlResult {
  const trimmed = url.trim();
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch (error) {
    return {
      error: { code: 'invalid', detail: error instanceof Error ? error.message : String(error) },
    };
  }
  const options: Record<string, string> = {};
  for (const [key, value] of parsed.searchParams.entries()) {
    options[key] = value;
  }
  const database = decode(parsed.pathname.replace(/^\//, '')) || '0';
  return {
    driver: 'redis',
    host: parsed.hostname || 'localhost',
    port: parsed.port ? parseInt(parsed.port, 10) : 6379,
    database,
    user: decode(parsed.username),
    password: decode(parsed.password),
    ssl: /^rediss:/i.test(trimmed),
    extraQuery: {},
    options,
  };
}

function parseDuckDbUrl(url: string): ConnectionUrlResult {
  const trimmed = url.trim();
  const lower = trimmed.toLowerCase();
  if (lower === 'duckdb://:memory:' || lower === 'duckdb::memory:' || lower === ':memory:') {
    return {
      driver: 'duckdb',
      host: 'localhost',
      port: 0,
      database: ':memory:',
      user: '',
      password: '',
      ssl: false,
      extraQuery: {},
      options: {},
    };
  }
  if (!lower.startsWith('duckdb://')) {
    return { error: { code: 'scheme' } };
  }
  let raw = decode(trimmed.slice('duckdb://'.length));
  if (/^\/[A-Za-z]:\//.test(raw)) raw = raw.slice(1);
  if (!raw) return { error: { code: 'empty' } };
  return {
    driver: 'duckdb',
    host: 'localhost',
    port: 0,
    database: raw,
    user: '',
    password: '',
    ssl: false,
    extraQuery: {},
    options: {},
  };
}

export function parseConnectionUrl(url: string): ConnectionUrlResult {
  if (!url || !url.trim()) return { error: { code: 'empty' } };
  const trimmed = url.trim();
  if (/^mysql:\/\//i.test(trimmed) || /^mariadb:\/\//i.test(trimmed)) {
    return parseMysqlUrl(trimmed.replace(/^mariadb:\/\//i, 'mysql://'));
  }
  if (/^mongodb(\+srv)?:\/\//i.test(trimmed)) {
    return parseMongoUrl(trimmed);
  }
  if (/^redis(s)?:\/\//i.test(trimmed)) {
    return parseRedisUrl(trimmed);
  }
  if (/^duckdb:/i.test(trimmed)) {
    return parseDuckDbUrl(trimmed);
  }
  if (/^postgres(ql)?:\/\//i.test(trimmed)) {
    const parsed = parsePostgresUrl(trimmed);
    if ('error' in parsed) return { error: parsed.error };
    const ssl: ConnectionConfig['ssl'] =
      parsed.sslmode === 'require' ||
      parsed.sslmode === 'verify-ca' ||
      parsed.sslmode === 'verify-full'
        ? 'require'
        : parsed.sslmode === 'prefer' || parsed.sslmode === 'allow'
          ? 'prefer'
          : parsed.sslmode === 'disable'
            ? false
            : false;
    return {
      driver: 'postgres',
      host: parsed.host,
      port: parsed.port,
      database: parsed.database,
      user: parsed.user,
      password: parsed.password,
      ssl,
      connectionTimeoutMillis: parsed.connectTimeoutMillis,
      statementTimeout: parsed.statementTimeout,
      extraQuery: parsed.extraQuery,
      options: {},
    };
  }
  return { error: { code: 'scheme' } };
}

export function urlToConfig(
  url: string,
  base: Partial<ConnectionConfig> = {}
): { config: ConnectionConfig; warnings: string[] } | { error: UrlParseError } {
  const parsed = parseConnectionUrl(url);
  if ('error' in parsed) return { error: parsed.error };
  const passThrough = parsed.driver === 'mongodb' || parsed.driver === 'redis';
  const warnings = passThrough ? [] : Object.keys(parsed.extraQuery);
  const options = Object.keys(parsed.options).length > 0 ? parsed.options : undefined;
  const config: ConnectionConfig = {
    ...base,
    id: base.id ?? `conn-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`,
    name: base.name ?? '',
    driver: parsed.driver,
    host: parsed.host,
    port: parsed.port,
    database: parsed.database,
    user: parsed.user,
    password: parsed.password,
    ssl: parsed.ssl,
    env: base.env ?? 'local',
    envLabel: base.envLabel,
    color: base.color,
    connectionTimeoutMillis: parsed.connectionTimeoutMillis ?? 5000,
    statementTimeout: parsed.statementTimeout ?? 30000,
    options,
  };
  return { config, warnings };
}

function credentials(config: ConnectionConfig, includePassword: boolean): string {
  const password = includePassword && config.password ? `:${encode(config.password)}` : '';
  if (!config.user && !password) return '';
  const user = config.user ? encode(config.user) : '';
  return `${user}${password}@`;
}

function formatOptions(config: ConnectionConfig, skip: Set<string> = new Set()): string {
  const params: string[] = [];
  for (const [key, value] of Object.entries(config.options ?? {})) {
    if (skip.has(key)) continue;
    params.push(`${encode(key)}=${encode(value)}`);
  }
  return params.length ? `?${params.join('&')}` : '';
}

export function formatConnectionUrl(
  config: ConnectionConfig,
  includePassword = false
): string {
  if (config.driver === 'postgres') {
    return formatPostgresUrl(config, { includePassword });
  }
  if (config.driver === 'mysql') {
    const userInfo = config.user
      ? `${encode(config.user)}${
          includePassword && config.password ? `:${encode(config.password)}` : ''
        }@`
      : '';
    const params: string[] = [];
    if (config.ssl === 'require') params.push('ssl=require');
    else if (config.ssl === true || config.ssl === 'prefer') params.push('ssl=true');
    if (config.connectionTimeoutMillis) {
      params.push(`connect_timeout=${Math.round(config.connectionTimeoutMillis / 1000)}`);
    }
    if (config.statementTimeout) params.push(`statement_timeout=${config.statementTimeout}`);
    const query = params.length ? `?${params.join('&')}` : '';
    return `mysql://${userInfo}${config.host}:${config.port}/${config.database}${query}`;
  }
  if (config.driver === 'mongodb') {
    const srv = config.options?.srv === 'true';
    const scheme = srv ? 'mongodb+srv' : 'mongodb';
    const target = srv ? config.host : `${config.host}:${config.port}`;
    const path = config.database ? `/${encode(config.database)}` : '';
    const params: string[] = [];
    if (sslEnabled(config)) params.push('tls=true');
    const extra = formatOptions(config, new Set(['srv', 'tls', 'ssl', 'connectTimeoutMS']));
    if (extra) params.push(extra.slice(1));
    if (config.connectionTimeoutMillis) {
      params.push(['connectTimeoutMS', Math.round(config.connectionTimeoutMillis)].join('='));
    }
    const query = params.length ? `?${params.join('&')}` : '';
    return `${scheme}://${credentials(config, includePassword)}${target}${path}${query}`;
  }
  if (config.driver === 'redis') {
    const scheme = sslEnabled(config) ? 'rediss' : 'redis';
    const path = config.database ? `/${encode(config.database)}` : '';
    return `${scheme}://${credentials(config, includePassword)}${config.host}:${config.port}${path}${formatOptions(config, new Set(['tls']))}`;
  }
  const path = config.database === ':memory:' ? ':memory:' : config.database;
  return `duckdb://${path}`;
}
