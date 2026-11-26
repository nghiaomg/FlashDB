import type { ConnectionConfig } from '@/types';

export interface ParsedUrl {
  user: string;
  password: string;
  host: string;
  port: number;
  database: string;
  sslmode?: 'disable' | 'allow' | 'prefer' | 'require' | 'verify-ca' | 'verify-full';
  connectTimeoutMillis?: number;
  statementTimeout?: number;
  applicationName?: string;
  extraQuery: Record<string, string>;
}

export interface UrlParseError {
  code: 'empty' | 'scheme' | 'invalid';
  detail?: string;
}

const DEFAULT_PORT = 5432;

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

function parseSslmode(value: string | undefined): ParsedUrl['sslmode'] {
  if (!value) return undefined;
  const normalized = value.toLowerCase();
  if (['disable', 'allow', 'prefer', 'require', 'verify-ca', 'verify-full'].includes(normalized)) {
    return normalized as ParsedUrl['sslmode'];
  }
  return undefined;
}

function parseIntOrUndefined(value: string | undefined): number | undefined {
  if (!value) return undefined;
  const parsed = parseInt(value, 10);
  return Number.isFinite(parsed) ? parsed : undefined;
}

export function parsePostgresUrl(url: string): ParsedUrl | { error: UrlParseError } {
  if (!url || typeof url !== 'string') {
    return { error: { code: 'empty' } };
  }
  const trimmed = url.trim();
  if (!/^postgres(ql)?:\/\//i.test(trimmed)) {
    return { error: { code: 'scheme' } };
  }
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch (error) {
    return {
      error: { code: 'invalid', detail: error instanceof Error ? error.message : String(error) },
    };
  }

  const database = parsed.pathname.replace(/^\//, '');
  const extraQuery: Record<string, string> = {};
  const knownKeys = new Set([
    'sslmode',
    'ssl',
    'connect_timeout',
    'statement_timeout',
    'application_name',
  ]);
  for (const [key, value] of parsed.searchParams.entries()) {
    if (!knownKeys.has(key)) extraQuery[key] = value;
  }

  const connectTimeoutRaw = parsed.searchParams.get('connect_timeout') ?? undefined;
  const statementTimeoutRaw = parsed.searchParams.get('statement_timeout') ?? undefined;

  return {
    user: decode(parsed.username),
    password: decode(parsed.password),
    host: parsed.hostname || 'localhost',
    port: parsed.port ? parseInt(parsed.port, 10) : DEFAULT_PORT,
    database,
    sslmode: parseSslmode(parsed.searchParams.get('sslmode') ?? undefined),
    connectTimeoutMillis: connectTimeoutRaw ? parseIntOrUndefined(connectTimeoutRaw)! * 1000 : undefined,
    statementTimeout: parseIntOrUndefined(statementTimeoutRaw),
    applicationName: parsed.searchParams.get('application_name') ?? undefined,
    extraQuery,
  };
}

export function formatPostgresUrl(
  config: ConnectionConfig,
  options?: { includePassword?: boolean }
): string {
  const includePassword = options?.includePassword !== false;
  const userInfo = config.user
    ? `${encode(config.user)}${includePassword && config.password ? `:${encode(config.password)}` : ''}@`
    : '';
  const port = config.port || DEFAULT_PORT;
  let url = `postgresql://${userInfo}${config.host}:${port}/${config.database}`;

  const params: string[] = [];
  if (config.ssl === true) params.push('ssl=true');
  else if (config.ssl === 'require') params.push('sslmode=require');
  else if (config.ssl === 'prefer') params.push('sslmode=prefer');
  if (config.connectionTimeoutMillis) {
    params.push(`connect_timeout=${Math.round(config.connectionTimeoutMillis / 1000)}`);
  }
  if (config.statementTimeout) {
    params.push(`statement_timeout=${config.statementTimeout}`);
  }
  if (params.length) url += `?${params.join('&')}`;
  return url;
}
