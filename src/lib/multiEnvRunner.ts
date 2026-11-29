export type SqlCategory = 'READ' | 'DML' | 'DDL' | 'ADMIN';
export type AuditStatus = 'ok' | 'error';

export interface AuditEntry {
  id: string;
  ts: number;
  connectionId: string;
  sql: string;
  category: SqlCategory;
  rowCount: number | null;
  durationMs: number;
  status: AuditStatus;
  error?: string;
}

export interface AuditInput {
  connectionId: string;
  sql: string;
  category?: SqlCategory;
  rowCount?: number | null;
  durationMs?: number;
  status?: AuditStatus;
  error?: string;
  id?: string;
  ts?: number;
}

export interface EnvRun {
  envId: string;
  label: string;
  columns: string[];
  rows: Record<string, unknown>[];
  durationMs: number;
  error?: string;
}

export interface EnvCompareItem {
  envId: string;
  label: string;
  rowCount: number;
  fingerprint: string;
  durationMs: number;
  matchesBaseline: boolean;
  error?: string;
}

export interface MultiEnvCompareResult {
  baselineEnvId: string | null;
  status: 'in_sync' | 'drifted' | 'error';
  items: EnvCompareItem[];
}

const FNV_OFFSET = 0x811c9dc5;
const FNV_PRIME = 0x01000193;

function canonical(value: unknown): string {
  if (value === null || value === undefined) return '~';
  if (value instanceof Date) return `d:${value.getTime()}`;
  if (Array.isArray(value)) return `[${value.map(canonical).join(',')}]`;
  if (typeof value === 'object') {
    const record = value as Record<string, unknown>;
    return `{${Object.keys(record)
      .sort()
      .map((key) => `${key}:${canonical(record[key])}`)
      .join(',')}}`;
  }
  return `${typeof value}:${String(value)}`;
}

function fnv1a(text: string): string {
  let hash = FNV_OFFSET;
  for (let index = 0; index < text.length; index += 1) {
    hash ^= text.charCodeAt(index);
    hash = Math.imul(hash, FNV_PRIME) >>> 0;
  }
  return hash.toString(16).padStart(8, '0');
}

export function fingerprintResultSet(
  columns: string[],
  rows: Record<string, unknown>[]
): string {
  const safeColumns = Array.isArray(columns) ? columns : [];
  const safeRows = Array.isArray(rows) ? rows : [];
  const canonicalText =
    `c:${safeColumns.length}:${safeColumns.join('\u0001')}` +
    `|r:${safeRows.length}:${safeRows.map((row) => canonical(row)).join('\u0002')}`;
  return fnv1a(canonicalText);
}

export function compareMultiEnvResults(runs: EnvRun[]): MultiEnvCompareResult {
  const safeRuns = Array.isArray(runs) ? runs : [];
  if (safeRuns.length === 0) return { baselineEnvId: null, status: 'in_sync', items: [] };

  const baseline = safeRuns[0];
  const baselineFingerprint = baseline.error
    ? ''
    : fingerprintResultSet(baseline.columns, baseline.rows);
  const baselineColumns = JSON.stringify(baseline.columns ?? []);
  let drifted = false;
  let errored = false;

  const items: EnvCompareItem[] = safeRuns.map((run) => {
    const fingerprint = run.error ? '' : fingerprintResultSet(run.columns, run.rows);
    const rowCount = Array.isArray(run.rows) ? run.rows.length : 0;
    const baselineRowCount = Array.isArray(baseline.rows) ? baseline.rows.length : 0;
    const matchesBaseline =
      !run.error &&
      !baseline.error &&
      rowCount === baselineRowCount &&
      fingerprint === baselineFingerprint &&
      JSON.stringify(run.columns ?? []) === baselineColumns;
    if (run.error || baseline.error) errored = true;
    if (!matchesBaseline && !run.error && !baseline.error) drifted = true;
    return {
      envId: run.envId,
      label: run.label,
      rowCount: Array.isArray(run.rows) ? run.rows.length : 0,
      fingerprint,
      durationMs: run.durationMs,
      matchesBaseline,
      ...(run.error ? { error: run.error } : {}),
    };
  });

  return {
    baselineEnvId: baseline.envId,
    status: errored ? 'error' : drifted ? 'drifted' : 'in_sync',
    items,
  };
}

function withoutComments(sql: string): string {
  return sql
    .replace(/\/\*[\s\S]*?\*\//g, ' ')
    .replace(/--[^\n]*/g, ' ')
    .trim();
}

export function classifySqlStatement(sql: string): SqlCategory {
  const text = withoutComments(typeof sql === 'string' ? sql : '');
  const word = text.match(/^([a-z]+)/i)?.[1].toUpperCase() ?? '';
  const dml = new Set(['INSERT', 'UPDATE', 'DELETE', 'MERGE', 'UPSERT', 'REPLACE']);
  const ddl = new Set(['CREATE', 'ALTER', 'DROP', 'TRUNCATE', 'RENAME', 'COMMENT']);
  const admin = new Set([
    'GRANT',
    'REVOKE',
    'COMMIT',
    'ROLLBACK',
    'BEGIN',
    'SET',
    'USE',
    'VACUUM',
    'ANALYZE',
    'CALL',
    'EXEC',
  ]);
  if (dml.has(word)) return 'DML';
  if (ddl.has(word)) return 'DDL';
  if (admin.has(word)) return 'ADMIN';
  return 'READ';
}

export function redactSqlLiterals(sql: string): string {
  const text = typeof sql === 'string' ? sql : '';
  return text
    .replace(
      /(\b(?:password|secret|token|passwd|api[_-]?(?:key|token))\s*)(=|:)(\s*)(?:'(?:[^']|'')*'|"(?:[^"]|"")*"|[^\s,;)]+)/gi,
      (_match, prefix: string, separator: string, space: string) => `${prefix}${separator}${space}'***'`
    )
    .replace(/'(?:[^']|'')*'/g, "'***'")
    .replace(/(?<![\w'"])\d+(?:\.\d+)?(?![\w'"])/g, '***');
}

export function appendAuditEntry(
  entries: readonly AuditEntry[],
  input: AuditInput,
  limit = 500
): AuditEntry[] {
  const ts = input.ts ?? Date.now();
  const entry: AuditEntry = {
    id: input.id ?? `audit-${ts}-${entries.length}`,
    ts,
    connectionId: input.connectionId,
    sql: redactSqlLiterals(input.sql),
    category: input.category ?? classifySqlStatement(input.sql),
    rowCount: input.rowCount ?? null,
    durationMs: Math.max(0, Math.floor(input.durationMs ?? 0)),
    status: input.status ?? 'ok',
    ...(input.error ? { error: redactSqlLiterals(input.error) } : {}),
  };
  const cap = Math.max(1, Math.floor(limit));
  return [...entries, entry].slice(-cap);
}

function cell(value: string | number | null): string {
  const text = value === null ? '' : String(value);
  return /[",\n]/.test(text) ? `"${text.replace(/"/g, '""')}"` : text;
}

export function exportAuditTrailCsv(entries: readonly AuditEntry[]): string {
  const head = [
    'id',
    'ts',
    'connectionId',
    'sql',
    'category',
    'rowCount',
    'durationMs',
    'status',
    'error',
  ].join(',');
  const body = entries.map((entry) =>
    [
      cell(entry.id),
      cell(entry.ts),
      cell(entry.connectionId),
      cell(entry.sql),
      cell(entry.category),
      cell(entry.rowCount),
      cell(entry.durationMs),
      cell(entry.status),
      cell(entry.error ?? null),
    ].join(',')
  );
  return [head, ...body].join('\n');
}

export function exportAuditTrailJson(entries: readonly AuditEntry[]): string {
  return JSON.stringify(entries, null, 2);
}
