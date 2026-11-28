import { sanitizeLogText } from '@/lib/logSanitizer';

export type LogLevel = 'info' | 'warn' | 'error' | 'query';

export interface LogEntry {
  id: string;
  timestamp: number;
  level: LogLevel;
  connectionId?: string;
  engine?: string;
  durationMs?: number;
  rowCount?: number;
  message: string;
  detail?: string;
}

export interface LogFilter {
  level?: LogLevel;
  connectionId?: string;
  query?: string;
}

export type LogInput = Omit<LogEntry, 'id' | 'timestamp'> &
  Partial<Pick<LogEntry, 'id' | 'timestamp'>>;

const DEFAULT_MAX_ENTRIES = 500;

let sequence = 0;
let capacity = DEFAULT_MAX_ENTRIES;

export const logsState = $state<{ items: LogEntry[] }>({ items: [] });

export function setLogCapacity(max: number): void {
  if (!Number.isFinite(max) || max < 1) throw new Error('invalid log capacity: ' + String(max));
  capacity = Math.floor(max);
  if (logsState.items.length > capacity) {
    logsState.items = logsState.items.slice(logsState.items.length - capacity);
  }
}

export function addLog(input: LogInput): LogEntry {
  if (!input || typeof input.message !== 'string') throw new Error('invalid log entry');
  const entry: LogEntry = {
    id: input.id ?? `log-${Date.now().toString(36)}-${sequence++}`,
    timestamp: input.timestamp ?? Date.now(),
    level: input.level,
    ...(input.connectionId !== undefined ? { connectionId: input.connectionId } : {}),
    ...(input.engine !== undefined ? { engine: input.engine } : {}),
    ...(input.durationMs !== undefined ? { durationMs: input.durationMs } : {}),
    ...(input.rowCount !== undefined ? { rowCount: input.rowCount } : {}),
    message: sanitizeLogText(input.message),
    ...(input.detail !== undefined ? { detail: sanitizeLogText(input.detail) } : {}),
  };
  logsState.items = [...logsState.items, entry];
  if (logsState.items.length > capacity) {
    logsState.items = logsState.items.slice(logsState.items.length - capacity);
  }
  return entry;
}

export function clearLogs(connectionId?: string): void {
  if (connectionId === undefined) {
    logsState.items = [];
    return;
  }
  logsState.items = logsState.items.filter((entry) => entry.connectionId !== connectionId);
}

export function filterLogs(filter: LogFilter = {}): LogEntry[] {
  const needle = filter.query?.trim().toLowerCase() ?? '';
  return logsState.items.filter((entry) => {
    if (filter.level && entry.level !== filter.level) return false;
    if (filter.connectionId && entry.connectionId !== filter.connectionId) return false;
    if (needle) {
      const haystack = `${entry.message} ${entry.detail ?? ''}`.toLowerCase();
      if (!haystack.includes(needle)) return false;
    }
    return true;
  });
}

export function formatLogsForExport(entries: LogEntry[], format: 'text' | 'json'): string {
  if (format === 'json') return JSON.stringify(entries, null, 2);
  return entries
    .map((entry) => {
      const head = `[${entry.level.toUpperCase()}] ${new Date(entry.timestamp).toISOString()}`;
      const where = entry.connectionId ? ` ${entry.connectionId}` : '';
      const detail = entry.detail ? ` ${entry.detail}` : '';
      return `${head}${where} ${entry.message}${detail}`;
    })
    .join('\n');
}
