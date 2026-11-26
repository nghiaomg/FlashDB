import { t } from '@/lib/i18n';
import { kindOf } from '@/stores/connections.svelte';
import type { Driver, Tab, TableTabState } from '@/types';

let counter = 0;
let currentConnectionId: string | null = null;

const uid = (prefix: string) =>
  `${prefix}-${Date.now().toString(36)}-${(counter++).toString(36)}`;

export const tabsState = $state<{ items: Tab[]; activeId: string | null }>({
  items: [],
  activeId: null,
});

function starterSql(driver: Driver): string {
  if (driver === 'mongodb') return t('tabs.starterMongo');
  if (driver === 'redis') return t('tabs.starterRedis');
  return t('tabs.starterSql');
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

export function resetTabs(connectionId: string | null): void {
  currentConnectionId = connectionId;
  if (!connectionId) {
    tabsState.items = [];
    tabsState.activeId = null;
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
  if (index === -1) return;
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
