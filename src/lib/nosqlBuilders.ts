/** MongoDB aggregation stages supported by the pure builder. */
export type MongoStage =
  | { $match: Record<string, unknown> }
  | { $project: Record<string, unknown> }
  | { $group: { _id: string | Record<string, unknown> | null; [key: string]: unknown } }
  | { $sort: Record<string, 1 | -1> }
  | { $limit: number }
  | { $skip: number }
  | { $unwind: string | { path: string; preserveNullAndEmptyArrays?: boolean } };

export interface MongoAggregation {
  collection: string;
  pipelineJson: string;
  commandPreview: string;
}

export type RedisKeyType = 'string' | 'hash' | 'list' | 'set' | 'zset' | 'stream' | 'none' | 'unknown';

export interface RedisTtlInfo {
  status: 'missing' | 'persistent' | 'expiring_soon' | 'normal';
  secondsRemaining: number | null;
}

const kw = (word: string): string => word.toUpperCase();
const CONTROL_CHARS = /[\u0000-\u001f\u007f]/;

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function hasControlChars(value: string): boolean {
  return CONTROL_CHARS.test(value);
}

function validateFieldRef(value: string): void {
  if (!value.trim() || hasControlChars(value) || !value.startsWith('$')) {
    throw new Error('invalid field reference');
  }
}

function validateStage(stage: MongoStage, index: number): void {
  if (!isPlainObject(stage)) throw new Error('invalid stage at index ' + String(index));
  const record: Record<string, unknown> = stage;
  const keys = Object.keys(record);
  if (keys.length !== 1) throw new Error('stage must have one operator at index ' + String(index));
  const key = keys[0];
  const value = record[key];

  if (key === '$match' || key === '$project') {
    if (!isPlainObject(value)) throw new Error('invalid stage document at index ' + String(index));
    for (const name of Object.keys(value)) {
      if (!name.trim() || hasControlChars(name)) throw new Error('invalid field name');
    }
    if (key === '$project') {
      for (const entry of Object.values(value)) {
        if (typeof entry === 'string') validateFieldRef(entry);
      }
    }
    return;
  }
  if (key === '$group') {
    if (!isPlainObject(value)) throw new Error('invalid group at index ' + String(index));
    const id = value._id;
    if (typeof id === 'string') validateFieldRef(id);
    else if (id !== null && !isPlainObject(id)) throw new Error('invalid group id');
    for (const [name, accumulator] of Object.entries(value)) {
      if (name === '_id') continue;
      if (!isPlainObject(accumulator) || Object.keys(accumulator).length !== 1) {
        throw new Error('invalid accumulator');
      }
      const op = Object.keys(accumulator)[0];
      if (!['$sum', '$avg', '$min', '$max', '$count'].includes(op)) {
        throw new Error('unsupported accumulator');
      }
      const operand = accumulator[op];
      if (op !== '$count' && typeof operand === 'string') validateFieldRef(operand);
      if (op === '$count' && !isPlainObject(operand)) throw new Error('invalid count accumulator');
    }
    return;
  }
  if (key === '$sort') {
    if (!isPlainObject(value)) throw new Error('invalid sort');
    for (const [name, direction] of Object.entries(value)) {
      if (!name.trim() || hasControlChars(name)) throw new Error('invalid sort field');
      if (direction !== 1 && direction !== -1) throw new Error('invalid sort direction');
    }
    return;
  }
  if (key === '$limit') {
    if (!Number.isInteger(value) || (value as number) < 1) throw new Error('invalid limit');
    return;
  }
  if (key === '$skip') {
    if (!Number.isInteger(value) || (value as number) < 0) throw new Error('invalid skip');
    return;
  }
  if (key === '$unwind') {
    if (typeof value === 'string') {
      validateFieldRef(value);
    } else if (isPlainObject(value)) {
      const path = value.path;
      if (typeof path !== 'string') throw new Error('invalid unwind path');
      validateFieldRef(path);
      if (value.preserveNullAndEmptyArrays !== undefined && typeof value.preserveNullAndEmptyArrays !== 'boolean') {
        throw new Error('invalid unwind option');
      }
    } else {
      throw new Error('invalid unwind');
    }
    return;
  }
  throw new Error('unsupported stage');
}

/** Build and validate a MongoDB aggregation command from typed stages. */
export function buildMongoAggregation(collection: string, stages: MongoStage[]): MongoAggregation {
  if (typeof collection !== 'string' || !collection.trim() || hasControlChars(collection)) {
    throw new Error('invalid collection name');
  }
  if (!Array.isArray(stages)) throw new Error('invalid pipeline');
  stages.forEach((stage, index) => validateStage(stage, index));
  const pipelineJson = JSON.stringify(stages, null, 2);
  return {
    collection,
    pipelineJson,
    commandPreview: `db[${JSON.stringify(collection)}].aggregate(${pipelineJson})`,
  };
}

/** Parse and validate a JSON array of aggregation stages. */
export function parseMongoPipelineJson(rawJson: string): MongoStage[] {
  if (typeof rawJson !== 'string' || !rawJson.trim()) throw new Error('invalid pipeline json');
  let parsed: unknown;
  try {
    parsed = JSON.parse(rawJson);
  } catch {
    throw new Error('invalid pipeline json');
  }
  if (!Array.isArray(parsed)) throw new Error('pipeline must be an array');
  const stages = parsed as MongoStage[];
  stages.forEach((stage, index) => validateStage(stage, index));
  return stages;
}

/** Classify a Redis TTL value returned by the server. */
export function classifyRedisTtl(ttlSeconds: number): RedisTtlInfo {
  if (!Number.isFinite(ttlSeconds)) throw new Error('invalid ttl');
  if (ttlSeconds <= -2) return { status: 'missing', secondsRemaining: null };
  if (ttlSeconds === -1) return { status: 'persistent', secondsRemaining: null };
  if (ttlSeconds <= 300) return { status: 'expiring_soon', secondsRemaining: ttlSeconds };
  return { status: 'normal', secondsRemaining: ttlSeconds };
}

function redisArg(value: string): string {
  if (/^[\w.:@%+\-/]+$/.test(value)) return value;
  return (
    '"' +
    value
      .replace(/\\/g, '\\\\')
      .replace(/"/g, '\\"')
      .replace(/\r/g, '\\r')
      .replace(/\n/g, '\\n') +
    '"'
  );
}

function validateKey(key: string): void {
  if (typeof key !== 'string' || !key.trim() || key.includes('\u0000')) {
    throw new Error('invalid key');
  }
}

function validateLimit(limit: number, fallback: number): number {
  if (limit === undefined) return fallback;
  if (!Number.isInteger(limit) || limit < 1 || limit > 10000) throw new Error('invalid limit');
  return limit;
}

/** Build a bounded SCAN command with a safe MATCH pattern. */
export function buildRedisScanCommand(pattern = '*', cursor = '0', count?: number): string {
  if (typeof pattern !== 'string' || !pattern.trim() || hasControlChars(pattern)) {
    throw new Error('invalid scan pattern');
  }
  if (typeof cursor !== 'string' || !/^\d*$/.test(cursor)) throw new Error('invalid cursor');
  const parts = [kw('scan'), cursor || '0', kw('match'), redisArg(pattern)];
  if (count !== undefined) {
    parts.push(kw('count'), String(validateLimit(count, 100)));
  }
  return parts.join(' ');
}

/** Build a read-only inspection command for a Redis key type. */
export function buildRedisInspectCommand(key: string, type: RedisKeyType, limit?: number): string {
  validateKey(key);
  const target = redisArg(key);
  const size = validateLimit(limit ?? 100, 100);
  switch (type) {
    case 'string':
      return `${kw('get')} ${target}`;
    case 'hash':
      return `${kw('hgetall')} ${target}`;
    case 'list':
      return `${kw('lrange')} ${target} 0 ${size - 1}`;
    case 'set':
      return `${kw('smembers')} ${target}`;
    case 'zset':
      return `${kw('zrange')} ${target} 0 ${size - 1} ${kw('withscores')}`;
    case 'stream':
      return `${kw('xrange')} ${target} - + ${kw('count')} ${size}`;
    case 'none':
    case 'unknown':
      return `${kw('type')} ${target}`;
    default:
      throw new Error('unsupported redis key type');
  }
}

/** Build a TTL change command; null or negative values make the key persistent. */
export function buildRedisTtlCommand(key: string, ttlSeconds: number | null): string {
  validateKey(key);
  const target = redisArg(key);
  if (ttlSeconds === null || !Number.isFinite(ttlSeconds) || ttlSeconds < 0) {
    return `${kw('persist')} ${target}`;
  }
  return `${kw('expire')} ${target} ${Math.floor(ttlSeconds)}`;
}
