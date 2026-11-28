/**
 * Rich query history core store. Pure helpers are exportable and testable in
 * isolation; `createHistoryState()` adds Svelte 5 runes for UI consumers.
 * Persistence stays on the existing `preferences.queryHistory` key so legacy
 * data keeps working.
 */
export type HistoryStatus = 'ok' | 'error';

export interface HistoryEntry {
  id: string;
  sql: string;
  connectionId?: string;
  engine?: string;
  executedAt: number;
  durationMs?: number;
  rowCount?: number;
  status: HistoryStatus;
  error?: string;
  pinned: boolean;
}

export type HistoryEntryInput = Partial<Omit<HistoryEntry, 'sql'>> & { sql: string };

export interface HistoryFilter {
  query?: string;
  connectionId?: string;
  status?: HistoryStatus;
  pinnedOnly?: boolean;
}

export const HISTORY_LIMIT = 200;

const REDACTED = '[redacted]';

function asRecord(value: unknown): Record<string, unknown> | null {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return null;
  return value as Record<string, unknown>;
}

function asString(value: unknown): string | undefined {
  return typeof value === 'string' && value.length > 0 ? value : undefined;
}

function asFiniteNumber(value: unknown): number | undefined {
  return typeof value === 'number' && Number.isFinite(value) ? value : undefined;
}

function generateId(): string {
  const cryptoRef: Crypto | undefined =
    typeof globalThis === 'undefined' ? undefined : globalThis.crypto;
  if (cryptoRef && typeof cryptoRef.randomUUID === 'function') return cryptoRef.randomUUID();
  return `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

/** Remove inline credentials before any history text is persisted. */
function withRedacted(prefix: string, secret: string): string {
  const quote = secret.startsWith("'") ? "'" : secret.startsWith('"') ? '"' : '';
  return `${prefix}${quote}${REDACTED}${quote}`;
}

export function redactSqlSecrets(sql: string): string {
  return sql
    .replace(/([a-z][a-z0-9+.-]*:\/\/)([^/@\s]+)@/gi, `$1${REDACTED}@`)
    .replace(
      /(password\b\s*(?:[:=]\s*)?)('[^']*'|"[^"]*"|[^\s;,)=&]+)/gi,
      (_match: string, prefix: string, secret: string) => withRedacted(prefix, secret)
    )
    .replace(
      /(identified\s+by\s+)('[^']*'|"[^"]*"|[^\s;,)=&]+)/gi,
      (_match: string, prefix: string, secret: string) => withRedacted(prefix, secret)
    )
    .replace(/\b(auth\s+)([^\s;,)=&]+)/gi, `$1${REDACTED}`);
}

function makeEntry(input: HistoryEntryInput): HistoryEntry {
  const sql = asString(input.sql) ?? '';
  const error = asString(input.error);
  return {
    id: asString(input.id) ?? generateId(),
    sql: redactSqlSecrets(sql),
    connectionId: asString(input.connectionId),
    engine: asString(input.engine),
    executedAt: asFiniteNumber(input.executedAt) ?? Date.now(),
    durationMs: asFiniteNumber(input.durationMs),
    rowCount: asFiniteNumber(input.rowCount),
    status: input.status === 'error' ? 'error' : 'ok',
    error: error ? redactSqlSecrets(error) : undefined,
    pinned: input.pinned === true,
  };
}

/** Convert legacy `string[]` or partial records without throwing. */
export function normalizeLegacyHistory(raw: unknown): HistoryEntry[] {
  if (!Array.isArray(raw)) return [];
  const entries: HistoryEntry[] = [];
  for (const item of raw) {
    if (typeof item === 'string') {
      entries.push(makeEntry({ sql: item }));
      continue;
    }
    const record = asRecord(item);
    if (!record) continue;
    const sql = asString(record.sql) ?? asString(record.query) ?? asString(record.text);
    if (!sql || !sql.trim()) continue;
    const error = asString(record.error);
    entries.push({
      id: asString(record.id) ?? generateId(),
      sql: redactSqlSecrets(sql),
      connectionId: asString(record.connectionId),
      engine: asString(record.engine),
      executedAt:
        asFiniteNumber(record.executedAt) ?? asFiniteNumber(record.ts) ?? Date.now(),
      durationMs: asFiniteNumber(record.durationMs),
      rowCount: asFiniteNumber(record.rowCount),
      status: record.status === 'error' ? 'error' : 'ok',
      error: error ? redactSqlSecrets(error) : undefined,
      pinned: record.pinned === true,
    });
  }
  return entries;
}

function capUnpinned(entries: HistoryEntry[], limit: number): HistoryEntry[] {
  const safeLimit = Math.max(0, Math.floor(limit));
  const unpinned = entries.reduce((count, entry) => count + (entry.pinned ? 0 : 1), 0);
  if (unpinned <= safeLimit) return entries;
  let drop = unpinned - safeLimit;
  const kept = entries.slice();
  for (let index = kept.length - 1; index >= 0 && drop > 0; index -= 1) {
    if (!kept[index].pinned) {
      kept.splice(index, 1);
      drop -= 1;
    }
  }
  return kept;
}

/** Add an entry, redact it, dedupe a consecutive repeat, and cap unpinned rows. */
export function recordQueryHistory(
  entries: readonly HistoryEntry[],
  input: HistoryEntryInput,
  limit: number = HISTORY_LIMIT
): HistoryEntry[] {
  const next = makeEntry(input);
  const current = entries.slice();
  const head = current[0];
  const sameConnection = (head?.connectionId ?? '') === (next.connectionId ?? '');
  if (head && !head.pinned && head.sql === next.sql && sameConnection) current.shift();
  return capUnpinned([next, ...current], limit);
}

export function togglePinHistory(
  entries: readonly HistoryEntry[],
  id: string
): HistoryEntry[] {
  return entries.map((entry) =>
    entry.id === id ? { ...entry, pinned: !entry.pinned } : entry
  );
}

export function deleteHistoryEntry(
  entries: readonly HistoryEntry[],
  id: string
): HistoryEntry[] {
  return entries.filter((entry) => entry.id !== id);
}

export function clearUnpinnedHistory(
  entries: readonly HistoryEntry[],
  connectionId?: string
): HistoryEntry[] {
  return entries.filter(
    (entry) =>
      entry.pinned || (connectionId !== undefined && entry.connectionId !== connectionId)
  );
}

export function searchHistory(
  entries: readonly HistoryEntry[],
  filter: HistoryFilter = {}
): HistoryEntry[] {
  const needle = filter.query?.trim().toLowerCase() ?? '';
  return entries.filter((entry) => {
    if (filter.connectionId !== undefined && entry.connectionId !== filter.connectionId) {
      return false;
    }
    if (filter.status !== undefined && entry.status !== filter.status) return false;
    if (filter.pinnedOnly === true && !entry.pinned) return false;
    if (!needle) return true;
    return (
      entry.sql.toLowerCase().includes(needle) ||
      (entry.error ?? '').toLowerCase().includes(needle)
    );
  });
}

export async function loadHistory(): Promise<HistoryEntry[]> {
  const { store } = await import('@/lib/store');
  const raw: unknown = await store.getQueryHistory();
  return normalizeLegacyHistory(raw);
}

export async function persistHistory(entries: readonly HistoryEntry[]): Promise<void> {
  const { bridge } = await import('@/lib/bridge');
  await bridge.store.set('preferences.queryHistory', entries);
}

/** Rune-backed state factory for Svelte 5 consumers. */
export function createHistoryState() {
  const entries = $state<HistoryEntry[]>([]);
  let loading = $state(false);

  function replace(next: HistoryEntry[]): void {
    entries.splice(0, entries.length, ...next);
  }

  async function load(): Promise<void> {
    loading = true;
    try {
      replace(await loadHistory());
    } finally {
      loading = false;
    }
  }

  async function record(input: HistoryEntryInput): Promise<HistoryEntry[]> {
    const next = recordQueryHistory(entries, input);
    replace(next);
    await persistHistory(next);
    return next;
  }

  async function togglePin(id: string): Promise<void> {
    const next = togglePinHistory(entries, id);
    replace(next);
    await persistHistory(next);
  }

  async function remove(id: string): Promise<void> {
    const next = deleteHistoryEntry(entries, id);
    replace(next);
    await persistHistory(next);
  }

  async function clearUnpinnedFor(connectionId?: string): Promise<void> {
    const next = clearUnpinnedHistory(entries, connectionId);
    replace(next);
    await persistHistory(next);
  }

  function search(filter: HistoryFilter = {}): HistoryEntry[] {
    return searchHistory(entries, filter);
  }

  return {
    entries,
    loading,
    load,
    record,
    togglePin,
    remove,
    clearUnpinnedFor,
    search,
  };
}
