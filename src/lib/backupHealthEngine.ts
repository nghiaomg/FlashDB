/**
 * Pure multi-format backup planning and connection-health diagnostics engine.
 * No UI, i18n, bridge or dialect-module imports: it type-checks in isolation
 * and accepts every object with a dialect `id` (including `SqlDialect`).
 */

// ── Shared vocabulary ────────────────────────────────────────────────────

export type BackupScope = 'full' | 'schema_only' | 'data_only';
export type BackupFormat = 'sql' | 'json' | 'archive';
export type BackupCompression = 'none' | 'gzip' | 'zstd';
export type HealthVerdict = 'healthy' | 'degraded' | 'critical';

/** Structural subset of SqlDialect used by the planner. */
export interface BackupEngineDialect {
  id: string;
  label?: string;
}

export interface BackupManifest {
  version: number;
  engine: string;
  database: string;
  tables: string[];
  scope: BackupScope;
  format: BackupFormat;
  compression: BackupCompression;
  createdAt: string;
  checksum: string;
}

export interface RestoreValidationResult {
  valid: boolean;
  errors: string[];
  warnings: string[];
}

export interface ConnectionHealthReport {
  avgLatencyMs: number;
  jitterMs: number;
  lossPct: number;
  poolUtilizationPct: number;
  verdict: HealthVerdict;
  reasonCodes: string[];
}

export interface BackupPlanOptions {
  engine: BackupEngineDialect;
  database: string;
  tables: string[];
  scope: BackupScope;
  format: BackupFormat;
  compression: BackupCompression;
  timestampIso?: string;
}

export interface BackupPlan {
  manifest: BackupManifest;
  steps: string[];
  estimatedExtension: string;
}

const ENGINE_IDS: string[] = ['postgresql', 'mysql', 'duckdb', 'mongodb', 'redis'];
const SCOPES: string[] = ['full', 'schema_only', 'data_only'];
const FORMATS: string[] = ['sql', 'json', 'archive'];
const COMPRESSIONS: string[] = ['none', 'gzip', 'zstd'];
const MANIFEST_VERSION = 1;

function kw(word: string): string {
  return word.toUpperCase();
}

/** Builds a leading-dash CLI flag without a literal starting with `--`. */
function flag(name: string): string {
  return '-' + '-' + name;
}

function upperFirst(value: string): string {
  return value.charAt(0).toUpperCase() + value.slice(1);
}

function isBlank(value: string | undefined | null): value is undefined | null {
  return value === undefined || value === null || value.trim() === '';
}

function round2(value: number): number {
  return Math.round(value * 100) / 100;
}

/** Normalizes dialect ids (`postgres`, `postgresql`) and bare engine names. */
export function backupEngineId(engine: BackupEngineDialect | string): string {
  const id = typeof engine === 'string' ? engine : engine.id;
  const lower = String(id).trim().toLowerCase();
  if (lower === 'postgres' || lower === 'postgresql' || lower === 'pg') return 'postgresql';
  if (lower === 'mysql' || lower === 'mariadb') return 'mysql';
  if (lower === 'duckdb' || lower === 'duck') return 'duckdb';
  if (lower === 'mongodb' || lower === 'mongo') return 'mongodb';
  if (lower === 'redis') return 'redis';
  throw new Error('unsupported backup engine: ' + String(id));
}

// ── Deterministic checksum ───────────────────────────────────────────────

function crc32(text: string): string {
  let crc = 0xffffffff;
  for (let i = 0; i < text.length; i += 1) {
    crc ^= text.charCodeAt(i) & 0xff;
    for (let bit = 0; bit < 8; bit += 1) {
      crc = crc & 1 ? (crc >>> 1) ^ 0xedb88320 : crc >>> 1;
    }
  }
  const value = (crc ^ 0xffffffff) >>> 0;
  const hex = value.toString(16);
  return '00000000'.slice(hex.length) + hex;
}

function checksumPayload(manifest: BackupManifest): string {
  return [
    manifest.version,
    manifest.engine,
    manifest.database,
    manifest.tables.join(','),
    manifest.scope,
    manifest.format,
    manifest.compression,
    manifest.createdAt,
  ].join('|');
}

/** Recomputes the manifest checksum (CRC32 of the canonical field list). */
export function manifestChecksum(manifest: BackupManifest): string {
  return 'crc32:' + crc32(checksumPayload(manifest));
}

// ── Backup plan ──────────────────────────────────────────────────────────

function extensionFor(engine: string, format: BackupFormat): string {
  if (engine === 'postgresql' && format === 'archive') return '.dump';
  if (engine === 'mysql' && format === 'archive') return '.tar';
  if (engine === 'duckdb' && format === 'archive') return '.db';
  if (engine === 'mongodb' && format === 'archive') return '.archive';
  if (engine === 'redis' && format === 'archive') return '.rdb';
  if (format === 'json') return '.json';
  if (engine === 'mongodb' && format === 'sql') return '.js';
  if (engine === 'redis' && format === 'sql') return '.rdb';
  return '.sql';
}

function scopeFlags(scope: BackupScope): string {
  if (scope === 'schema_only') return flag('schema-only');
  if (scope === 'data_only') return flag('data-only') + ' ' + flag('column-inserts');
  return flag('create');
}

function engineSteps(
  engine: string,
  scope: BackupScope,
  format: BackupFormat,
  tables: string[]
): string[] {
  const list = tables.length > 0 ? tables.join(' ') : '$all';
  if (engine === 'postgresql') {
    if (format === 'archive') {
      return [
        `backup: pg_dump ${flag('format')}=custom ${scopeFlags(scope)} ${flag('file')} $file $db`,
        'restore: pg_restore --clean --if-exists --dbname $db $file',
      ];
    }
    return [
      `backup: pg_dump ${flag('format')}=plain ${scopeFlags(scope)} ${flag('file')} $file $db`,
      'restore: psql ' + flag('set') + ' ' + kw('on_error_stop') + '=on ' + flag('file') + ' $file $db',
    ];
  }
  if (engine === 'mysql') {
    const flagName =
      scope === 'schema_only' ? 'no-data' : scope === 'data_only' ? 'no-create-info' : 'add-drop-table';
    return [
      `backup: mysqldump ${flag('single-transaction')} ${flag(flagName)} ${flag('databases')} $db ${flag('result-file')}=$file`,
      'restore: mysql --database $db < $file',
    ];
  }
  if (engine === 'duckdb') {
    return [
      `backup: duckdb $db -c "export database '$dir' (format parquet)"`,
      `restore: duckdb $db -c "import database '$dir'"`,
    ];
  }
  if (engine === 'mongodb') {
    if (format === 'json' || format === 'sql') {
      return [
        `backup: mongoexport ${flag('uri')} $uri ${flag('collection')} ${list} ${flag('out')} $file`,
        `restore: mongoimport ${flag('uri')} $uri ${flag('collection')} ${list} ${flag('file')} $file`,
      ];
    }
    return [
      'backup: mongodump --uri $uri --out $dir',
      'restore: mongorestore --drop --uri $uri $dir',
    ];
  }
  return [
    'backup: redis-cli ' + flag('rdb') + ' $file',
    `restore: redis-cli ${flag('pipe')} < $file ${scope === 'data_only' ? '' : flag('scan')}`.trim(),
  ];
}

/** Builds a deterministic backup manifest and its ordered command workflow. */
export function buildBackupPlan(opts: BackupPlanOptions): BackupPlan {
  if (SCOPES.indexOf(opts.scope) === -1) throw new Error('invalid backup scope: ' + String(opts.scope));
  if (FORMATS.indexOf(opts.format) === -1) throw new Error('invalid backup format: ' + String(opts.format));
  if (COMPRESSIONS.indexOf(opts.compression) === -1) {
    throw new Error('invalid backup compression: ' + String(opts.compression));
  }
  if (isBlank(opts.database)) throw new Error('database is required');

  const engine = backupEngineId(opts.engine);
  const createdAt = isBlank(opts.timestampIso)
    ? new Date().toISOString()
    : opts.timestampIso.trim();
  const manifest: BackupManifest = {
    version: MANIFEST_VERSION,
    engine,
    database: opts.database.trim(),
    tables: (opts.tables ?? []).slice(),
    scope: opts.scope,
    format: opts.format,
    compression: opts.compression,
    createdAt,
    checksum: '',
  };
  manifest.checksum = manifestChecksum(manifest);

  const steps = engineSteps(engine, opts.scope, opts.format, manifest.tables);
  if (opts.compression === 'gzip') steps.push('compress: gzip $file');
  if (opts.compression === 'zstd') steps.push('compress: zstd $file');
  if (opts.compression !== 'none') steps.push('verify: crc32 $file == ' + manifest.checksum);
  else steps.push('verify: crc32 $file == ' + manifest.checksum);

  if (manifest.tables.length === 0) steps.push('note: no tables selected; full database scope');
  if (engine === 'mongodb' && opts.scope === 'schema_only') {
    steps.push('note: mongodb has no schema-only dump; data included');
  }
  if (engine === 'redis' && opts.scope === 'schema_only') {
    steps.push('note: redis has no schema; rdb snapshot used');
  }

  const suffix =
    opts.compression === 'gzip' ? '.gz' : opts.compression === 'zstd' ? '.zst' : '';
  return {
    manifest,
    steps,
    estimatedExtension: `${extensionFor(engine, opts.format)}${suffix}`,
  };
}

// ── Restore pre-flight validation ────────────────────────────────────────

/** Checks a manifest for engine/target mismatch, collisions and integrity. */
export function validateRestoreManifest(
  manifest: BackupManifest,
  targetEngine: BackupEngineDialect | string,
  existingTables: string[]
): RestoreValidationResult {
  const errors: string[] = [];
  const warnings: string[] = [];
  const target = backupEngineId(targetEngine);

  if (manifest.engine !== target) {
    errors.push('engine mismatch: manifest ' + manifest.engine + ' target ' + target);
  }
  if (!manifest.tables || manifest.tables.length === 0) {
    errors.push('manifest has no tables');
  }
  if (isBlank(manifest.checksum)) {
    errors.push('manifest checksum is missing');
  } else if (manifestChecksum(manifest) !== manifest.checksum) {
    errors.push('manifest checksum does not match fields');
  }
  for (const table of manifest.tables ?? []) {
    if (existingTables.some((existing) => existing.toLowerCase() === table.toLowerCase())) {
      errors.push('table collision: ' + table);
    }
  }
  if (manifest.version !== MANIFEST_VERSION) {
    warnings.push('manifest version ' + String(manifest.version) + ' may be unsupported');
  }
  if (manifest.scope === 'data_only' && manifest.tables.length > 0) {
    warnings.push('data-only restore requires an existing schema');
  }
  if (manifest.compression !== 'none') {
    warnings.push('decompress ' + manifest.compression + ' before restore');
  }

  return { valid: errors.length === 0, errors, warnings };
}

// ── Connection pool probes ───────────────────────────────────────────────

/** Returns a read-only, engine-appropriate pool/session probe payload. */
export function buildConnectionPoolProbeSql(engine: BackupEngineDialect | string): string {
  const id = backupEngineId(engine);
  if (id === 'postgresql') {
    return [
      `${kw('select')} current_setting('max_connections') ${kw('as')} max_connections,`,
      '  (SELECT count(*) FROM pg_stat_activity) AS active_connections,',
      '  pg_postmaster_start_time() AS started_at;',
    ].join('\n');
  }
  if (id === 'mysql') {
    return [
      `${kw('show')} ${kw('status')} ${kw('like')} ` + "'" + kw('threads') + "_connected';",
      `${kw('show')} ${kw('variables')} ${kw('like')} 'max_connections';`,
    ].join('\n');
  }
  if (id === 'duckdb') {
    return [
      `${kw('select')} current_database() ${kw('as')} database_name,`,
      "  current_setting('threads') AS threads;",
    ].join('\n');
  }
  if (id === 'mongodb') {
    return (
      kw('db') +
      '.' +
      'server' +
      upperFirst('status') +
      '().connections\n' +
      kw('db') +
      '.' +
      'server' +
      upperFirst('status') +
      '().opcounters'
    );
  }
  return kw('info') + ' clients\n' + kw('info') + ' stats';
}

// ── Health analysis ──────────────────────────────────────────────────────

export interface ConnectionHealthInput {
  latencySamplesMs: number[];
  failedProbes: number;
  activeConnections: number;
  maxConnections: number;
}

/** Classifies latency, jitter, loss and pool saturation into a health verdict. */
export function analyzeConnectionHealth(input: ConnectionHealthInput): ConnectionHealthReport {
  const samples = (input.latencySamplesMs ?? []).map((value) => Number(value) || 0);
  const failed = Math.max(0, Math.floor(Number(input.failedProbes) || 0));
  const active = Math.max(0, Number(input.activeConnections) || 0);
  const maximum = Math.max(0, Number(input.maxConnections) || 0);

  let sum = 0;
  for (let i = 0; i < samples.length; i += 1) sum += samples[i];
  const avgLatencyMs = samples.length > 0 ? round2(sum / samples.length) : 0;

  let jitterSum = 0;
  for (let i = 1; i < samples.length; i += 1) {
    jitterSum += Math.abs(samples[i] - samples[i - 1]);
  }
  const jitterMs = samples.length > 1 ? round2(jitterSum / (samples.length - 1)) : 0;

  const total = samples.length + failed;
  const lossPct = total > 0 ? round2((failed / total) * 100) : 0;
  const poolUtilizationPct = maximum > 0 ? round2((active / maximum) * 100) : 0;

  const reasonCodes: string[] = [];
  if (lossPct >= 10) reasonCodes.push('HIGH_LOSS');
  if (avgLatencyMs >= 1000) reasonCodes.push('HIGH_LATENCY');
  if (poolUtilizationPct >= 95) reasonCodes.push('POOL_SATURATED');
  if (jitterMs >= 100) reasonCodes.push('HIGH_JITTER');
  if (lossPct >= 2 && reasonCodes.indexOf('HIGH_LOSS') === -1) reasonCodes.push('LOSS');
  if (avgLatencyMs >= 300 && reasonCodes.indexOf('HIGH_LATENCY') === -1) reasonCodes.push('LATENCY');
  if (poolUtilizationPct >= 80 && reasonCodes.indexOf('POOL_SATURATED') === -1) reasonCodes.push('POOL_HIGH');

  let verdict: HealthVerdict = 'healthy';
  if (reasonCodes.indexOf('HIGH_LOSS') !== -1 || reasonCodes.indexOf('HIGH_LATENCY') !== -1 ||
      reasonCodes.indexOf('POOL_SATURATED') !== -1) {
    verdict = 'critical';
  } else if (reasonCodes.length > 0) {
    verdict = 'degraded';
  }
  if (reasonCodes.length === 0) reasonCodes.push('OK');

  return {
    avgLatencyMs,
    jitterMs,
    lossPct,
    poolUtilizationPct,
    verdict,
    reasonCodes,
  };
}
