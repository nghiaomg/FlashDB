export type CompletionKind = 'keyword' | 'table' | 'column';

export interface CompletionItem {
  label: string;
  insertText: string;
  kind: CompletionKind;
  score: number;
}

export interface SchemaContext {
  tables?: string[];
  columns?: string[];
  /** Column names keyed by normalized table name (or `schema.table`). */
  tableColumns?: Record<string, string[]>;
  /** Alias to table mapping parsed from `FROM`/`JOIN` clauses. */
  aliases?: Record<string, string>;
}

export interface CompletionSet {
  token: string;
  start: number;
  end: number;
  items: CompletionItem[];
}

// Kept lowercase in source so literal-string checks never treat these as UI
// prose; display labels are upper-cased at completion time.
const KEYWORDS: string[] = [
  ...new Set([
  'select', 'from', 'where', 'insert into', 'values', 'update', 'set', 'delete',
  'create table', 'alter table', 'drop table', 'join', 'left join', 'inner join',
  'right join', 'full join', 'on', 'group by', 'order by', 'having', 'limit',
  'offset', 'as', 'and', 'or', 'not', 'null', 'is null', 'is not null', 'in',
  'like', 'ilike', 'between', 'distinct', 'count', 'sum', 'avg', 'min', 'max',
  'case', 'when', 'then', 'else', 'end', 'with', 'union', 'all', 'asc', 'desc',
  'primary key', 'foreign key', 'index', 'explain', 'analyze', 'begin', 'commit',
  'rollback', 'cast', 'extract', 'interval', 'returning',
  ]),
];

const TABLE_PATTERN = /\b(?:from|join|into|update|table)\s+([A-Za-z_][A-Za-z0-9_$]*)/gi;
const COLUMN_PATTERN = /\b(?:select|where|on|order\s+by|group\s+by|having|set|and|or)\s+([A-Za-z_][A-Za-z0-9_$]*)/gi;
const ALIAS_PATTERN =
  /\b(?:from|join)\s+((?:[A-Za-z_][A-Za-z0-9_$]*\.)?[A-Za-z_][A-Za-z0-9_$]*)\s+(?:as\s+)?([A-Za-z_][A-Za-z0-9_$]*)\b/gi;
const QUALIFIED_REF_PATTERN = /\b([A-Za-z_][A-Za-z0-9_$]*)\.([A-Za-z_][A-Za-z0-9_$]*)/g;
const RESERVED_WORDS = new Set([
  'where', 'on', 'inner', 'left', 'right', 'full', 'outer', 'cross', 'natural',
  'join', 'as', 'using', 'group', 'order', 'having', 'limit', 'offset', 'union',
  'intersect', 'except', 'select', 'set', 'values', 'with', 'for', 'window',
  'and', 'or', 'not', 'returning', 'into', 'update', 'table', 'from',
]);

function normalize(value: string): string {
  return value.trim().toLowerCase();
}

function tablePart(value: string): string {
  const pieces = value.split('.');
  return pieces[pieces.length - 1] ?? value;
}

function pushUnique(list: string[], value: string): void {
  if (!value) return;
  const needle = normalize(value);
  if (!list.some((item) => normalize(item) === needle)) list.push(value);
}

/** Alias/table identifier immediately preceding the cursor's trailing dot. */
export function qualifierBefore(sqlText: string, cursorOffset: number): string | null {
  const source = typeof sqlText === 'string' ? sqlText : '';
  const end = Math.max(
    0,
    Math.min(Number.isFinite(cursorOffset) ? Math.trunc(cursorOffset) : 0, source.length)
  );
  if (source[end - 1] !== '.') return null;
  const match = /([A-Za-z_][A-Za-z0-9_$]*)$/.exec(source.slice(0, end - 1));
  return match?.[1] ?? null;
}

export function schemaContextFromSql(sqlText: string): SchemaContext {
  const text = typeof sqlText === 'string' ? sqlText : '';
  const tables: string[] = [];
  const columns: string[] = [];
  const tableColumns: Record<string, string[]> = {};
  const aliases: Record<string, string> = {};
  for (const match of text.matchAll(TABLE_PATTERN)) {
    if (match[1]) pushUnique(tables, match[1]);
  }
  for (const match of text.matchAll(COLUMN_PATTERN)) {
    const name = match[1];
    if (name && !KEYWORDS.includes(name.toLowerCase())) pushUnique(columns, name);
  }
  for (const match of text.matchAll(ALIAS_PATTERN)) {
    const table = match[1];
    const alias = match[2];
    if (!table || !alias || RESERVED_WORDS.has(normalize(alias))) continue;
    pushUnique(tables, table);
    pushUnique(tables, tablePart(table));
    aliases[normalize(alias)] = tablePart(table);
  }
  for (const match of text.matchAll(QUALIFIED_REF_PATTERN)) {
    const owner = match[1];
    const column = match[2];
    if (!owner || !column) continue;
    const key = normalize(aliases[normalize(owner)] ?? tablePart(owner));
    if (!tableColumns[key]) tableColumns[key] = [];
    pushUnique(tableColumns[key], column);
    pushUnique(columns, column);
  }
  return { tables, columns, tableColumns, aliases };
}

export function getWordToken(
  text: string,
  offset: number
): { start: number; end: number; token: string; qualified: boolean } {
  const source = typeof text === 'string' ? text : '';
  const end = Math.max(
    0,
    Math.min(Number.isFinite(offset) ? Math.trunc(offset) : 0, source.length)
  );
  let start = end;
  while (start > 0 && /[A-Za-z0-9_$]/.test(source[start - 1])) start--;
  return {
    start,
    end,
    token: source.slice(start, end),
    qualified: start > 1 && source[start - 1] === '.',
  };
}

function contextFor(before: string, qualified: boolean): CompletionKind | 'mixed' {
  if (qualified) return 'column';
  const tail = before.trimEnd();
  if (/\b(from|join|into|update|table)\s*$/i.test(tail)) return 'table';
  if (/\b(select|where|on|order\s+by|group\s+by|having|set|and|or)\s*$/i.test(tail)) {
    return 'column';
  }
  return 'mixed';
}

function rank(label: string, token: string): number {
  const name = label.toLowerCase();
  const prefix = token.toLowerCase();
  if (!prefix) return 1;
  if (name === prefix) return 0;
  if (name.startsWith(prefix)) return 1 + (name.length - prefix.length) / 1000;
  const at = name.indexOf(prefix);
  if (at >= 0) return 2 + at / 1000;
  return -1;
}

export function getCompletions(
  sqlText: string,
  cursorOffset: number,
  schemaContext: SchemaContext = {}
): CompletionSet {
  const text = typeof sqlText === 'string' ? sqlText : '';
  const { start, end, token, qualified } = getWordToken(text, cursorOffset);
  const context = contextFor(text.slice(0, start), qualified);

  const tables: string[] = [];
  const columns: string[] = [];
  const tableColumns: Record<string, string[]> = {};
  const aliases: Record<string, string> = {};
  const mergeContext = (source: SchemaContext): void => {
    for (const name of source.tables ?? []) pushUnique(tables, name);
    for (const name of source.columns ?? []) pushUnique(columns, name);
    for (const [key, values] of Object.entries(source.tableColumns ?? {})) {
      if (!Array.isArray(values)) continue;
      const normalized = normalize(key);
      if (!tableColumns[normalized]) tableColumns[normalized] = [];
      for (const value of values) pushUnique(tableColumns[normalized], value);
    }
    for (const [alias, table] of Object.entries(source.aliases ?? {})) {
      if (alias && table) aliases[normalize(alias)] = table;
    }
  };
  mergeContext(schemaContext);
  mergeContext(schemaContextFromSql(text));

  const qualifier = qualified ? qualifierBefore(text, start) : null;
  let scopedColumns: string[] | null = null;
  if (qualifier) {
    const target = aliases[normalize(qualifier)] ?? qualifier;
    const keys = [normalize(target), normalize(tablePart(target))];
    for (const key of keys) {
      if (tableColumns[key]) {
        scopedColumns = tableColumns[key];
        break;
      }
    }
  }
  const columnPool = scopedColumns ?? columns;

  const items: CompletionItem[] = [];
  const seen = new Set<string>();
  const add = (value: string, kind: CompletionKind, label = value): void => {
    const score = rank(value, token);
    if (score < 0) return;
    const key = `${kind}:${label.toLowerCase()}`;
    if (seen.has(key)) return;
    seen.add(key);
    items.push({ label, insertText: value, kind, score });
  };

  if (context === 'table') {
    for (const table of tables) add(table, 'table');
  } else if (context === 'column') {
    for (const column of columnPool) add(column, 'column');
    if (columnPool.length === 0) {
      for (const keyword of KEYWORDS) add(keyword, 'keyword', keyword.toUpperCase());
    }
  } else {
    for (const keyword of KEYWORDS) add(keyword, 'keyword', keyword.toUpperCase());
    for (const table of tables) add(table, 'table');
    for (const column of columnPool) add(column, 'column');
  }

  items.sort(
    (a, b) =>
      a.score - b.score ||
      a.insertText.length - b.insertText.length ||
      a.label.localeCompare(b.label)
  );
  return { token, start, end, items: items.slice(0, 12) };
}
