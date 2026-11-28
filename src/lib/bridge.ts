import { invoke } from '@tauri-apps/api/core';
import type {
  BatchResult,
  ColumnInfo,
  ConnectionConfig,
  ConnectionTestResult,
  IndexInfo,
  PrimaryKeyInfo,
  QueryResult,
  TableInfo,
} from '@/types';
import { addLog, type LogLevel } from '@/stores/logs.svelte';
import { sanitizeLogText } from '@/lib/logSanitizer';

export const isDesktop =
  typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

export const backendMessages = {
  desktopOnly: 'Database layer is only available in the desktop app.',
  noActiveConnection: 'No active connection. Connect first.',
  profileNotFound: 'Connection profile not found',
} as const;

type Json = Record<string, unknown>;

function call<T>(command: string, args?: Json): Promise<T> {
  if (!isDesktop) {
    return Promise.reject(new Error(backendMessages.desktopOnly));
  }
  return invoke<T>(command, args);
}

interface TelemetryInput {
  level: LogLevel;
  message: string;
  connectionId?: string;
  engine?: string;
  durationMs?: number;
  rowCount?: number;
  detail?: string;
}

interface TrackOptions {
  action: string;
  level: LogLevel;
  startedAt: number;
  connectionId?: string;
  engine?: string;
  detail?: string;
  rowCount?: number;
}

interface TrackedValue {
  ok?: boolean;
  error?: string;
  rowCount?: number;
  affectedCounts?: number[];
  results?: { rowCount?: number }[];
}

function safeLog(input: TelemetryInput): void {
  try {
    addLog(input);
  } catch {
    // telemetry must never alter an IPC result or thrown error
  }
}

function errorText(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === 'string') return error;
  return '';
}

function preview(text: string): string {
  const clean = sanitizeLogText(typeof text === 'string' ? text : '').replace(/\s+/g, ' ').trim();
  return clean.length > 160 ? `${clean.slice(0, 160)}...` : clean;
}

function countRows(value: TrackedValue | null): number | undefined {
  if (!value) return undefined;
  if (typeof value.rowCount === 'number') return value.rowCount;
  if (Array.isArray(value.affectedCounts)) {
    return value.affectedCounts.reduce((total, item) => total + (Number(item) || 0), 0);
  }
  if (Array.isArray(value.results)) {
    return value.results.reduce((total, item) => total + (item.rowCount ?? 0), 0);
  }
  return undefined;
}

function track<T>(promise: Promise<T>, options: TrackOptions): Promise<T> {
  return promise.then(
    (value) => {
      const record = value as unknown as TrackedValue | null;
      const failed = Boolean(record && record.ok === false);
      const detail = failed && typeof record?.error === 'string' ? record.error : options.detail;
      const rowCount = countRows(record) ?? options.rowCount;
      safeLog({
        level: failed ? 'error' : options.level,
        message: `${options.action} ${failed ? 'failed' : 'ok'}`,
        ...(options.connectionId !== undefined ? { connectionId: options.connectionId } : {}),
        ...(options.engine !== undefined ? { engine: options.engine } : {}),
        durationMs: Date.now() - options.startedAt,
        ...(rowCount !== undefined ? { rowCount } : {}),
        ...(detail !== undefined ? { detail } : {}),
      });
      return value;
    },
    (error: unknown) => {
      safeLog({
        level: 'error',
        message: `${options.action} failed`,
        ...(options.connectionId !== undefined ? { connectionId: options.connectionId } : {}),
        ...(options.engine !== undefined ? { engine: options.engine } : {}),
        durationMs: Date.now() - options.startedAt,
        ...(options.detail !== undefined || errorText(error)
          ? { detail: errorText(error) || options.detail || '' }
          : {}),
      });
      throw error;
    }
  );
}

function localKey(key: string): string {
  return `flashdb:${key}`;
}

/** Browser fallback must never keep database credentials in localStorage. */
function sanitizeBrowserValue(key: string, value: unknown): unknown {
  if (key !== 'connections' || !Array.isArray(value)) return value;
  return value.map((item) =>
    item && typeof item === 'object' && !Array.isArray(item) && 'password' in item
      ? { ...item, password: '' }
      : item
  );
}

const browserStore = {
  get(key: string): Promise<unknown> {
    const raw = localStorage.getItem(localKey(key));
    if (raw === null) return Promise.resolve(null);
    try {
      return Promise.resolve(sanitizeBrowserValue(key, JSON.parse(raw)));
    } catch {
      return Promise.resolve(raw);
    }
  },
  set(key: string, value: unknown): Promise<boolean> {
    localStorage.setItem(localKey(key), JSON.stringify(sanitizeBrowserValue(key, value)));
    return Promise.resolve(true);
  },
  delete(key: string): Promise<boolean> {
    localStorage.removeItem(localKey(key));
    return Promise.resolve(true);
  },
};

function downloadInBrowser(fileName: string, content: string, mimeType: string): void {
  const blob = new Blob([content], { type: mimeType });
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
}

export const bridge = {
  store: {
    get: (key: string): Promise<any> =>
      isDesktop ? call('store_get', { key }) : browserStore.get(key),
    set: (key: string, value: unknown): Promise<boolean> =>
      isDesktop ? call('store_set', { key, value }) : browserStore.set(key, value),
    delete: (key: string): Promise<boolean> =>
      isDesktop ? call('store_delete', { key }) : browserStore.delete(key),
  },

  window: {
    minimize: (): Promise<boolean> =>
      isDesktop ? call('window_minimize') : Promise.resolve(false),
    maximize: (): Promise<boolean> =>
      isDesktop ? call('window_maximize') : Promise.resolve(false),
    close: (): Promise<boolean> =>
      isDesktop ? call('window_close') : Promise.resolve(false),
    isMaximized: (): Promise<boolean> =>
      isDesktop ? call('window_is_maximized') : Promise.resolve(false),
    show: (): Promise<boolean> =>
      isDesktop ? call('window_show') : Promise.resolve(true),
    setBackground: (color: string): Promise<boolean> =>
      isDesktop ? call('window_set_background', { color }) : Promise.resolve(true),
    getInitialTheme: (): Promise<'light' | 'dark'> =>
      isDesktop ? call('window_get_initial_theme') : Promise.resolve(initialBrowserTheme()),
  },

  connection: {
    test: (config: ConnectionConfig): Promise<ConnectionTestResult> => {
      const startedAt = Date.now();
      const request = isDesktop
        ? call<ConnectionTestResult>('connection_test', { config })
        : Promise.reject(new Error(backendMessages.desktopOnly));
      return track(request, {
        action: 'test',
        level: 'info',
        startedAt,
        connectionId: config.id,
        engine: config.driver,
        detail: config.host ? `host ${config.host}` : undefined,
      });
    },
    connect: (id: string): Promise<ConnectionTestResult> => {
      const startedAt = Date.now();
      const request = isDesktop
        ? call<ConnectionTestResult>('connection_connect', { id })
        : Promise.reject(new Error(backendMessages.desktopOnly));
      return track(request, { action: 'connect', level: 'info', startedAt, connectionId: id });
    },
    disconnect: (id: string): Promise<boolean> => {
      const startedAt = Date.now();
      const request: Promise<boolean> = isDesktop
        ? call<boolean>('connection_disconnect', { id })
        : Promise.resolve(true);
      return track(request, { action: 'disconnect', level: 'info', startedAt, connectionId: id });
    },
    list: (): Promise<ConnectionConfig[]> =>
      isDesktop ? call('connection_list') : browserStore.get('connections').then((v) => (v as ConnectionConfig[]) ?? []),
    active: (): Promise<string | null> =>
      isDesktop
        ? call('connection_active')
        : browserStore.get('activeConnectionId').then((v) => (v as string | null) ?? null),
  },

  query: {
    run: (connectionId: string, sql: string): Promise<QueryResult> => {
      const startedAt = Date.now();
      const request = isDesktop
        ? call<QueryResult>('query_run', { connectionId, sql })
        : Promise.reject(new Error(backendMessages.desktopOnly));
      return track(request, {
        action: 'query',
        level: 'query',
        startedAt,
        connectionId,
        detail: preview(sql),
      });
    },
    cancel: (connectionId: string): Promise<boolean> => {
      const startedAt = Date.now();
      const request: Promise<boolean> = isDesktop
        ? call<boolean>('query_cancel', { connectionId })
        : Promise.resolve(false);
      return track(request, { action: 'cancel', level: 'query', startedAt, connectionId });
    },
    explain: (connectionId: string, sql: string): Promise<{ ok: boolean; plan?: unknown; error?: string }> =>
      isDesktop ? call('query_explain', { connectionId, sql }) : Promise.reject(new Error(backendMessages.desktopOnly)),
    runBatch: (connectionId: string, statements: string[]): Promise<BatchResult> => {
      const startedAt = Date.now();
      const request = isDesktop
        ? call<BatchResult>('query_run_batch', { connectionId, statements })
        : Promise.reject(new Error(backendMessages.desktopOnly));
      return track(request, {
        action: 'batch',
        level: 'query',
        startedAt,
        connectionId,
        detail: preview(statements.join(' ')),
      });
    },
    transaction: (
      connectionId: string,
      statements: string[]
    ): Promise<{ ok: boolean; affectedCounts?: number[]; error?: string }> => {
      const startedAt = Date.now();
      const request = isDesktop
        ? call<{ ok: boolean; affectedCounts?: number[]; error?: string }>('query_transaction', {
            connectionId,
            statements,
          })
        : Promise.reject(new Error(backendMessages.desktopOnly));
      return track(request, {
        action: 'transaction',
        level: 'query',
        startedAt,
        connectionId,
        detail: preview(statements.join(' ')),
      });
    },
  },

  schema: {
    databases: (connectionId: string): Promise<{ ok: boolean; rows?: string[]; error?: string }> =>
      isDesktop ? call('schema_databases', { connectionId }) : Promise.reject(new Error(backendMessages.desktopOnly)),
    schemas: (connectionId: string): Promise<{ ok: boolean; rows?: string[]; error?: string }> =>
      isDesktop ? call('schema_schemas', { connectionId }) : Promise.reject(new Error(backendMessages.desktopOnly)),
    tables: (
      connectionId: string,
      schema: string
    ): Promise<{ ok: boolean; rows?: TableInfo[]; error?: string }> =>
      isDesktop ? call('schema_tables', { connectionId, schema }) : Promise.reject(new Error(backendMessages.desktopOnly)),
    columns: (
      connectionId: string,
      schema: string,
      table: string
    ): Promise<{ ok: boolean; rows?: ColumnInfo[]; error?: string }> =>
      isDesktop
        ? call('schema_columns', { connectionId, schema, table })
        : Promise.reject(new Error(backendMessages.desktopOnly)),
    indexes: (
      connectionId: string,
      schema: string,
      table: string
    ): Promise<{ ok: boolean; rows?: IndexInfo[]; error?: string }> =>
      isDesktop
        ? call('schema_indexes', { connectionId, schema, table })
        : Promise.reject(new Error(backendMessages.desktopOnly)),
    primaryKeys: (
      connectionId: string,
      schema: string,
      table: string
    ): Promise<{ ok: boolean; rows?: PrimaryKeyInfo[]; error?: string }> =>
      isDesktop
        ? call('schema_primary_keys', { connectionId, schema, table })
        : Promise.reject(new Error(backendMessages.desktopOnly)),
    preview: (
      connectionId: string,
      schema: string,
      table: string,
      limit?: number,
      offset?: number,
      orderBy?: string,
      orderDir?: 'ASC' | 'DESC',
      where?: string,
      selectFields?: string[],
      joinClause?: string
    ): Promise<QueryResult> =>
      isDesktop
        ? call('schema_preview', {
            connectionId,
            schema,
            table,
            limit,
            offset,
            orderBy,
            orderDir,
            whereClause: where,
            selectFields,
            joinClause,
          })
        : Promise.reject(new Error(backendMessages.desktopOnly)),
    count: (
      connectionId: string,
      schema: string,
      table: string,
      where?: string,
      joinClause?: string
    ): Promise<{ ok: boolean; total?: number; error?: string }> =>
      isDesktop
        ? call('schema_count', { connectionId, schema, table, whereClause: where, joinClause })
        : Promise.reject(new Error(backendMessages.desktopOnly)),
  },

  saveTextFile: (
    fileName: string,
    content: string,
    mimeType = 'text/plain;charset=utf-8'
  ): Promise<{ ok: boolean; canceled?: boolean; path?: string; error?: string }> => {
    if (!isDesktop) {
      downloadInBrowser(fileName, content, mimeType);
      return Promise.resolve({ ok: true, path: fileName });
    }
    return call('save_text_file', { fileName, content });
  },
};

function initialBrowserTheme(): 'light' | 'dark' {
  try {
    const raw = localStorage.getItem(localKey('preferences.theme'));
    if (!raw) return 'light';
    const parsed = JSON.parse(raw);
    return parsed === 'dark' ? 'dark' : 'light';
  } catch {
    return 'light';
  }
}
