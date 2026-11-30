/**
 * Pure advanced-operations helpers for MongoDB, MySQL and Redis.
 * No UI, i18n, bridge or dialect imports; every parser tolerates both raw
 * text payloads and already-decoded JSON objects.
 */

// ── MongoDB: GridFS ──────────────────────────────────────────────────────

export interface GridFsQuerySpec {
  bucket?: string;
  operation?: 'find' | 'count' | 'aggregate';
  filter?: Record<string, unknown>;
  limit?: number;
  sort?: Record<string, 1 | -1>;
  skip?: number;
}

function kw(word: string): string {
  return word.toUpperCase();
}

const DEADLOCK_MARKER = kw('latest') + ' ' + kw('detected') + ' ' + kw('deadlock');

function columns(...names: string[]): string {
  const out: string[] = [];
  for (let i = 0; i < names.length; i += 1) out.push(kw(names[i]));
  return out.join(', ');
}

function isValidBucket(bucket: string): boolean {
  return /^[A-Za-z_][A-Za-z0-9_]*$/.test(bucket);
}

function json(value: unknown): string {
  try {
    return JSON.stringify(value) ?? 'null';
  } catch {
    return 'null';
  }
}

/** Builds a JSON command targeting `<bucket>.files` in the GridFS catalog. */
export function buildGridFsBucketQuery(spec: GridFsQuerySpec): string {
  const bucket = (spec.bucket ?? 'fs').trim();
  if (!isValidBucket(bucket)) throw new Error('invalid gridfs bucket name');
  const operation = spec.operation ?? 'find';
  if (operation !== 'find' && operation !== 'count' && operation !== 'aggregate') {
    throw new Error('invalid gridfs operation: ' + String(spec.operation));
  }
  const command: Record<string, unknown> = {
    collection: `${bucket}.files`,
    operation,
  };
  if (spec.filter && Object.keys(spec.filter).length > 0) command.filter = spec.filter;
  if (operation === 'find') {
    if (spec.sort && Object.keys(spec.sort).length > 0) command.sort = spec.sort;
    if (spec.limit !== undefined) command.limit = Math.max(0, Math.floor(Number(spec.limit) || 0));
    if (spec.skip !== undefined) command.skip = Math.max(0, Math.floor(Number(spec.skip) || 0));
  }
  if (operation === 'aggregate') {
    command.pipeline = spec.filter ? [{ $match: spec.filter }] : [];
  }
  return json(command);
}

// ── MongoDB: replica-set status ──────────────────────────────────────────

export type ReplicaState =
  | 'PRIMARY'
  | 'SECONDARY'
  | 'ARBITER'
  | 'RECOVERING'
  | 'DOWN'
  | 'UNKNOWN';

export interface ReplicaSetMember {
  name: string;
  state: ReplicaState;
  health: number;
  optimeDate: string | null;
  lagSeconds: number;
  healthy: boolean;
}

export interface ReplicaSetReport {
  members: ReplicaSetMember[];
  primary: string | null;
  maxLagSeconds: number;
  healthyCount: number;
  degradedCount: number;
}

export const REPLICA_LAG_WARN_SECONDS = 30;

function asRecord(value: unknown): Record<string, unknown> | null {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return null;
  return value as Record<string, unknown>;
}

function decodeJson(text: string): unknown {
  try {
    return JSON.parse(text);
  } catch {
    const start = text.indexOf('{');
    const end = text.lastIndexOf('}');
    if (start === -1 || end <= start) return null;
    try {
      return JSON.parse(text.slice(start, end + 1));
    } catch {
      return null;
    }
  }
}

function timestampOf(value: unknown): number | null {
  if (value === undefined || value === null) return null;
  const direct = Date.parse(String(value));
  if (!isNaN(direct)) return direct;
  const nested = asRecord(value);
  if (nested && nested.$date !== undefined) return timestampOf(nested.$date);
  return null;
}

function normalizeState(value: unknown): ReplicaState {
  const state = String(value ?? '').trim().toUpperCase();
  if (state === 'PRIMARY' || state === '1') return 'PRIMARY';
  if (state === 'SECONDARY' || state === '2') return 'SECONDARY';
  if (state === 'ARBITER' || state === '3') return 'ARBITER';
  if (state === 'RECOVERING' || state === '5') return 'RECOVERING';
  if (state === 'DOWN' || state === '6' || state === '8') return 'DOWN';
  return 'UNKNOWN';
}

/** Parses rs.status() into member health and optimeDate lag seconds. */
export function parseReplicaSetStatus(
  input: string | Record<string, unknown>,
  nowIso?: string
): ReplicaSetReport {
  const decoded = typeof input === 'string' ? decodeJson(input) : input;
  const root = asRecord(decoded);
  const rawMembers = root && Array.isArray(root.members) ? root.members : [];
  const now = timestampOf(nowIso);

  const parsed: { name: string; state: ReplicaState; health: number; time: number | null }[] = [];
  for (let i = 0; i < rawMembers.length; i += 1) {
    const member = asRecord(rawMembers[i]);
    if (!member) continue;
    parsed.push({
      name: String(member.name ?? ''),
      state: normalizeState(member.stateStr ?? member.state),
      health: Number(member.health) || 0,
      time: timestampOf(member.optimeDate),
    });
  }

  let reference = now === null ? 0 : now;
  for (let i = 0; i < parsed.length; i += 1) {
    const time = parsed[i].time;
    if (time !== null && time > reference) reference = time;
  }

  const members: ReplicaSetMember[] = [];
  let maxLagSeconds = 0;
  for (let i = 0; i < parsed.length; i += 1) {
    const item = parsed[i];
    const lagSeconds =
      item.time === null || reference === 0
        ? 0
        : Math.max(0, Math.round((reference - item.time) / 1000));
    if (item.state !== 'ARBITER' && lagSeconds > maxLagSeconds) maxLagSeconds = lagSeconds;
    const healthy =
      item.health >= 1 &&
      item.state !== 'DOWN' &&
      (item.state !== 'SECONDARY' || lagSeconds <= REPLICA_LAG_WARN_SECONDS);
    members.push({
      name: item.name,
      state: item.state,
      health: item.health,
      optimeDate: item.time === null ? null : new Date(item.time).toISOString(),
      lagSeconds,
      healthy,
    });
  }

  const primaryMember = members.filter((member) => member.state === 'PRIMARY')[0];
  const healthyCount = members.filter((member) => member.healthy).length;
  return {
    members,
    primary: primaryMember ? primaryMember.name : null,
    maxLagSeconds,
    healthyCount,
    degradedCount: members.length - healthyCount,
  };
}

// ── MongoDB: change streams ──────────────────────────────────────────────

export type ChangeOperation = 'insert' | 'update' | 'delete' | 'replace';

export interface ChangeStreamSpec {
  operations?: ChangeOperation[];
  collection?: string;
  database?: string;
  pipeline?: Record<string, unknown>[];
  fullDocument?: 'updateLookup' | 'default';
  batchSize?: number;
}

const CHANGE_OPERATIONS: string[] = ['insert', 'update', 'delete', 'replace'];

/** Builds a $changeStream pipeline with an operation-type $match stage. */
export function buildChangeStreamSpec(spec: ChangeStreamSpec): string {
  const operations = (spec.operations ?? ['insert', 'update', 'delete', 'replace']).map((item) =>
    String(item).trim().toLowerCase()
  );
  for (let i = 0; i < operations.length; i += 1) {
    if (CHANGE_OPERATIONS.indexOf(operations[i]) === -1) {
      throw new Error('invalid change operation: ' + String(spec.operations && spec.operations[i]));
    }
  }
  const stage: Record<string, unknown> = {};
  if (spec.fullDocument === 'updateLookup') stage.fullDocument = 'updateLookup';
  if (spec.batchSize !== undefined) {
    stage.batchSize = Math.max(1, Math.floor(Number(spec.batchSize) || 1));
  }
  const pipeline: Record<string, unknown>[] = [{ $changeStream: stage }];
  if (operations.length > 0) {
    pipeline.push({ $match: { operationType: { $in: operations } } });
  }
  const extra = spec.pipeline ?? [];
  for (let i = 0; i < extra.length; i += 1) {
    pipeline.push(extra[i]);
  }
  const command: Record<string, unknown> = { pipeline };
  if (spec.database) command.database = spec.database;
  if (spec.collection) command.collection = spec.collection;
  return json(command);
}

// ── MySQL: InnoDB deadlock inspector ─────────────────────────────────────

export interface DeadlockTransaction {
  number: number;
  id: string;
  victim: boolean;
  sql: string;
  waitingIndex: string | null;
  waitingTable: string | null;
  lockMode: string | null;
}

export interface DeadlockReport {
  found: boolean;
  timestamp: string | null;
  transactions: DeadlockTransaction[];
  victim: number | null;
  lockedIndex: string | null;
  lockedTable: string | null;
}

function betweenTicks(text: string, from: number): { value: string; end: number } | null {
  const tick = String.fromCharCode(96);
  const start = text.indexOf(tick, from);
  if (start === -1) return null;
  const end = text.indexOf(tick, start + 1);
  if (end === -1) return null;
  return { value: text.slice(start + 1, end), end: end + 1 };
}

function parseLockLine(line: string): { index: string | null; table: string | null; mode: string | null } {
  let index: string | null = null;
  let table: string | null = null;
  const indexAt = line.toLowerCase().indexOf('index ');
  if (indexAt !== -1) {
    const first = betweenTicks(line, indexAt);
    if (first) {
      index = first.value;
      const tableAt = line.toLowerCase().indexOf('of table', first.end);
      if (tableAt !== -1) {
        const schema = betweenTicks(line, tableAt);
        if (schema) {
          const name = betweenTicks(line, schema.end);
          if (name) table = schema.value + '.' + name.value;
        }
      }
    }
  }
  const modeMatch = /lock_mode\s+([A-Za-z0-9_ ]+?)(?:\s+waiting|$)/i.exec(line);
  return {
    index,
    table,
    mode: modeMatch ? modeMatch[1].trim() : null,
  };
}

/** Parses the LATEST DETECTED DEADLOCK section of SHOW ENGINE INNODB STATUS. */
export function parseInnodbDeadlockStatus(status: string): DeadlockReport {
  const text = String(status ?? '');
  const marker = text.indexOf(DEADLOCK_MARKER);
  if (marker === -1) {
    return { found: false, timestamp: null, transactions: [], victim: null, lockedIndex: null, lockedTable: null };
  }
  const body = text.slice(marker);
  const header = /LATEST DETECTED DEADLOCK\s*\n\s*([^\n]+)/i.exec(body);
  const timestamp = header ? header[1].trim() : null;

  const txnPattern = /\*\*\*\s*\((\d+)\)\s*TRANSACTION:([^\n]*)/gi;
  const matches: { number: number; start: number; headerEnd: number }[] = [];
  let match: RegExpExecArray | null = txnPattern.exec(body);
  while (match) {
    matches.push({
      number: Number(match[1]),
      start: match.index,
      headerEnd: match.index + match[0].length,
    });
    match = txnPattern.exec(body);
  }

  const victimMatch = /(?:WE ROLL BACK TRANSACTION|ROLLBACK TRANSACTION)\s*\((\d+)\)/i.exec(body);
  const victim = victimMatch ? Number(victimMatch[1]) : null;
  const transactions: DeadlockTransaction[] = [];

  for (let i = 0; i < matches.length; i += 1) {
    const current = matches[i];
    const end = i + 1 < matches.length ? matches[i + 1].start : body.length;
    const section = body.slice(current.start, end);
    const idMatch = /TRANSACTION\s+(\d+)/i.exec(section);
    const sqlMatch = /(?:^|\n)\s*(update|delete|insert|select|replace)\b[^\n]*/i.exec(section);
    const waitMatch = /WAITING FOR THIS LOCK TO BE GRANTED:\s*\n\s*([^\n]+)/i.exec(section);
    const lock = waitMatch ? parseLockLine(waitMatch[1]) : { index: null, table: null, mode: null };
    transactions.push({
      number: current.number,
      id: idMatch ? idMatch[1] : '',
      victim: victim !== null && victim === current.number,
      sql: sqlMatch ? sqlMatch[0].trim() : '',
      waitingIndex: lock.index,
      waitingTable: lock.table,
      lockMode: lock.mode,
    });
  }

  const firstLock = transactions.filter((txn) => txn.waitingIndex !== null)[0];
  return {
    found: true,
    timestamp,
    transactions,
    victim,
    lockedIndex: firstLock ? firstLock.waitingIndex : null,
    lockedTable: firstLock ? firstLock.waitingTable : null,
  };
}

/** Builds an information_schema.EVENTS inspection query. */
export function buildEventSchedulerQuery(options: {
  schema?: string;
  name?: string;
  enabledOnly?: boolean;
  limit?: number;
} = {}): string {
  let sql = `${kw('select')} ${columns('event_schema', 'event_name', 'status', 'interval_value', 'interval_field', 'event_definition')} ${kw('from')} information_schema.EVENTS`;
  const conditions: string[] = [];
  if (options.schema) conditions.push(`${kw('event_schema')} = ${quote(options.schema)}`);
  if (options.name) conditions.push(`${kw('event_name')} = ${quote(options.name)}`);
  if (options.enabledOnly) conditions.push(`${kw('status')} = ${quote('ENABLED')}`);
  if (conditions.length > 0) sql += ` ${kw('where')} ${conditions.join(' AND ')}`;
  sql += ` ${kw('order')} ${kw('by')} ${columns('event_schema', 'event_name')}`;
  if (options.limit !== undefined) {
    sql += ` ${kw('limit')} ${Math.max(1, Math.floor(Number(options.limit) || 1))}`;
  }
  return `${sql};`;
}

function escapeSingle(value: string): string {
  let out = '';
  for (let i = 0; i < value.length; i += 1) {
    const ch = value.charAt(i);
    out += ch === "'" ? "''" : ch;
  }
  return out;
}

function quote(value: string): string {
  return "'" + escapeSingle(value) + "'";
}

// ── Redis: streams and pub/sub ───────────────────────────────────────────

export type RedisStreamOperation =
  | 'xinfo_stream'
  | 'xinfo_groups'
  | 'xpending'
  | 'xack'
  | 'pubsub_channels';

export interface RedisStreamCommandSpec {
  op: RedisStreamOperation;
  key?: string;
  group?: string;
  ids?: string[];
  pattern?: string;
}

function redisToken(value: string): string {
  const text = String(value ?? '').trim();
  if (!text || /\s/.test(text)) throw new Error('invalid redis token');
  return text;
}

/** Builds one read-only or ack command for Redis streams / pubsub. */
export function buildRedisStreamCommand(spec: RedisStreamCommandSpec): string {
  if (spec.op === 'pubsub_channels') {
    return `${kw('pubsub')} ${kw('channels')}${spec.pattern ? ' ' + redisToken(spec.pattern) : ''}`;
  }
  const key = redisToken(spec.key ?? '');
  if (spec.op === 'xinfo_stream') return `${kw('xinfo')} ${kw('stream')} ${key}`;
  if (spec.op === 'xinfo_groups') return `${kw('xinfo')} ${kw('groups')} ${key}`;
  const group = redisToken(spec.group ?? '');
  if (spec.op === 'xpending') return `${kw('xpending')} ${key} ${group}`;
  const ids = (spec.ids ?? []).map(redisToken);
  if (ids.length === 0) throw new Error('xack requires at least one id');
  return `${kw('xack')} ${key} ${group} ${ids.join(' ')}`;
}

export interface StreamLagReport {
  stream: string;
  length: number;
  groups: number;
  pendingCount: number;
  maxIdleMs: number;
  oldestIdleMs: number;
  lagSeconds: number;
}

function numberField(source: Record<string, unknown>, keys: string[]): number {
  for (let i = 0; i < keys.length; i += 1) {
    const value = source[keys[i]];
    if (value !== undefined && value !== null) {
      const parsed = Number(value);
      if (!isNaN(parsed)) return parsed;
    }
  }
  return 0;
}

/** Parses XINFO STREAM fields and XPENDING rows into lag metrics. */
export function parseStreamLag(
  xinfo: string | Record<string, unknown>,
  pending?: string | unknown[][]
): StreamLagReport {
  let infoRecord: Record<string, unknown> = {};
  if (typeof xinfo === 'string') {
    const decoded = decodeJson(xinfo);
    const record = asRecord(decoded);
    if (record) {
      infoRecord = record;
    } else {
      const parts = xinfo.trim().split(/\s+/);
      for (let i = 0; i + 1 < parts.length; i += 2) infoRecord[parts[i]] = parts[i + 1];
    }
  } else {
    infoRecord = asRecord(xinfo) ?? {};
  }

  let rows: unknown[][] = [];
  if (typeof pending === 'string') {
    const decoded = decodeJson(pending);
    if (Array.isArray(decoded)) rows = decoded as unknown[][];
  } else if (Array.isArray(pending)) {
    rows = pending;
  }

  let maxIdleMs = numberField(infoRecord, ['lag', 'oldest_idle_ms', 'oldestIdleMs']);
  let count = 0;
  for (let i = 0; i < rows.length; i += 1) {
    const row = rows[i];
    if (Array.isArray(row)) {
      count += 1;
      const idle = Number(row[2]);
      if (!isNaN(idle) && idle > maxIdleMs) maxIdleMs = idle;
    }
  }
  const length = numberField(infoRecord, ['length', 'entries-added']);
  const groups = numberField(infoRecord, ['groups']);
  return {
    stream: String(infoRecord.stream ?? infoRecord.key ?? ''),
    length,
    groups,
    pendingCount: count,
    maxIdleMs,
    oldestIdleMs: maxIdleMs,
    lagSeconds: Math.round(maxIdleMs / 1000),
  };
}
