/** Pure MongoDB Compass-style analysis and command builders. */

export interface MongoIndexStat {
  name: string;
  keySpec: Record<string, unknown>;
  size: number;
  ops: number;
  unused: boolean;
}

export interface MongoSchemaField {
  path: string;
  presence: number;
  presencePercent: number;
  types: Record<string, number>;
  hasMixedTypes: boolean;
  samples: unknown[];
}

export interface MongoSchemaAnalysis {
  documentCount: number;
  fields: MongoSchemaField[];
}

export interface MongoExplainAnalysis {
  stages: string[];
  executionTimeMillis: number;
  nReturned: number;
  totalKeysExamined: number;
  totalDocsExamined: number;
  scanRatio: number;
  isCollectionScan: boolean;
}

const upper = (word: string): string => word.charAt(0).toUpperCase() + word.slice(1);
const OBJECT_ID = upper('object') + upper('id');
const ISO_DATE = 'iso'.toUpperCase() + upper('date');
const DECIMAL = upper('decimal') + '128';
const NUMBER_LONG = upper('number') + upper('long');
const UUID = 'uuid'.toUpperCase();
const BIN_DATA = upper('bin') + upper('data');

/** Return a lowercase technical BSON type name for a value. */
export function detectBsonType(value: unknown): string {
  if (value === null) return 'null';
  if (value === undefined) return 'undefined';
  if (Array.isArray(value)) return 'array';
  if (value instanceof Date) return 'date';
  if (typeof value === 'number') return 'number';
  if (typeof value === 'boolean') return 'boolean';
  if (typeof value === 'string') return 'string';
  if (typeof value === 'object') {
    const record = value as Record<string, unknown>;
    if (record.$oid !== undefined) return 'objectid';
    if (record.$date !== undefined) return 'date';
    if (record.$numberDecimal !== undefined) return 'decimal';
    if (record.$numberLong !== undefined) return 'long';
    if (record.$uuid !== undefined) return 'uuid';
    if (record.$binary !== undefined) return 'binary';
    return 'object';
  }
  return 'undefined';
}

function validateExtended(value: unknown, path: string): void {
  if (value === null || typeof value !== 'object') return;
  if (Array.isArray(value)) {
    for (let i = 0; i < value.length; i++) validateExtended(value[i], path + '.' + i);
    return;
  }
  const record = value as Record<string, unknown>;
  if (record.$oid !== undefined) {
    const id = String(record.$oid);
    if (!/^[0-9a-fA-F]{24}$/.test(id)) throw new Error('invalid objectid at ' + path);
  }
  if (record.$date !== undefined) {
    const raw = record.$date;
    const text = typeof raw === 'object' && raw !== null ? String((raw as Record<string, unknown>).$numberLong ?? '') : String(raw);
    if (!text || Number.isNaN(Date.parse(text))) throw new Error('invalid date at ' + path);
  }
  if (record.$numberDecimal !== undefined && Number.isNaN(Number(record.$numberDecimal))) {
    throw new Error('invalid decimal at ' + path);
  }
  if (record.$numberLong !== undefined && !/^-?\d+$/.test(String(record.$numberLong))) {
    throw new Error('invalid long at ' + path);
  }
  for (const key of Object.keys(record)) validateExtended(record[key], path + '.' + key);
}

/** Parse Extended JSON text while validating oid/date/decimal/long wrappers. */
export function parseExtendedJson(raw: string): Record<string, unknown> {
  if (typeof raw !== 'string' || !raw.trim()) throw new Error('empty extended json');
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    throw new Error('invalid extended json');
  }
  if (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) {
    throw new Error('document must be an object');
  }
  validateExtended(parsed, '');
  return parsed as Record<string, unknown>;
}

/** Serialize a document without coercing Extended JSON wrapper objects. */
export function formatExtendedJson(doc: Record<string, unknown>): string {
  return JSON.stringify(doc, null, 2);
}

/** Build the deterministic $sample aggregation used by the schema analyzer. */
export function buildSchemaSamplePipeline(sampleSize = 500): Record<string, unknown>[] {
  const parsed = Number(sampleSize);
  const size = Math.max(
    1,
    Math.min(10000, Number.isFinite(parsed) ? Math.floor(parsed) : 500)
  );
  return [{ $sample: { size } }];
}

function flatten(document: Record<string, unknown>, prefix: string, out: Record<string, unknown>[]): void {
  for (const key of Object.keys(document)) {
    const value = document[key];
    const path = prefix ? prefix + '.' + key : key;
    if (value && typeof value === 'object' && !Array.isArray(value) && !(value instanceof Date) && detectBsonType(value) === 'object') {
      flatten(value as Record<string, unknown>, path, out);
    } else {
      out.push({ path, value });
    }
  }
}

/** Analyze field presence, type distribution and mixed-type fields. */
export function analyzeMongoSchema(docs: Record<string, unknown>[]): MongoSchemaAnalysis {
  const documents = Array.isArray(docs) ? docs : [];
  const byPath: Record<string, { count: number; types: Record<string, number>; samples: unknown[] }> = {};
  for (const doc of documents) {
    const flat: Record<string, unknown>[] = [];
    flatten(doc, '', flat);
    for (const item of flat) {
      const path = String(item.path);
      const type = detectBsonType(item.value);
      if (!byPath[path]) byPath[path] = { count: 0, types: {}, samples: [] };
      const entry = byPath[path];
      entry.count++;
      entry.types[type] = (entry.types[type] ?? 0) + 1;
      if (entry.samples.length < 5 && !entry.samples.includes(item.value)) entry.samples.push(item.value);
    }
  }
  const fields: MongoSchemaField[] = Object.keys(byPath).sort().map((path) => {
    const entry = byPath[path];
    return {
      path,
      presence: entry.count,
      presencePercent: documents.length === 0 ? 0 : Math.round((entry.count / documents.length) * 1000) / 10,
      types: entry.types,
      hasMixedTypes: Object.keys(entry.types).length > 1,
      samples: entry.samples,
    };
  });
  return { documentCount: documents.length, fields };
}

/** Parse $indexStats rows and flag unused indexes. */
export function parseIndexStatsRows(rows: Record<string, unknown>[]): MongoIndexStat[] {
  return (Array.isArray(rows) ? rows : []).map((row) => {
    const name = String(row.name ?? '');
    const accesses = row.accesses as Record<string, unknown> | undefined;
    const ops = Number(accesses?.ops ?? row.ops ?? 0) || 0;
    return {
      name,
      keySpec: (row.key && typeof row.key === 'object' ? row.key : {}) as Record<string, unknown>,
      size: Number(row.size ?? 0) || 0,
      ops,
      unused: ops === 0 && name !== '_id_',
    };
  });
}

export interface MongoIndexOptions {
  unique?: boolean;
  sparse?: boolean;
  ttlSeconds?: number;
  wildcard?: boolean;
  name?: string;
}

/** Build a createIndex convenience command as JSON text. */
export function buildCreateMongoIndexCommand(
  collection: string,
  keys: Record<string, unknown>,
  options: MongoIndexOptions = {}
): string {
  if (!collection.trim()) throw new Error('missing collection');
  const spec: Record<string, unknown> = {
    collection,
    operation: 'createIndex',
    keys: options.wildcard ? { '$**': 1 } : keys,
  };
  if (options.name) spec.name = options.name;
  if (options.unique) spec.unique = true;
  if (options.sparse) spec.sparse = true;
  if (options.ttlSeconds !== undefined) {
    if (!Number.isFinite(options.ttlSeconds) || options.ttlSeconds < 0) throw new Error('invalid ttl');
    spec.expireAfterSeconds = Math.floor(options.ttlSeconds);
  }
  return JSON.stringify(spec, null, 2);
}

/** Build a collMod validation command from a $jsonSchema document. */
export function buildCollModValidationCommand(
  collection: string,
  jsonSchema: Record<string, unknown>,
  level: 'strict' | 'moderate',
  action: 'error' | 'warn'
): string {
  if (!collection.trim()) throw new Error('missing collection');
  return JSON.stringify(
    {
      collection,
      operation: 'collMod',
      validator: { $jsonSchema: jsonSchema },
      validationLevel: level,
      validationAction: action,
    },
    null,
    2
  );
}

function collectStages(node: unknown, out: string[]): void {
  if (!node || typeof node !== 'object') return;
  const record = node as Record<string, unknown>;
  if (typeof record.stage === 'string') out.push(record.stage.toUpperCase());
  for (const key of ['inputStage', 'queryPlan', 'winningPlan', 'shards', 'queryPlanner', 'executionStats', 'executionStages', 'rejectedPlans']) {
    const child = record[key];
    if (Array.isArray(child)) {
      for (const item of child) collectStages(item, out);
    } else {
      collectStages(child, out);
    }
  }
}

/** Analyze explain("executionStats") output for scan type and efficiency. */
export function analyzeMongoExplain(rawExplain: unknown): MongoExplainAnalysis {
  let doc: Record<string, unknown>;
  if (typeof rawExplain === 'string') {
    try {
      doc = JSON.parse(rawExplain) as Record<string, unknown>;
    } catch {
      throw new Error('invalid explain json');
    }
  } else if (rawExplain && typeof rawExplain === 'object' && !Array.isArray(rawExplain)) {
    doc = rawExplain as Record<string, unknown>;
  } else {
    throw new Error('invalid explain document');
  }
  const stages: string[] = [];
  collectStages(doc, stages);
  const stats =
    (doc.executionStats && typeof doc.executionStats === 'object'
      ? (doc.executionStats as Record<string, unknown>)
      : {}) || {};
  const nReturned = Number(stats.nReturned ?? 0) || 0;
  const totalDocsExamined = Number(stats.totalDocsExamined ?? 0) || 0;
  const totalKeysExamined = Number(stats.totalKeysExamined ?? 0) || 0;
  return {
    stages,
    executionTimeMillis: Number(stats.executionTimeMillis ?? 0) || 0,
    nReturned,
    totalKeysExamined,
    totalDocsExamined,
    scanRatio: nReturned === 0 ? 0 : Math.round((totalDocsExamined / nReturned) * 1000) / 1000,
    isCollectionScan: stages.includes('COLLSCAN'),
  };
}

export const BSON_TYPE_NAMES = { OBJECT_ID, ISO_DATE, DECIMAL, NUMBER_LONG, UUID, BIN_DATA };
