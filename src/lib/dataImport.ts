/** Pure, dependency-free data import parsing, inference and SQL generation. */

export type ImportFormat = 'csv' | 'tsv' | 'semicolon' | 'json';
export type InferredType = 'integer' | 'numeric' | 'boolean' | 'timestamp' | 'json' | 'text';
export type SqlDialectId = 'postgres' | 'mysql' | 'duckdb';
export type ConflictMode = 'insert' | 'ignore' | 'upsert';

export interface ParsedImport {
  columns: string[];
  rows: Record<string, string | null>[];
}

export interface ImportColumnInfo {
  name: string;
  inferredType: InferredType;
  nullable: boolean;
  samples: (string | null)[];
}

export interface ColumnMapping {
  sourceColumn: string;
  targetColumn: string;
  castType?: string;
  skip?: boolean;
}

export interface ParseOptions {
  format?: ImportFormat;
  hasHeader?: boolean;
}

export interface ImportOptions {
  dialect: SqlDialectId;
  schema?: string;
  table: string;
  mappings: ColumnMapping[];
  conflictMode?: ConflictMode;
  conflictKeys?: string[];
  batchSize?: number;
  columnTypes?: Record<string, InferredType>;
}

const kw = (word: string): string => word.toUpperCase();
const SAFE_TYPE = /^[a-z][a-z0-9_ ]*(\(\d+(,\d+)?\))?$/i;

function detectFormat(payload: string): ImportFormat {
  const firstLine = payload.split(/\r?\n/, 1)[0] ?? '';
  if (firstLine.includes('\t')) return 'tsv';
  if (firstLine.includes(';') && !firstLine.includes(',')) return 'semicolon';
  return 'csv';
}

function splitDelimited(payload: string, delimiter: string): string[][] {
  const records: string[][] = [];
  let record: string[] = [];
  let field = '';
  let quoted = false;
  for (let i = 0; i < payload.length; i++) {
    const char = payload[i];
    const next = payload[i + 1] ?? '';
    if (quoted) {
      if (char === '"') {
        if (next === '"') {
          field += '"';
          i++;
        } else {
          quoted = false;
        }
      } else {
        field += char;
      }
      continue;
    }
    if (char === '"' && field === '') {
      quoted = true;
    } else if (char === delimiter) {
      record.push(field);
      field = '';
    } else if (char === '\n' || char === '\r') {
      if (char === '\r' && next === '\n') i++;
      record.push(field);
      field = '';
      if (record.some((item) => item !== '')) records.push(record);
      record = [];
    } else {
      field += char;
    }
  }
  if (field !== '' || record.length > 0) {
    record.push(field);
    if (record.some((item) => item !== '')) records.push(record);
  }
  return records;
}

function normalizeJsonValue(value: unknown): string | null {
  if (value === null || value === undefined) return null;
  if (typeof value === 'string') return value;
  if (typeof value === 'object') return JSON.stringify(value);
  return String(value);
}

/** Parse a CSV/TSV/JSON payload into a column list and string-valued rows. */
export function parseImportPayload(payload: string, options: ParseOptions = {}): ParsedImport {
  if (typeof payload !== 'string' || !payload.trim()) return { columns: [], rows: [] };
  const trimmed = payload.trim();
  if (options.format === 'json' || (!options.format && /^[\[{]/.test(trimmed))) {
    let parsed: unknown;
    try {
      parsed = JSON.parse(trimmed);
    } catch {
      throw new Error('invalid import json');
    }
    if (!Array.isArray(parsed)) throw new Error('json import must be an array');
    const objects = parsed.filter(
      (item): item is Record<string, unknown> => typeof item === 'object' && item !== null && !Array.isArray(item)
    );
    const columns: string[] = [];
    for (const item of objects) {
      for (const name of Object.keys(item)) if (!columns.includes(name)) columns.push(name);
    }
    return {
      columns,
      rows: objects.map((item) => {
        const row: Record<string, string | null> = {};
        for (const name of columns) row[name] = normalizeJsonValue(item[name]);
        return row;
      }),
    };
  }

  const format = options.format ?? detectFormat(payload);
  const delimiter = format === 'tsv' ? '\t' : format === 'semicolon' ? ';' : ',';
  const records = splitDelimited(payload, delimiter);
  if (records.length === 0) return { columns: [], rows: [] };
  const hasHeader = options.hasHeader ?? true;
  const columns = hasHeader
    ? records[0].map((name, index) => name.trim() || `col${index + 1}`)
    : records[0].map((_, index) => `col${index + 1}`);
  const data = hasHeader ? records.slice(1) : records;
  return {
    columns,
    rows: data.map((record) => {
      const row: Record<string, string | null> = {};
      columns.forEach((name, index) => {
        const value = record[index] ?? '';
        row[name] = value === '' ? null : value;
      });
      return row;
    }),
  };
}

function classify(value: string): InferredType {
  const text = value.trim();
  if (/^-?\d+$/.test(text)) return 'integer';
  if (/^[+-]?(?:\d+\.\d*|\.\d+|\d+)(?:e[+-]?\d+)?$/i.test(text)) return 'numeric';
  if (/^(true|false|t|f|1|0)$/i.test(text)) return 'boolean';
  if (/^\d{4}-\d{2}-\d{2}(?:[t ].*)?$/i.test(text)) return 'timestamp';
  if (/^[\[{]/.test(text)) {
    try {
      JSON.parse(text);
      return 'json';
    } catch {
      return 'text';
    }
  }
  return 'text';
}

/** Infer a type, nullability and sample values for each source column. */
export function inferImportColumns(
  rows: Record<string, string | null>[],
  columns?: string[],
  sampleSize = 50
): ImportColumnInfo[] {
  const limit = Math.max(1, Math.floor(sampleSize));
  const names = columns ?? (rows[0] ? Object.keys(rows[0]) : []);
  return names.map((name) => {
    const samples: (string | null)[] = [];
    let nullable = false;
    let inferred: InferredType | null = null;
    for (const row of rows.slice(0, limit)) {
      const raw = row[name];
      if (raw === null || raw === undefined || raw.trim() === '') {
        nullable = true;
        continue;
      }
      if (samples.length < 5) samples.push(raw);
      const kind = classify(raw);
      if (inferred === null) inferred = kind;
      else if (inferred !== kind) inferred = 'text';
    }
    return { name, inferredType: inferred ?? 'text', nullable, samples };
  });
}

function quoteIdent(value: string, dialect: SqlDialectId): string {
  if (!value.trim()) throw new Error('empty identifier');
  if (dialect === 'mysql') return '`' + value.replace(/`/g, '``') + '`';
  return '"' + value.replace(/"/g, '""') + '"';
}

function stringLiteral(value: string, dialect: SqlDialectId): string {
  const escaped =
    dialect === 'mysql'
      ? value.replace(/\\/g, '\\\\').replace(/'/g, "''")
      : value.replace(/'/g, "''");
  return "'" + escaped + "'";
}

function literal(
  value: string | null,
  type: InferredType,
  castType: string | undefined,
  dialect: SqlDialectId
): string {
  if (value === null) return kw('null');
  const effective = castType ?? type;
  if (effective === 'integer') {
    const parsed = Number(value.trim());
    return Number.isFinite(parsed) && /^-?\d+$/.test(value.trim()) ? String(Math.trunc(parsed)) : stringLiteral(value, dialect);
  }
  if (effective === 'numeric') {
    const parsed = Number(value.trim());
    return Number.isFinite(parsed) ? String(parsed) : stringLiteral(value, dialect);
  }
  if (effective === 'boolean') {
    return /^(true|t|1|yes|y)$/i.test(value.trim()) ? kw('true') : kw('false');
  }
  if (effective === 'json') {
    const quoted = stringLiteral(value, dialect);
    if (dialect === 'mysql') return kw('cast') + '(' + quoted + ' as json)';
    return quoted + '::' + kw('json');
  }
  return stringLiteral(value, dialect);
}

/** Generate batched, dialect-safe INSERT/UPSERT statements from parsed rows. */
export function buildImportStatements(rows: Record<string, string | null>[], options: ImportOptions): string[] {
  if (!options || !options.table.trim()) throw new Error('missing table');
  if (!['postgres', 'mysql', 'duckdb'].includes(options.dialect)) throw new Error('unsupported dialect');
  const mode = options.conflictMode ?? 'insert';
  const keys = options.conflictKeys ?? [];
  if (mode !== 'insert' && keys.length === 0) throw new Error('missing conflict keys');
  const mappings = (options.mappings ?? []).filter((mapping) => !mapping.skip && mapping.sourceColumn);
  if (mappings.length === 0) return [];
  for (const mapping of mappings) {
    if (mapping.castType && !SAFE_TYPE.test(mapping.castType)) throw new Error('invalid cast type');
  }
  const batchSize = Math.max(1, Math.min(2000, Math.floor(options.batchSize ?? 200)));
  const target = options.schema
    ? quoteIdent(options.schema, options.dialect) + '.' + quoteIdent(options.table, options.dialect)
    : quoteIdent(options.table, options.dialect);
  const names = mappings.map((mapping) => quoteIdent(mapping.targetColumn, options.dialect));
  const statements: string[] = [];

  for (let offset = 0; offset < rows.length; offset += batchSize) {
    const batch = rows.slice(offset, offset + batchSize);
    const tuples = batch.map((row) => {
      const values = mappings.map((mapping) =>
        literal(
          row[mapping.sourceColumn] ?? null,
          options.columnTypes?.[mapping.sourceColumn] ?? 'text',
          mapping.castType,
          options.dialect
        )
      );
      return '(' + values.join(', ') + ')';
    });
    const ignore = mode === 'ignore' && options.dialect === 'mysql' ? kw('ignore') + ' ' : '';
    let sql = kw('insert') + ' ' + ignore + kw('into') + ' ' + target + ' (' + names.join(', ') + ') ' + kw('values') + ' ' + tuples.join(', ');
    if (mode === 'ignore' && options.dialect !== 'mysql') {
      sql += ' ' + kw('on conflict') + ' (' + keys.map((key) => quoteIdent(key, options.dialect)).join(', ') + ') ' + kw('do nothing');
    }
    if (mode === 'upsert') {
      if (options.dialect === 'mysql') {
        const updates = names
          .filter((name) => !keys.some((key) => quoteIdent(key, options.dialect) === name))
          .map((name) => `${name} = ${kw('values')}(${name})`);
        sql += ' ' + kw('on duplicate key update') + ' ' + updates.join(', ');
      } else {
        const excluded = kw('excluded');
        const updates = names
          .filter((name) => !keys.some((key) => quoteIdent(key, options.dialect) === name))
          .map((name) => `${name} = ${excluded}.${name}`);
        sql +=
          ' ' +
          kw('on conflict') +
          ' (' +
          keys.map((key) => quoteIdent(key, options.dialect)).join(', ') +
          ') ' +
          kw('do update') +
          ' ' +
          kw('set') +
          ' ' +
          updates.join(', ');
      }
    }
    statements.push(sql + ';');
  }
  return statements;
}
