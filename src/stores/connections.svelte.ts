import { store } from '@/lib/store';
import { bridge } from '@/lib/bridge';
import type { ConnectionConfig, Driver } from '@/types';

function withDefaults(config: ConnectionConfig): ConnectionConfig {
  return {
    ...config,
    driver: config.driver ?? 'postgres',
    env: config.env ?? 'local',
  };
}

export const connectionsState = $state<{
  items: ConnectionConfig[];
  activeId: string | null;
  loaded: boolean;
}>({
  items: [],
  activeId: null,
  loaded: false,
});

export async function loadConnections(): Promise<void> {
  const list = await store.getConnections();
  connectionsState.items = (list ?? []).map(withDefaults);
  connectionsState.activeId = null;
  connectionsState.loaded = true;
}

export async function refreshConnections(next: ConnectionConfig[]): Promise<void> {
  const normalized = next.map(withDefaults);
  await store.setConnections(normalized);
  connectionsState.items = normalized;
}

export async function setActiveConnection(id: string | null): Promise<void> {
  await store.setActiveConnectionId(id);
  connectionsState.activeId = id;
}

export function activeConfig(): ConnectionConfig | null {
  const id = connectionsState.activeId;
  if (!id) return null;
  return connectionsState.items.find((item) => item.id === id) ?? null;
}

export function configOf(connectionId: string | null): ConnectionConfig | null {
  if (!connectionId) return null;
  return connectionsState.items.find((item) => item.id === connectionId) ?? null;
}

export function kindOf(connectionId: string | null): Driver {
  if (!connectionId) return 'postgres';
  const config = connectionsState.items.find((item) => item.id === connectionId);
  return config?.driver ?? 'postgres';
}

export function activeKind(): Driver {
  return kindOf(connectionsState.activeId);
}

export async function connectProfile(id: string): Promise<{ ok: boolean; error?: string }> {
  const result = await bridge.connection.connect(id);
  if (result.ok) await setActiveConnection(id);
  return result;
}

export async function disconnectActive(): Promise<void> {
  const id = connectionsState.activeId;
  if (!id) return;
  await bridge.connection.disconnect(id);
  await setActiveConnection(null);
}
