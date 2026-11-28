import { t } from '@/lib/i18n';
import { kindOf } from '@/stores/connections.svelte';
import type { Driver, Tab, TableTabState } from '@/types';

let counter = 0;
let currentConnectionId: string | null = null;

type ManagedTab = Tab & { pinned?: boolean };

type Workspace = { items: ManagedTab[]; activeId: string | null };
const workspaces = new Map<string, Workspace>();
const closedStacks = $state<Record<string, ManagedTab[]>>({});

const uid = (prefix: string) =>
  `${prefix}-${Date.now().toString(36)}-${(counter++).toString(36)}`;

export const tabsState = $state<Workspace>({
  items: [],
  activeId: null,
});

function snapshot(): Workspace {
  return { items: tabsState.items, activeId: tabsState.activeId };
}

function currentStack(): ManagedTab[] {
  const key = currentConnectionId ?? '';
  if (!closedStacks[key]) closedStacks[key] = [];
  return closedStacks[key];
}

function cloneTab(tab: ManagedTab): ManagedTab {
  if (tab.kind === 'table') {
    const copy = { ...tab };
    if (tab.state) copy.state = { ...tab.state };
    return copy;
  }
  return { ...tab };
}

function ordered(items: ManagedTab[]): ManagedTab[] {
  return [...items.filter((tab) => tab.pinned), ...items.filter((tab) => !tab.pinned)];
}

function rememberClosed(tab: ManagedTab): void {
  const stack = currentStack();
  stack.push(cloneTab(tab));
  if (stack.length > 20) stack.shift();
}

function starterSql(driver: Driver): string {
  if (driver === 'mongodb') return t('tabs.starterMongo');
  if (driver === 'redis') return t('tabs.starterRedis');
  return `${t('tabs.starterSql').replace(/\s+$/, '')}\n\n`;
}

function starterQuery(): Tab {
  return {
    id: uid('q'),
    kind: 'query',
    title: t('tabs.queryTitle', { n: 1 }),
    sql: starterSql(kindOf(currentConnectionId)),
  };
}

export function activeTab(): Tab | null {
  return tabsState.items.find((tab) => tab.id === tabsState.activeId) ?? null;
}

/** Switch the visible workspace, preserving each connection's tabs and active tab. */
export function resetTabs(connectionId: string | null): void {
  if (currentConnectionId) workspaces.set(currentConnectionId, snapshot());
  currentConnectionId = connectionId;
  if (!connectionId) {
    tabsState.items = [];
    tabsState.activeId = null;
    return;
  }
  const saved = workspaces.get(connectionId);
  if (saved && saved.items.length > 0) {
    tabsState.items = saved.items;
    tabsState.activeId =
      saved.activeId && saved.items.some((tab) => tab.id === saved.activeId)
        ? saved.activeId
        : saved.items[0].id;
    return;
  }
  const tab = starterQuery();
  tabsState.items = [tab];
  tabsState.activeId = tab.id;
}

export function setActiveTab(id: string): void {
  tabsState.activeId = id;
}

export function closeTab(id: string): void {
  const index = tabsState.items.findIndex((tab) => tab.id === id);
  if (index === -1 || tabsState.items[index].pinned) return;
  rememberClosed(tabsState.items[index]);
  const next = tabsState.items.filter((tab) => tab.id !== id);
  if (id === tabsState.activeId) {
    tabsState.activeId = next[Math.max(0, index - 1)]?.id ?? next[0]?.id ?? null;
  }
  if (next.length === 0) {
    const tab = starterQuery();
    tabsState.items = [tab];
    tabsState.activeId = tab.id;
    return;
  }
  tabsState.items = next;
}

function nextQueryNumber(): number {
  return tabsState.items.filter((tab) => tab.kind === 'query').length + 1;
}

export function addQueryTab(): void {
  const id = uid('q');
  tabsState.items = [
    ...tabsState.items,
    { id, kind: 'query', title: t('tabs.queryTitle', { n: nextQueryNumber() }), sql: '' },
  ];
  tabsState.activeId = id;
}

export function openQueryTabWithSql(sql: string, title?: string): void {
  const id = uid('q');
  tabsState.items = [
    ...tabsState.items,
    {
      id,
      kind: 'query',
      title: title || t('tabs.queryTitle', { n: nextQueryNumber() }),
      sql,
    },
  ];
  tabsState.activeId = id;
}

export function openTable(schema: string, table: string): void {
  const existing = tabsState.items.find(
    (tab) => tab.kind === 'table' && tab.schema === schema && tab.table === table
  );
  if (existing) {
    tabsState.activeId = existing.id;
    return;
  }
  const id = uid('t');
  tabsState.items = [
    ...tabsState.items,
    { id, kind: 'table', title: `${schema}.${table}`, schema, table },
  ];
  tabsState.activeId = id;
}

export function openDiagnosticsTab(): void {
  const existing = tabsState.items.find((tab) => tab.kind === 'diagnostics');
  if (existing) {
    tabsState.activeId = existing.id;
    return;
  }
  const id = uid('d');
  tabsState.items = [
    ...tabsState.items,
    { id, kind: 'diagnostics', title: t('tabs.diagnosticsTitle') },
  ];
  tabsState.activeId = id;
}

export function updateQuerySql(id: string, sql: string): void {
  tabsState.items = tabsState.items.map((tab) =>
    tab.id === id && tab.kind === 'query' ? { ...tab, sql } : tab
  );
}

export function renameTab(id: string, title: string): void {
  tabsState.items = tabsState.items.map((tab) =>
    tab.id === id ? { ...tab, title } : tab
  );
}

export function updateTabState(id: string, updates: Partial<TableTabState>): void {
  tabsState.items = tabsState.items.map((tab) =>
    tab.id === id && tab.kind === 'table'
      ? { ...tab, state: { ...tab.state, ...updates } }
      : tab
  );
}

export function isPinned(id: string): boolean {
  return !!tabsState.items.find((tab) => tab.id === id)?.pinned;
}

/** Read-only view of the current connection's recently closed tabs. */
export function closedTabs(connectionId?: string | null): readonly Tab[] {
  const key =
    connectionId === undefined || connectionId === null
      ? currentConnectionId ?? ''
      : connectionId;
  return closedStacks[key] ?? [];
}

/** Restore the most recently closed tab that is not already open. */
export function reopenLastClosedTab(): Tab | null {
  const stack = currentStack();
  while (stack.length > 0) {
    const candidate = stack.pop();
    if (!candidate) break;
    if (tabsState.items.some((tab) => tab.id === candidate.id)) continue;
    const tab = cloneTab(candidate);
    const items = [...tabsState.items];
    const index = tab.pinned ? items.filter((item) => item.pinned).length : items.length;
    items.splice(index, 0, tab);
    tabsState.items = ordered(items);
    tabsState.activeId = tab.id;
    return tab;
  }
  return null;
}

export function togglePinTab(id: string): void {
  let changed = false;
  const items = tabsState.items.map((tab) => {
    if (tab.id !== id) return tab;
    changed = true;
    return { ...tab, pinned: !tab.pinned } as ManagedTab;
  });
  if (!changed) return;
  tabsState.items = ordered(items);
}

/** Reorder within one pin group; pinned tabs therefore always stay on the left. */
export function reorderTabs(fromId: string, toId: string): void {
  if (!fromId || !toId || fromId === toId) return;
  const items = [...tabsState.items];
  const from = items.findIndex((tab) => tab.id === fromId);
  const to = items.findIndex((tab) => tab.id === toId);
  if (from < 0 || to < 0 || items[from].pinned !== items[to].pinned) return;
  const toRight = from < to;
  const moved = items.splice(from, 1)[0];
  if (!moved) return;
  const target = items.findIndex((tab) => tab.id === toId);
  items.splice(target + (toRight ? 1 : 0), 0, moved);
  tabsState.items = ordered(items);
}

export function duplicateTab(id: string): Tab | null {
  const index = tabsState.items.findIndex((tab) => tab.id === id);
  if (index === -1) return null;
  const source = tabsState.items[index];
  const copy = cloneTab(source);
  copy.id = uid(source.kind === 'query' ? 'q' : source.kind === 'table' ? 't' : 'd');
  copy.pinned = false;
  if (copy.kind === 'query') copy.title = t('tabs.queryTitle', { n: nextQueryNumber() });
  const items = [...tabsState.items];
  items.splice(index + 1, 0, copy);
  tabsState.items = ordered(items);
  tabsState.activeId = copy.id;
  return copy;
}

export function closeOtherTabs(id: string): void {
  if (!tabsState.items.some((tab) => tab.id === id)) return;
  for (const target of tabsState.items.filter((tab) => tab.id !== id && !tab.pinned)) {
    closeTab(target.id);
  }
  tabsState.activeId = id;
}

export function closeTabsToRight(id: string): void {
  const index = tabsState.items.findIndex((tab) => tab.id === id);
  if (index === -1) return;
  for (const target of tabsState.items.slice(index + 1).filter((tab) => !tab.pinned)) {
    closeTab(target.id);
  }
  tabsState.activeId = id;
}
