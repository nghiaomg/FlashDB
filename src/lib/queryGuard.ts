/** Pure SQL formatting, parameter binding and safe-mode inspection. */

export interface SqlDialectLike {
  id?: string;
  stringLiteral?: (value: string) => string;
  quoteIdent?: (name: string) => string;
}

export interface SafetyReport {
  safe: boolean;
  requiresConfirmation: boolean;
  riskLevel: 'none' | 'warn' | 'critical';
  reasons: string[];
}

const KEYWORDS = new Set([
  'select', 'from', 'where', 'group', 'order', 'by', 'having', 'join', 'inner',
  'left', 'right', 'full', 'outer', 'cross', 'on', 'as', 'and', 'or', 'not',
  'null', 'insert', 'into', 'values', 'update', 'set', 'delete', 'create',
  'table', 'alter', 'drop', 'truncate', 'limit', 'offset', 'asc', 'desc', 'in',
  'is', 'like', 'between', 'union', 'all', 'case', 'when', 'then', 'else',
  'end', 'with', 'returning', 'distinct', 'count', 'sum', 'avg', 'min', 'max',
]);

const CLAUSES = new Set([
  'select', 'from', 'where', 'group', 'order', 'having', 'join', 'inner',
  'left', 'right', 'full', 'cross', 'on', 'limit', 'offset', 'union', 'set',
  'values', 'returning', 'window',
]);

interface Token {
  kind: 'word' | 'string' | 'quoted' | 'comment' | 'punct' | 'space';
  text: string;
}

function tokenize(sql: string): Token[] {
  const out: Token[] = [];
  let buffer = '';
  let bufferKind: Token['kind'] = 'space';
  const flush = (): void => {
    if (buffer) out.push({ kind: bufferKind, text: buffer });
    buffer = '';
    bufferKind = 'space';
  };
  const push = (kind: Token['kind'], text: string): void => {
    flush();
    out.push({ kind, text });
  };
  for (let i = 0; i < sql.length; i++) {
    const char = sql[i];
    const next = sql[i + 1] ?? '';
    if (char === "'") {
      let text = char;
      i++;
      while (i < sql.length) {
        const c = sql[i];
        text += c;
        if (c === "'" && sql[i + 1] === "'") {
          text += "'";
          i += 2;
          continue;
        }
        i++;
        if (c === "'") break;
      }
      i--;
      push('string', text);
    } else if (char === '"' || char === '`') {
      let text = char;
      i++;
      while (i < sql.length) {
        const c = sql[i];
        text += c;
        if (c === char && sql[i + 1] === char) {
          text += char;
          i += 2;
          continue;
        }
        i++;
        if (c === char) break;
      }
      i--;
      push('quoted', text);
    } else if (char === '-' && next === '-') {
      let text = char + next;
      i += 2;
      while (i < sql.length && sql[i] !== '\n') {
        text += sql[i];
        i++;
      }
      push('comment', text);
    } else if (char === '/' && next === '*') {
      let text = char + next;
      i += 2;
      while (i < sql.length && !(sql[i] === '*' && sql[i + 1] === '/')) {
        text += sql[i];
        i++;
      }
      if (i < sql.length) text += '*/';
      i++;
      push('comment', text);
    } else if (/\s/.test(char)) {
      if (bufferKind === 'word') flush();
      buffer += char;
      bufferKind = 'space';
    } else if (/[A-Za-z0-9_]/.test(char)) {
      if (bufferKind !== 'word') flush();
      buffer += char;
      bufferKind = 'word';
    } else {
      push('punct', char);
    }
  }
  flush();
  return out;
}

/** Deterministic keyword uppercasing and clause indentation. */
export function formatSql(sql: string, _dialect?: SqlDialectLike): string {
  if (typeof sql !== 'string' || !sql.trim()) return '';
  const tokens = tokenize(sql);
  const out: string[] = [];
  let depth = 0;
  let first = true;
  for (const token of tokens) {
    if (token.kind === 'space') {
      if (out.length > 0 && !/\s$/.test(out[out.length - 1])) out.push(' ');
      continue;
    }
    if (token.kind === 'comment') {
      out.push(token.text);
      continue;
    }
    if (token.kind === 'word') {
      const lower = token.text.toLowerCase();
      const value = KEYWORDS.has(lower) ? lower.toUpperCase() : token.text;
      if (!first && depth === 0 && CLAUSES.has(lower)) {
        while (out.length > 0 && /\s$/.test(out[out.length - 1])) out.pop();
        out.push('\n' + value);
      } else {
        out.push(value);
      }
      first = false;
      continue;
    }
    if (token.text === '(') depth++;
    if (token.text === ')') depth = Math.max(0, depth - 1);
    out.push(token.text);
    if (token.text === ',') out.push(' ');
    first = false;
  }
  return out
    .join('')
    .split('\n')
    .map((line) => line.trim())
    .filter(Boolean)
    .join('\n');
}

function scrubForScanning(sql: string): string {
  return tokenize(sql)
    .map((token) => (token.kind === 'comment' ? ' ' : token.kind === 'string' ? "''" : token.text))
    .join('');
}

/** Extract unique `:name` and `{{name}}` placeholders in first-seen order. */
export function extractQueryParams(sql: string): string[] {
  if (typeof sql !== 'string' || !sql) return [];
  const tokens = tokenize(sql);
  const found: string[] = [];
  for (let i = 0; i < tokens.length; i++) {
    const token = tokens[i];
    if (token.kind !== 'punct' || token.text !== ':') continue;
    const prev = tokens[i - 1];
    if (prev?.kind === 'punct' && prev.text === ':') continue;
    const next = tokens[i + 1];
    if (next?.kind === 'word') {
      if (!found.includes(next.text)) found.push(next.text);
    }
  }
  const brace = /\{\{\s*([A-Za-z_][A-Za-z0-9_]*)\s*\}\}/g;
  const literalFree = scrubForScanning(sql);
  let match: RegExpExecArray | null;
  while ((match = brace.exec(literalFree)) !== null) {
    if (!found.includes(match[1])) found.push(match[1]);
  }
  return found;
}

function sqlLiteral(value: unknown, dialect?: SqlDialectLike): string {
  if (value === null || value === undefined) return 'NULL';
  if (typeof value === 'number') return Number.isFinite(value) ? String(value) : 'NULL';
  if (typeof value === 'boolean') return value ? 'TRUE' : 'FALSE';
  if (value instanceof Date) value = value.toISOString();
  const text = typeof value === 'object' ? JSON.stringify(value) : String(value);
  if (dialect?.stringLiteral) return dialect.stringLiteral(text);
  const escaped = dialect?.id === 'mysql' ? text.replace(/\\/g, '\\\\').replace(/'/g, "''") : text.replace(/'/g, "''");
  return "'" + escaped + "'";
}

/** Bind extracted placeholders using an injection-safe literal encoder. */
export function bindQueryParams(sql: string, values: Record<string, unknown>, dialect?: SqlDialectLike): string {
  if (typeof sql !== 'string' || !sql) return '';
  const tokens = tokenize(sql);
  const out: string[] = [];
  for (let i = 0; i < tokens.length; i++) {
    const token = tokens[i];
    if (token.kind === 'punct' && token.text === ':') {
      const prev = tokens[i - 1];
      const next = tokens[i + 1];
      if (!(prev?.kind === 'punct' && prev.text === ':') && next?.kind === 'word') {
        const name = next.text;
        if (!(name in values)) throw new Error('missing query parameter: ' + name);
        out.push(sqlLiteral(values[name], dialect));
        i++;
        continue;
      }
    }
    out.push(token.text);
  }
  return out
    .join('')
    .replace(/\{\{\s*([A-Za-z_][A-Za-z0-9_]*)\s*\}\}/g, (match, name: string) => {
      if (!(name in values)) throw new Error('missing query parameter: ' + name);
      return sqlLiteral(values[name], dialect);
    });
}

/** Detect destructive statements outside comments and string literals. */
export function inspectQuerySafety(sql: string, isProduction: boolean): SafetyReport {
  const text = typeof sql === 'string' ? sql : '';
  const clean = scrubForScanning(text);
  const words = (clean.match(/[A-Za-z_][A-Za-z0-9_]*/g) ?? []).map((word) => word.toUpperCase());
  const reasons: string[] = [];
  if (words.includes('DROP')) reasons.push('drop statement');
  if (words.includes('TRUNCATE')) reasons.push('truncate statement');
  if (words.includes('FLUSHALL') || words.includes('FLUSHDB')) reasons.push('flush statement');
  if (words.includes('ALTER') && words.includes('DROP')) reasons.push('alter drop');
  for (const mutation of ['DELETE', 'UPDATE']) {
    const index = words.indexOf(mutation);
    if (index >= 0 && !words.slice(index).includes('WHERE')) {
      reasons.push(mutation.toLowerCase() + ' without where');
    }
  }
  const uniqueReasons = reasons.filter((reason, index) => reasons.indexOf(reason) === index);
  const critical = uniqueReasons.some((reason) => !reason.includes('without where')) ||
    (isProduction && uniqueReasons.length > 0);
  const riskLevel: SafetyReport['riskLevel'] =
    uniqueReasons.length === 0 ? 'none' : critical ? 'critical' : 'warn';
  return {
    safe: riskLevel === 'none',
    requiresConfirmation: riskLevel !== 'none',
    riskLevel,
    reasons: uniqueReasons,
  };
}
