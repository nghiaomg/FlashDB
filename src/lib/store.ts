import { bridge } from '@/lib/bridge';
import type {
  ConnectionConfig,
  DeleteHistoryEntry,
  Language,
  QueryHistoryEntry,
  RenameHistoryEntry,
  Snippet,
} from '@/types';

export const store = {
  getConnections: (): Promise<ConnectionConfig[]> => bridge.store.get('connections'),
  setConnections: (items: ConnectionConfig[]) => bridge.store.set('connections', items),

  getActiveConnectionId: (): Promise<string | null> => bridge.store.get('activeConnectionId'),
  setActiveConnectionId: (id: string | null) => bridge.store.set('activeConnectionId', id),

  getQueryHistory: async (): Promise<QueryHistoryEntry[]> =>
    (await bridge.store.get('preferences.queryHistory')) ?? [],
  pushQueryHistory: async (entry: QueryHistoryEntry) => {
    const history: QueryHistoryEntry[] = (await bridge.store.get('preferences.queryHistory')) ?? [];
    const next = [entry, ...history.filter((h) => h.sql !== entry.sql)].slice(0, 100);
    await bridge.store.set('preferences.queryHistory', next);
  },
  deleteHistoryEntry: async (id: string) => {
    const history: QueryHistoryEntry[] = (await bridge.store.get('preferences.queryHistory')) ?? [];
    await bridge.store.set(
      'preferences.queryHistory',
      history.filter((h) => h.id !== id)
    );
  },

  getSnippets: async (): Promise<Snippet[]> => (await bridge.store.get('snippets')) ?? [],
  setSnippets: (items: Snippet[]) => bridge.store.set('snippets', items),
  upsertSnippet: async (snippet: Snippet): Promise<Snippet[]> => {
    const list: Snippet[] = (await bridge.store.get('snippets')) ?? [];
    const index = list.findIndex((s) => s.id === snippet.id);
    const updated = { ...snippet, updatedAt: Date.now() };
    const next =
      index === -1 ? [updated, ...list] : list.map((s, i) => (i === index ? updated : s));
    await bridge.store.set('snippets', next);
    return next;
  },
  deleteSnippet: async (id: string): Promise<Snippet[]> => {
    const list: Snippet[] = (await bridge.store.get('snippets')) ?? [];
    const next = list.filter((s) => s.id !== id);
    await bridge.store.set('snippets', next);
    return next;
  },

  getTheme: async (): Promise<'light' | 'dark'> =>
    (await bridge.store.get('preferences.theme')) ?? 'light',
  setTheme: (theme: 'light' | 'dark') => bridge.store.set('preferences.theme', theme),
  getLanguage: async (): Promise<Language> =>
    (await bridge.store.get('preferences.language')) ?? 'en',
  setLanguage: (language: Language) => bridge.store.set('preferences.language', language),

  getDeleteHistory: async (): Promise<DeleteHistoryEntry[]> =>
    (await bridge.store.get('preferences.deleteHistory')) ?? [],
  pushDeleteHistory: async (entry: DeleteHistoryEntry) => {
    const history: DeleteHistoryEntry[] =
      (await bridge.store.get('preferences.deleteHistory')) ?? [];
    await bridge.store.set('preferences.deleteHistory', [entry, ...history].slice(0, 100));
  },
  deleteDeleteHistoryEntry: async (id: string) => {
    const history: DeleteHistoryEntry[] =
      (await bridge.store.get('preferences.deleteHistory')) ?? [];
    await bridge.store.set(
      'preferences.deleteHistory',
      history.filter((h) => h.id !== id)
    );
  },

  getRenameHistory: async (): Promise<RenameHistoryEntry[]> =>
    (await bridge.store.get('preferences.renameHistory')) ?? [],
  pushRenameHistory: async (entry: RenameHistoryEntry) => {
    const history: RenameHistoryEntry[] =
      (await bridge.store.get('preferences.renameHistory')) ?? [];
    await bridge.store.set('preferences.renameHistory', [entry, ...history].slice(0, 100));
  },
  deleteRenameHistoryEntry: async (id: string) => {
    const history: RenameHistoryEntry[] =
      (await bridge.store.get('preferences.renameHistory')) ?? [];
    await bridge.store.set(
      'preferences.renameHistory',
      history.filter((h) => h.id !== id)
    );
  },

  getSidebarWidth: async (): Promise<number> =>
    (await bridge.store.get('preferences.sidebarWidth')) ?? 280,
  setSidebarWidth: (width: number) => bridge.store.set('preferences.sidebarWidth', width),

  getSidebarHeight: async (): Promise<number> =>
    (await bridge.store.get('preferences.sidebarHeight')) ?? 220,
  setSidebarHeight: (height: number) => bridge.store.set('preferences.sidebarHeight', height),
};
