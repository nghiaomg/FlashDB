import { dialectFor } from '@/lib/dialect';
import { valueToSqlLiteral } from '@/lib/sqlBuilders';

export type EngineId = 'postgres' | 'mysql' | 'duckdb' | 'mongodb' | 'redis';
export type BackupFormat = 'sql' | 'json' | 'ndjson';
export type BackupMode = 'full' | 'schema-only' | 'data-only';
export type BackupObjectKind = 'table' | 'view' | 'collection' | 'key';

export interface BackupColumn {
  name: string;
  dataType?: string;
  isNullable?: boolean | string;
  columnDefault?: string | null;
  dataTypeID?: number;
}

export interface BackupObject {
  name: string;
  schema?: string;
  kind: BackupObjectKind;
  columns?: BackupColumn[];
  primaryKeys?: string[];
  rows?: Record<string, unknown>[];
  documents?: Record<string, unknown>[];
  indexes?: Record<string, unknown>[];
  redisType?: string;
  value?: unknown;
}

export interface BackupInput {
  engine: EngineId;
  objects: BackupObject[];
  createdAt?: string;
}

export interface BackupOptions {
  engine: EngineId;
  format: BackupFormat;
  mode: BackupMode;
  includeDrop?: boolean;
  batchInsertSize?: number;
  selectedObjects?: string[];
  maxRowsPerObject?: number;
}

export interface BackupSnapshot {
  format: 'flashdb-backup';
  version: 1;
  engine: EngineId;
  createdAt: string;
  mode: BackupMode;
  objects: BackupObject[];
}

export interface RestoreStep {
  kind: 'sql' | 'json' | 'command';
  target?: string;
  statement: string;
}

export interface RestorePlan {
  engine: EngineId;
  sourceFormat: BackupFormat;
  objectCount: number;
  statementCount: number;
  warnings: string[];
  steps: RestoreStep[];
}

const SQL_ENGINES: EngineId[] = ['postgres', 'mysql', 'duckdb'];
const ENGINE_IDS: EngineId[] = [...SQL_ENGINES, 'mongodb', 'redis'];

const kw = (word: string): string => word.toUpperCase();

export function getSupportedBackupFormats(engine: EngineId): BackupFormat[] {
  if (!ENGINE_IDS.includes(engine)) throw new Error('unknown engine: ' + String(engine));
  if (engine === 'mongodb' || engine === 'redis') return ['json', 'ndjson'];
  return ['sql', 'json', 'ndjson'];
}

function boundRows(rows: Record<string, unknown>[], max?: number): Record<string, unknown>[] {
  if (max === undefined) return [...rows];
  const limit = Math.max(0, Math.floor(max));
  return rows.slice(0, limit);
}

function makeSnapshot(input: BackupInput, options: BackupOptions): BackupSnapshot {
  const selected = options.selectedObjects;
  const objects = input.objects
    .filter((object) => {
      if (!selected || selected.length === 0) return true;
      return selected.includes(object.name) || selected.includes(`${object.schema ?? ''}.${object.name}`);
    })
    .map((object) => {
      const rows = boundRows(object.rows ?? [], options.maxRowsPerObject);
      const documents = boundRows(object.documents ?? [], options.maxRowsPerObject);
      return { ...object, ...(object.rows ? { rows } : {}), ...(object.documents ? { documents } : {}) };
    });
  return {
    format: 'flashdb-backup',
    version: 1,
    engine: input.engine,
    createdAt: input.createdAt ?? new Date().toISOString(),
    mode: options.mode,
    objects,
  };
}

function sqlType(column: BackupColumn): string {
  const raw = (column.dataType ?? 'text').trim();
  return /^[a-z][a-z0-9_ ]*(\(\d+(,\d+)?\))?$/i.test(raw) ? raw : 'text';
}

function isNullable(column: BackupColumn): boolean {
  const value = column.isNullable;
  if (typeof value === 'string') return /^yes$/i.test(value.trim());
  return value !== false;
}

function createTableStatement(
  dialect: ReturnType<typeof dialectFor>,
  object: BackupObject
): string {
  const columns = (object.columns ?? []).map((column) => {
    const suffix = isNullable(column) ? '' : ` ${kw('not null')}`;
    return `${dialect.quoteIdent(column.name)} ${sqlType(column)}${suffix}`;
  });
  const keys = object.primaryKeys ?? [];
  if (keys.length > 0) {
    columns.push(`${kw('primary key')} (${keys.map((key) => dialect.quoteIdent(key)).join(', ')})`);
  }
  if (columns.length === 0) return '';
  const target = dialect.quoteQualified(object.schema ?? '', object.name);
  return `${kw('create table')} ${target} (${columns.join(', ')});`;
}

function insertStatements(
  dialect: ReturnType<typeof dialectFor>,
  object: BackupObject,
  batchSize?: number
): string[] {
  const rows = object.rows ?? [];
  if (rows.length === 0) return [];
  const names = (object.columns ?? []).map((column) => column.name);
  const columns = names.length > 0 ? names : Object.keys(rows[0]);
  if (columns.length === 0) return [];
  const target = dialect.quoteQualified(object.schema ?? '', object.name);
  const columnList = columns.map((name) => dialect.quoteIdent(name)).join(', ');
  const batch = Math.max(1, Math.min(1000, Math.floor(batchSize ?? 100)));
  const tuples = rows.map((row) => {
    const values = columns.map((name) => {
      const column = (object.columns ?? []).find((item) => item.name === name);
      return valueToSqlLiteral(row[name], column?.dataTypeID, dialect);
    });
    return `(${values.join(', ')})`;
  });
  const out: string[] = [];
  for (let i = 0; i < tuples.length; i += batch) {
    out.push(
      `${kw('insert into')} ${target} (${columnList}) ${kw('values')} ${tuples.slice(i, i + batch).join(', ')};`
    );
  }
  return out;
}

function serializeSql(snapshot: BackupSnapshot, options: BackupOptions): string {
  if (!SQL_ENGINES.includes(snapshot.engine)) {
    throw new Error('sql format not supported for engine: ' + snapshot.engine);
  }
  const dialect = dialectFor(snapshot.engine);
  const lines: string[] = [];
  for (const object of snapshot.objects) {
    const target = dialect.quoteQualified(object.schema ?? '', object.name);
    if (options.includeDrop) {
      lines.push(`${kw('drop table if exists')} ${target};`);
    }
    if (snapshot.mode !== 'data-only') {
      const ddl = createTableStatement(dialect, object);
      if (ddl) lines.push(ddl);
    }
    if (snapshot.mode !== 'schema-only') {
      lines.push(...insertStatements(dialect, object, options.batchInsertSize));
    }
  }
  return lines.join('\n');
}

export function serializeBackup(input: BackupInput, options: BackupOptions): string {
  if (input.engine !== options.engine) throw new Error('engine mismatch in backup input');
  const formats = getSupportedBackupFormats(options.engine);
  if (!formats.includes(options.format)) {
    throw new Error('format not supported for engine: ' + options.format);
  }
  if (options.mode !== 'full' && options.mode !== 'schema-only' && options.mode !== 'data-only') {
    throw new Error('unknown backup mode: ' + String(options.mode));
  }
  const snapshot = makeSnapshot(input, options);
  if (options.format === 'sql') return serializeSql(snapshot, options);
  if (options.format === 'json') return JSON.stringify(snapshot, null, 2);
  const header = {
    format: snapshot.format,
    version: snapshot.version,
    kind: 'header',
    engine: snapshot.engine,
    createdAt: snapshot.createdAt,
    mode: snapshot.mode,
  };
  return [JSON.stringify(header), ...snapshot.objects.map((object) => JSON.stringify(object))].join('\n');
}

function splitSqlStatements(text: string): string[] {
  const out: string[] = [];
  let current = '';
  let single = false;
  let double = false;
  let lineComment = false;
  let blockComment = false;
  let dollarTag: string | null = null;
  for (let i = 0; i < text.length; i++) {
    const char = text[i];
    const next = text[i + 1] ?? '';
    if (lineComment) {
      current += char;
      if (char === '\n') lineComment = false;
      continue;
    }
    if (blockComment) {
      current += char;
      if (char === '*' && next === '/') {
        current += next;
        i++;
        blockComment = false;
      }
      continue;
    }
    if (dollarTag) {
      if (text.startsWith(dollarTag, i)) {
        current += dollarTag;
        i += dollarTag.length - 1;
        dollarTag = null;
      } else {
        current += char;
      }
      continue;
    }
    if (single) {
      current += char;
      if (char === "'") {
        if (next === "'") {
          current += next;
          i++;
        } else {
          single = false;
        }
      }
      continue;
    }
    if (double) {
      current += char;
      if (char === '"') {
        if (next === '"') {
          current += next;
          i++;
        } else {
          double = false;
        }
      }
      continue;
    }
    if (char === '-' && next === '-') {
      current += char + next;
      i++;
      lineComment = true;
    } else if (char === '/' && next === '*') {
      current += char + next;
      i++;
      blockComment = true;
    } else if (char === "'") {
      single = true;
      current += char;
    } else if (char === '"') {
      double = true;
      current += char;
    } else if (char === '$') {
      const match = /^\$[a-z_0-9]*\$/i.exec(text.slice(i));
      if (match) {
        dollarTag = match[0];
        current += dollarTag;
        i += dollarTag.length - 1;
      } else {
        current += char;
      }
    } else if (char === ';') {
      if (current.trim()) out.push(current.trim());
      current = '';
    } else {
      current += char;
    }
  }
  if (current.trim()) out.push(current.trim());
  return out;
}

function redisArg(value: unknown): string {
  const text =
    value === null || value === undefined
      ? ''
      : typeof value === 'object'
        ? JSON.stringify(value)
        : String(value);
  if (/^[\w.:@%+\-/]+$/.test(text)) return text;
  return (
    '"' +
    text
      .replace(/\\/g, '\\\\')
      .replace(/"/g, '\\"')
      .replace(/\r/g, '\\r')
      .replace(/\n/g, '\\n') +
    '"'
  );
}

function redisSteps(object: BackupObject): RestoreStep[] {
  const key = redisArg(object.schema ? `${object.schema}:${object.name}` : object.name);
  const value = object.value;
  const type = (object.redisType ?? 'string').toLowerCase();
  const emit = (command: string, args: string[]): RestoreStep => ({
    kind: 'command',
    target: object.name,
    statement: `${kw(command)} ${[key, ...args].join(' ')}`,
  });
  if (type === 'hash' && value && typeof value === 'object') {
    const args: string[] = [];
    for (const [field, item] of Object.entries(value as Record<string, unknown>)) {
      args.push(redisArg(field), redisArg(item));
    }
    return args.length > 0 ? [emit('hset', args)] : [];
  }
  if ((type === 'list' || type === 'set') && Array.isArray(value)) {
    return value.length > 0 ? [emit(type === 'list' ? 'rpush' : 'sadd', value.map(redisArg))] : [];
  }
  if (type === 'zset' && Array.isArray(value)) {
    const args: string[] = [];
    for (const item of value) {
      if (Array.isArray(item) && item.length >= 2) {
        args.push(redisArg(item[0]), redisArg(item[1]));
      }
    }
    return args.length > 0 ? [emit('zadd', args)] : [];
  }
  return [emit('set', [redisArg(value)])];
}

function snapshotSteps(snapshot: BackupSnapshot, includeDrop: boolean): RestoreStep[] {
  const steps: RestoreStep[] = [];
  for (const object of snapshot.objects) {
    if (snapshot.engine === 'mongodb') {
      const database = object.schema ?? '';
      const command = (operation: string, extra: Record<string, unknown>): RestoreStep => ({
        kind: 'json',
        target: object.name,
        statement: JSON.stringify({ database, collection: object.name, operation, ...extra }),
      });
      if (includeDrop) steps.push(command('drop', {}));
      const documents = object.documents ?? object.rows ?? [];
      if (snapshot.mode !== 'schema-only' && documents.length > 0) {
        steps.push(command('insertMany', { documents }));
      }
      if (snapshot.mode !== 'data-only') {
        for (const index of object.indexes ?? []) {
          steps.push(command('createIndex', { index }));
        }
      }
      continue;
    }
    if (snapshot.engine === 'redis') {
      if (snapshot.mode === 'schema-only') continue;
      steps.push(...redisSteps(object));
      continue;
    }
    const dialect = dialectFor(snapshot.engine);
    const target = dialect.quoteQualified(object.schema ?? '', object.name);
    if (includeDrop) {
      steps.push({
        kind: 'sql',
        target: object.name,
        statement: `${kw('drop table if exists')} ${target};`,
      });
    }
    if (snapshot.mode !== 'data-only') {
      const ddl = createTableStatement(dialect, object);
      if (ddl) steps.push({ kind: 'sql', target: object.name, statement: ddl });
    }
    if (snapshot.mode !== 'schema-only') {
      for (const statement of insertStatements(dialect, object)) {
        steps.push({ kind: 'sql', target: object.name, statement });
      }
    }
  }
  return steps;
}

function parseSnapshot(value: unknown): BackupSnapshot {
  if (!value || typeof value !== 'object') throw new Error('invalid backup snapshot');
  const record = value as Record<string, unknown>;
  if (record.format !== 'flashdb-backup') throw new Error('invalid backup format');
  if (record.version !== 1) throw new Error('unsupported backup version: ' + String(record.version));
  if (!ENGINE_IDS.includes(record.engine as EngineId)) throw new Error('unknown engine in backup');
  if (!Array.isArray(record.objects)) throw new Error('invalid backup objects');
  const mode = record.mode === 'schema-only' || record.mode === 'data-only' ? record.mode : 'full';
  return {
    format: 'flashdb-backup',
    version: 1,
    engine: record.engine as EngineId,
    createdAt: typeof record.createdAt === 'string' ? record.createdAt : '',
    mode,
    objects: record.objects as BackupObject[],
  };
}

function planFromSnapshot(snapshot: BackupSnapshot, options: RestoreOptions, sourceFormat: BackupFormat): RestorePlan {
  const warnings: string[] = [];
  if (options.targetEngine && options.targetEngine !== snapshot.engine) {
    warnings.push('engine mismatch: ' + snapshot.engine + ' vs ' + options.targetEngine);
  }
  if (snapshot.objects.length === 0) warnings.push('empty backup');
  const steps = snapshotSteps(snapshot, true);
  if (steps.some((step) => /\bdrop\b/i.test(step.statement))) warnings.push('destructive drop detected');
  return {
    engine: snapshot.engine,
    sourceFormat,
    objectCount: snapshot.objects.length,
    statementCount: steps.length,
    warnings,
    steps,
  };
}

export interface RestoreOptions {
  format?: BackupFormat;
  targetEngine?: EngineId;
}

function detectFormat(text: string): BackupFormat {
  const trimmed = text.trim();
  if (!trimmed) return 'sql';
  if (trimmed.startsWith('{')) {
    try {
      const first = JSON.parse(trimmed.split('\n')[0]) as Record<string, unknown>;
      if (first.kind === 'header' && first.format === 'flashdb-backup') return 'ndjson';
    } catch {
      // fall through to json validation
    }
    return 'json';
  }
  return 'sql';
}

export function planRestore(text: string, options: RestoreOptions = {}): RestorePlan {
  const source = typeof text === 'string' ? text : '';
  const sourceFormat = options.format ?? detectFormat(source);
  if (sourceFormat === 'sql') {
    const statements = splitSqlStatements(source);
    const warnings: string[] = [];
    if (!source.trim()) warnings.push('empty backup');
    if (statements.some((statement) => /\bdrop\b/i.test(statement))) {
      warnings.push('destructive drop detected');
    }
    const steps: RestoreStep[] = statements.map((statement) => ({ kind: 'sql', statement }));
    return {
      engine: options.targetEngine ?? 'postgres',
      sourceFormat,
      objectCount: 0,
      statementCount: steps.length,
      warnings,
      steps,
    };
  }
  if (sourceFormat === 'json') {
    let parsed: unknown;
    try {
      parsed = JSON.parse(source);
    } catch {
      throw new Error('invalid backup json');
    }
    return planFromSnapshot(parseSnapshot(parsed), options, sourceFormat);
  }
  const lines = source.split('\n').map((line) => line.trim()).filter(Boolean);
  if (lines.length === 0) throw new Error('invalid ndjson backup');
  let header: Record<string, unknown>;
  try {
    header = JSON.parse(lines[0]) as Record<string, unknown>;
  } catch {
    throw new Error('invalid ndjson header');
  }
  if (header.format !== 'flashdb-backup' || header.version !== 1) {
    throw new Error('invalid ndjson backup');
  }
  const objects = lines.slice(1).map((line) => {
    try {
      return JSON.parse(line) as BackupObject;
    } catch {
      throw new Error('invalid ndjson object');
    }
  });
  const snapshot: BackupSnapshot = {
    format: 'flashdb-backup',
    version: 1,
    engine: header.engine as EngineId,
    createdAt: typeof header.createdAt === 'string' ? header.createdAt : '',
    mode: (header.mode as BackupMode) ?? 'full',
    objects,
  };
  if (!ENGINE_IDS.includes(snapshot.engine)) throw new Error('unknown engine in backup');
  return planFromSnapshot(snapshot, options, sourceFormat);
}
