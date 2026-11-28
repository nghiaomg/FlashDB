/** Pure, dependency-free server activity query and session-kill builders. */

export type MonitorEngine = 'postgres' | 'mysql' | 'duckdb' | 'mongodb' | 'redis';
export type KillMode = 'cancel' | 'terminate';

export interface ServerSession {
  id: string;
  user: string | null;
  database: string | null;
  state: string | null;
  command: string | null;
  durationSec: number | null;
  blockedBy: string[];
  raw: Record<string, unknown>;
}

export interface MonitorSnapshot {
  sessions: ServerSession[];
  blockedChains: string[][];
  blockedCount: number;
}

export type ActivityColumn = string | { name: string };

const kw = (word: string): string => word.toUpperCase();
const VALID_ID = /^[1-9]\d*$/;

function engineId(engine: string | null | undefined): string {
  return typeof engine === 'string' ? engine.trim().toLowerCase() : '';
}

/** Return the dialect-specific activity query, or null for unsupported engines. */
export function buildActivityQuery(engine: string | null | undefined): string | null {
  const id = engineId(engine);
  if (id === 'postgres') {
    return (
      `${kw('select')} pid::text ${kw('as')} id, usename ${kw('as')} ${kw('user')}, ` +
      `datname ${kw('as')} database, state, left(query, 500) ${kw('as')} command, ` +
      `extract(epoch from (now() - query_start))::bigint ${kw('as')} duration_sec, ` +
      `pg_blocking_pids(pid)::text ${kw('as')} blocked_by ` +
      `${kw('from')} pg_stat_activity ${kw('where')} backend_type = 'client backend' ` +
      `${kw('and')} pid <> pg_backend_pid() ${kw('order')} ${kw('by')} duration_sec ${kw('desc')} ` +
      `${kw('limit')} 500;`
    );
  }
  if (id === 'mysql') {
    return (
      `${kw('select')} id ${kw('as')} id, user ${kw('as')} ${kw('user')}, db ${kw('as')} database, ` +
      `state ${kw('as')} state, left(info, 500) ${kw('as')} command, time ${kw('as')} duration_sec ` +
      `${kw('from')} information_schema.processlist ${kw('order')} ${kw('by')} time ${kw('desc')} ${kw('limit')} 500;`
    );
  }
  if (id === 'redis') return `${kw('client')} ${kw('list')}`;
  return null;
}

function cellText(value: unknown): string | null {
  if (value === null || value === undefined) return null;
  if (typeof value === 'string') return value;
  if (typeof value === 'number' || typeof value === 'boolean') return String(value);
  return JSON.stringify(value);
}

function numeric(value: unknown): number | null {
  const text = cellText(value);
  if (text === null || !text.trim()) return null;
  const parsed = Number(text);
  return Number.isFinite(parsed) ? parsed : null;
}

function parseBlockedBy(value: unknown): string[] {
  if (Array.isArray(value)) {
    return value.map((item) => cellText(item)).filter((item): item is string => item !== null && VALID_ID.test(item));
  }
  const text = cellText(value);
  if (!text) return [];
  const trimmed = text.trim();
  if (trimmed === '{' || trimmed === '{}' || trimmed === 'null') return [];
  if (trimmed.startsWith('{') && trimmed.endsWith('}')) {
    return trimmed
      .slice(1, -1)
      .split(',')
      .map((item) => item.trim().replace(/^"|"$/g, ''))
      .filter((item) => VALID_ID.test(item));
  }
  if (trimmed.startsWith('[')) {
    try {
      const parsed: unknown = JSON.parse(trimmed);
      if (Array.isArray(parsed)) return parseBlockedBy(parsed);
    } catch {
      return [];
    }
  }
  return VALID_ID.test(trimmed) ? [trimmed] : [];
}

function columnName(column: ActivityColumn): string {
  return typeof column === 'string' ? column : column.name;
}

function valueFor(row: Record<string, unknown>, columns: string[], index: number, name: string): unknown {
  if (columns[index]) return row[columns[index]];
  return row[name];
}

function detectChains(sessions: ServerSession[]): string[][] {
  const byId = new Map(sessions.map((session) => [session.id, session]));
  const chains: string[][] = [];
  for (const session of sessions) {
    if (session.blockedBy.length === 0) continue;
    const chain: string[] = [session.id];
    const seen = new Set<string>([session.id]);
    let current = session;
    while (current.blockedBy.length > 0) {
      const nextId = current.blockedBy.find((id) => !seen.has(id));
      if (!nextId) break;
      chain.push(nextId);
      seen.add(nextId);
      const next = byId.get(nextId);
      if (!next) break;
      current = next;
    }
    if (chain.length > 1) chains.push(chain);
  }
  const uniqueKeys: string[] = [];
  const uniqueChains: string[][] = [];
  for (const chain of chains) {
    const key = chain.join('>');
    if (uniqueKeys.includes(key)) continue;
    uniqueKeys.push(key);
    uniqueChains.push(chain);
  }
  return uniqueChains.sort((a, b) => a.join('>').localeCompare(b.join('>')));
}

function parseRedis(rows: Record<string, unknown>[]): MonitorSnapshot {
  const sessions: ServerSession[] = [];
  for (const row of rows) {
    const first = Object.values(row)[0];
    const text = cellText(first);
    if (!text) continue;
    for (const line of text.split(/\r?\n/)) {
      if (!line.trim()) continue;
      const raw: Record<string, unknown> = {};
      for (const token of line.trim().split(/\s+/)) {
        const at = token.indexOf('=');
        if (at > 0) raw[token.slice(0, at)] = token.slice(at + 1);
      }
      const id = cellText(raw.id) ?? '';
      if (!VALID_ID.test(id)) continue;
      sessions.push({
        id,
        user: cellText(raw.name),
        database: cellText(raw.db),
        state: cellText(raw.flags),
        command: cellText(raw.cmd),
        durationSec: numeric(raw.idle),
        blockedBy: [],
        raw,
      });
    }
  }
  return { sessions, blockedChains: [], blockedCount: 0 };
}

/** Normalize raw dialect result rows into server sessions with blocking chains. */
export function parseActivityRows(
  engine: string | null | undefined,
  columns: ActivityColumn[],
  rows: Record<string, unknown>[]
): MonitorSnapshot {
  const id = engineId(engine);
  const safeRows = Array.isArray(rows) ? rows : [];
  if (id === 'redis') return parseRedis(safeRows);
  if (id !== 'postgres' && id !== 'mysql') {
    return { sessions: [], blockedChains: [], blockedCount: 0 };
  }
  const names = (Array.isArray(columns) ? columns : []).map(columnName);
  const sessions: ServerSession[] = [];
  for (let index = 0; index < safeRows.length; index++) {
    const row = safeRows[index];
    const idValue = valueFor(row, names, 0, 'id');
    const idText = cellText(idValue)?.trim() ?? '';
    if (!idText) continue;
    sessions.push({
      id: idText,
      user: cellText(valueFor(row, names, 1, 'user')),
      database: cellText(valueFor(row, names, 2, 'database')),
      state: cellText(valueFor(row, names, 3, 'state')),
      command: cellText(valueFor(row, names, 4, 'command')),
      durationSec: numeric(valueFor(row, names, 5, 'duration_sec')),
      blockedBy: parseBlockedBy(valueFor(row, names, 6, 'blocked_by')),
      raw: { ...row, __rowIndex: index },
    });
  }
  return {
    sessions,
    blockedChains: detectChains(sessions),
    blockedCount: sessions.filter((session) => session.blockedBy.length > 0).length,
  };
}

/** Build a validated, injection-safe session cancel/terminate command. */
export function buildKillSessionCommand(
  engine: string | null | undefined,
  sessionId: string,
  mode: KillMode = 'cancel'
): string | null {
  if (typeof sessionId !== 'string' || !VALID_ID.test(sessionId)) {
    throw new Error('invalid session id');
  }
  const id = engineId(engine);
  if (id === 'postgres') {
    const action = mode === 'terminate' ? 'pg_terminate_backend' : 'pg_cancel_backend';
    return `${kw('select')} ${action}(${sessionId});`;
  }
  if (id === 'mysql') {
    return `${kw('kill')} ${mode === 'terminate' ? kw('connection') : kw('query')} ${sessionId};`;
  }
  if (id === 'redis') return `${kw('client')} ${kw('kill')} ${kw('id')} ${sessionId}`;
  return null;
}
