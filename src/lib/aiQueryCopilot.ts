/**
 * Pure, privacy-safe copilot helpers. Schema context carries metadata only —
 * no row values, samples, or PII ever enter a prompt.
 */
export interface CopilotColumn {
  name: string;
  dataType: string;
  isPrimaryKey?: boolean;
  references?: string;
}

export interface CopilotTable {
  schema?: string;
  name: string;
  columns: CopilotColumn[];
}

/** Structural subset of the renderer `SqlDialect` used by this module. */
export interface SqlDialect {
  id: string;
  label: string;
  kind: string;
  quoteIdent?: (name: string) => string;
}

export type CopilotMode = 'generate' | 'optimize' | 'fix';

export interface CopilotPromptOptions {
  dialect: SqlDialect;
  schemaSummary: string;
  userPrompt?: string;
  currentQuery?: string;
  errorMessage?: string;
  explainSummary?: string;
}

export interface CopilotPrompt {
  systemPrompt: string;
  userMessage: string;
}

export interface CopilotExtraction {
  query: string;
  explanation: string;
  isDestructive: boolean;
}

const DEFAULT_MAX_TABLES = 20;

function cleanName(value: string): string {
  return value.replace(/[\r\n]/g, ' ').trim();
}

function quote(name: string): string {
  return name.includes(' ') || name.includes('-') ? `"${name.replace(/"/g, '""')}"` : name;
}

/** Compact DDL-like context: table/column names, types, keys, and references. */
export function serializeSchemaForCopilot(
  tables: readonly CopilotTable[],
  maxTables: number = DEFAULT_MAX_TABLES
): string {
  if (!Array.isArray(tables)) return '';
  const limit = Number.isFinite(maxTables) ? Math.max(0, Math.floor(maxTables)) : DEFAULT_MAX_TABLES;
  const lines: string[] = [];
  for (const table of tables.slice(0, limit)) {
    if (!table || typeof table.name !== 'string') continue;
    const schema = typeof table.schema === 'string' ? cleanName(table.schema) : '';
    const name = cleanName(table.name);
    if (!name) continue;
    const columns = Array.isArray(table.columns) ? table.columns : [];
    const parts: string[] = [];
    for (const column of columns) {
      if (!column || typeof column.name !== 'string') continue;
      const dataType = typeof column.dataType === 'string' ? cleanName(column.dataType) : 'text';
      let part = `${cleanName(column.name)} ${dataType}`;
      if (column.isPrimaryKey === true) part += ' PK';
      if (typeof column.references === 'string' && column.references.trim()) {
        part += ` ref ${cleanName(column.references)}`;
      }
      parts.push(part);
    }
    lines.push(`${schema ? schema + '.' : ''}${name} (${parts.join(', ')})`);
  }
  if (tables.length > limit) lines.push(`... +${tables.length - limit}`);
  return lines.join('\n');
}

export function buildCopilotPrompt(mode: CopilotMode, opts: CopilotPromptOptions): CopilotPrompt {
  const target = opts.dialect.label || opts.dialect.id;
  const systemPrompt = [
    'you are a query assistant for',
    target,
    '- return one fenced code block with executable query text and a short technical note',
    '- use only the schema names supplied in context',
    '- never include row values or secrets in the answer',
  ].join(' ');
  const parts = [`mode: ${mode}`, `dialect: ${opts.dialect.id}`, `schema:\n${opts.schemaSummary || '-'}`];
  if (opts.userPrompt) parts.push(`intent: ${opts.userPrompt}`);
  if (opts.currentQuery) parts.push(`query:\n${opts.currentQuery}`);
  if (opts.errorMessage) parts.push(`error: ${opts.errorMessage}`);
  if (opts.explainSummary) parts.push(`explain: ${opts.explainSummary}`);
  return { systemPrompt, userMessage: parts.join('\n') };
}

function destructive(query: string): boolean {
  const text = query.toLowerCase();
  if (/\bdrop\b|\btruncate\b|dropdatabase/.test(text)) return true;
  const deleteMatch = /\bdelete\b/.test(text);
  return deleteMatch && !/\bwhere\b/.test(text);
}

/** Extract the first fenced query block and flag destructive operations. */
export function extractCopilotCodeBlock(
  rawResponse: string,
  _dialect: SqlDialect
): CopilotExtraction {
  const raw = typeof rawResponse === 'string' ? rawResponse : '';
  const fenced = /```(?:sql|json|bash|redis|javascript|ts)?\s*\n([\s\S]*?)```/i.exec(raw);
  const query = (fenced ? fenced[1] : raw).trim();
  const explanation = (fenced ? (raw.slice(0, fenced.index) + raw.slice(fenced.index + fenced[0].length)) : '')
    .trim();
  return { query, explanation, isDestructive: destructive(query) };
}

/** Deterministic offline fallback when no LLM endpoint is configured. */
export function generateOfflineHeuristicQuery(
  dialect: SqlDialect,
  schemaSummary: string,
  intentKeywords: string
): string {
  const intent = intentKeywords.toLowerCase();
  const lines = schemaSummary.split('\n');
  const names = lines
    .map((line) => /^\s*(?:[\w-]+\.)?([\w-]+)\s*\(/.exec(line)?.[1] ?? '')
    .filter((name) => name.length > 0);
  const table = names.find((name) => intent.includes(name.toLowerCase())) ?? names[0] ?? 'data';
  const target = quote(table);
  if (dialect.kind === 'document') {
    return JSON.stringify({ collection: table, operation: 'find', filter: {}, limit: 10 }, null, 2);
  }
  if (dialect.kind === 'keyvalue') {
    return `SCAN 0 MATCH ${target}:* COUNT 100`;
  }
  if (/\bcount\b|\bhow many\b/.test(intent)) {
    return `SELECT COUNT(*) FROM ${target};`;
  }
  return `SELECT * FROM ${target} LIMIT 10;`;
}
