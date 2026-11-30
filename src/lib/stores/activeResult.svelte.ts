export interface ActiveResultPayload {
  columns: string[];
  rows: Record<string, unknown>[];
  connectionId?: string;
  sql?: string;
  executedAt?: number;
  sourceLabel?: string;
}

export const activeResultState = $state<{
  columns: string[];
  rows: Record<string, unknown>[];
  sourceLabel: string;
  connectionId: string;
  sql: string;
  executedAt: number;
}>({
  columns: [],
  rows: [],
  sourceLabel: '',
  connectionId: '',
  sql: '',
  executedAt: 0,
});

export function setActiveResult(payload: ActiveResultPayload): void {
  activeResultState.columns = Array.isArray(payload.columns) ? [...payload.columns] : [];
  activeResultState.rows = Array.isArray(payload.rows) ? [...payload.rows] : [];
  activeResultState.connectionId = payload.connectionId ?? '';
  activeResultState.sql = payload.sql ?? '';
  activeResultState.executedAt = payload.executedAt ?? Date.now();
  activeResultState.sourceLabel =
    payload.sourceLabel ?? (payload.sql ? 'SQL' : payload.connectionId || '');
}

export function clearActiveResult(): void {
  activeResultState.columns = [];
  activeResultState.rows = [];
  activeResultState.sourceLabel = '';
  activeResultState.connectionId = '';
  activeResultState.sql = '';
  activeResultState.executedAt = 0;
}

export const activeColumns = () => activeResultState.columns;
export const activeRows = () => activeResultState.rows;
