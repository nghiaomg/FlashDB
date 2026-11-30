/** Pure fuzzy palette search and workspace session persistence core. */

export type PaletteKind = 'command' | 'query' | 'connection' | 'table' | 'tool';

export interface PaletteAction {
  id: string;
  label: string;
  kind: PaletteKind;
  shortcut?: string;
  description?: string;
  keywords?: string[];
}

export interface WorkspaceTabSnapshot {
  id: string;
  kind: 'query' | 'table' | 'diagnostics' | 'tool';
  title: string;
  connectionId?: string;
  schema?: string;
  table?: string;
  sql?: string;
  draft?: string;
  dirty?: boolean;
}

export interface WorkspaceSession {
  version: 1;
  activeConnectionId: string | null;
  activeTabId: string | null;
  tabs: WorkspaceTabSnapshot[];
  split: {
    enabled: boolean;
    orientation: 'horizontal' | 'vertical';
    ratio: number;
  };
  savedAt?: string;
}

const EQ = String.fromCharCode(61);

function normalize(value: string): string {
  return String(value ?? '')
    .trim()
    .toLowerCase();
}

function scoreOne(action: PaletteAction, query: string): number {
  const label = normalize(action.label);
  const needle = normalize(query);
  if (!needle) return 1;
  if (label === needle) return 1000;
  if (label.indexOf(needle) === 0) return 800 - label.length;
  const acronym = label
    .split(/[\s_\-/]+/)
    .map((word) => word.charAt(0))
    .join('');
  if (acronym.indexOf(needle) === 0) return 600 - needle.length;
  const at = label.indexOf(needle);
  if (at >= 0) return 400 - at;
  for (const keyword of action.keywords ?? []) {
    const value = normalize(keyword);
    if (value === needle) return 300;
    if (value.indexOf(needle) === 0) return 250;
    if (value.indexOf(needle) >= 0) return 150;
  }
  if (normalize(action.description ?? '').indexOf(needle) >= 0) return 50;
  return -1;
}

/** Rank palette actions by prefix, acronym, substring and keyword matches. */
export function searchPaletteItems(
  query: string,
  items: PaletteAction[],
  limit = 20
): PaletteAction[] {
  const source = Array.isArray(items) ? items : [];
  const needle = normalize(query);
  const scored: { action: PaletteAction; score: number; index: number }[] = [];
  for (let index = 0; index < source.length; index++) {
    const action = source[index];
    const score = scoreOne(action, needle);
    if (score >= 0) scored.push({ action, score, index });
  }
  scored.sort((a, b) => b.score - a.score || a.index - b.index);
  const count = Math.max(0, Math.min(source.length, Math.floor(limit)));
  return scored.slice(0, count).map((entry) => entry.action);
}

export function emptyWorkspaceSession(): WorkspaceSession {
  return {
    version: 1,
    activeConnectionId: null,
    activeTabId: null,
    tabs: [],
    split: { enabled: false, orientation: 'vertical', ratio: 0.5 },
  };
}

function validKind(value: unknown): value is WorkspaceTabSnapshot['kind'] {
  return value === 'query' || value === 'table' || value === 'diagnostics' || value === 'tool';
}

function validTab(value: unknown): WorkspaceTabSnapshot | null {
  if (!value || typeof value !== 'object') return null;
  const record = value as Record<string, unknown>;
  if (typeof record.id !== 'string' || !record.id.trim() || !validKind(record.kind)) return null;
  const tab: WorkspaceTabSnapshot = {
    id: record.id,
    kind: record.kind,
    title: typeof record.title === 'string' ? record.title : record.id,
  };
  if (typeof record.connectionId === 'string') tab.connectionId = record.connectionId;
  if (typeof record.schema === 'string') tab.schema = record.schema;
  if (typeof record.table === 'string') tab.table = record.table;
  if (typeof record.sql === 'string') tab.sql = record.sql;
  if (typeof record.draft === 'string') tab.draft = record.draft;
  if (typeof record.dirty === 'boolean') tab.dirty = record.dirty;
  return tab;
}

/** Serialize a session with normalized split ratio and tab deduplication. */
export function serializeWorkspaceSession(session: WorkspaceSession): string {
  const source = session && typeof session === 'object' ? session : emptyWorkspaceSession();
  const seen: string[] = [];
  const tabs: WorkspaceTabSnapshot[] = [];
  for (const raw of Array.isArray(source.tabs) ? source.tabs : []) {
    const tab = validTab(raw);
    if (!tab || seen.indexOf(tab.id) >= 0) continue;
    seen.push(tab.id);
    tabs.push(tab);
  }
  const ratio = Math.max(0.1, Math.min(0.9, Number(source.split?.ratio) || 0.5));
  const orientation = source.split?.orientation === 'horizontal' ? 'horizontal' : 'vertical';
  const activeTabId = tabs.some((tab) => tab.id === source.activeTabId) ? source.activeTabId ?? null : tabs[0]?.id ?? null;
  const output: WorkspaceSession = {
    version: 1,
    activeConnectionId: typeof source.activeConnectionId === 'string' ? source.activeConnectionId : null,
    activeTabId,
    tabs,
    split: { enabled: Boolean(source.split?.enabled), orientation, ratio },
    savedAt: typeof source.savedAt === 'string' ? source.savedAt : new Date().toISOString(),
  };
  return JSON.stringify(output);
}

/** Restore a session, migrating old versions and falling back on corrupt JSON. */
export function restoreWorkspaceSession(raw: string): WorkspaceSession {
  const fallback = emptyWorkspaceSession();
  if (typeof raw !== 'string' || !raw.trim()) return fallback;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return fallback;
  }
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return fallback;
  const record = parsed as Record<string, unknown>;
  const legacyTabs = Array.isArray(record.tabs) ? record.tabs : [];
  const tabs: WorkspaceTabSnapshot[] = [];
  const seen: string[] = [];
  for (const rawTab of legacyTabs) {
    const tab = validTab(rawTab);
    if (!tab || seen.indexOf(tab.id) >= 0) continue;
    seen.push(tab.id);
    if (record.version !== 1 && tab.kind === 'tool') continue;
    tabs.push(tab);
  }
  const split = record.split && typeof record.split === 'object' ? (record.split as Record<string, unknown>) : {};
  const ratio = Math.max(0.1, Math.min(0.9, Number(split.ratio) || 0.5));
  return {
    version: 1,
    activeConnectionId: typeof record.activeConnectionId === 'string' ? record.activeConnectionId : null,
    activeTabId: tabs.some((tab) => tab.id === record.activeTabId) ? String(record.activeTabId) : tabs[0]?.id ?? null,
    tabs,
    split: {
      enabled: Boolean(split.enabled),
      orientation: split.orientation === 'horizontal' ? 'horizontal' : 'vertical',
      ratio,
    },
    savedAt: typeof record.savedAt === 'string' ? record.savedAt : undefined,
  };
}

/** Toggle split-pane state without mutating the input session. */
export function toggleSplitLayout(session: WorkspaceSession): WorkspaceSession {
  const current = session && typeof session === 'object' ? session : emptyWorkspaceSession();
  return {
    ...current,
    tabs: current.tabs.map((tab) => ({ ...tab })),
    split: {
      enabled: !current.split.enabled,
      orientation: current.split.orientation,
      ratio: current.split.ratio,
    },
  };
}

export const WORKSPACE_FORMAT = 'flashdb' + EQ + 'workspace';
