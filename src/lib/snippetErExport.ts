/** Pure snippet/template, LCS line diff, and ER schema export helpers. */
export interface QuerySnippet {
  id: string;
  title: string;
  dialect: string;
  tags: string[];
  body: string;
}

export interface DiffLine {
  kind: 'same' | 'add' | 'remove';
  line: string;
  oldLineNo?: number;
  newLineNo?: number;
}

export interface ErColumnDef {
  name: string;
  dataType: string;
  isPrimaryKey?: boolean;
  isForeignKey?: boolean;
  nullable?: boolean;
}

export interface ErTableDef {
  name: string;
  columns: ErColumnDef[];
}

export interface ErRelationDef {
  fromTable: string;
  fromColumn: string;
  toTable: string;
  toColumn: string;
  cardinality?: '1:1' | '1:N' | 'N:M';
}

export interface TextDiff {
  lines: DiffLine[];
  addedCount: number;
  removedCount: number;
}

function safeText(value: unknown): string {
  return typeof value === 'string' ? value.trim() : '';
}

function safeLines(text: string): string[] {
  if (!text) return [];
  return text.replace(/\r\n?/g, '\n').split('\n');
}

/** Filter snippets by free text (title/tags/body) and optional dialect. */
export function filterSnippets(
  snippets: readonly QuerySnippet[],
  query: string,
  dialect?: string
): QuerySnippet[] {
  if (!Array.isArray(snippets)) return [];
  const needle = safeText(query).toLowerCase();
  const engine = safeText(dialect).toLowerCase();
  return snippets.filter((snippet) => {
    if (!snippet || typeof snippet.body !== 'string') return false;
    if (engine && safeText(snippet.dialect).toLowerCase() !== engine) return false;
    if (!needle) return true;
    const tags = Array.isArray(snippet.tags) ? snippet.tags.join(' ') : '';
    return (
      safeText(snippet.title).toLowerCase().includes(needle) ||
      tags.toLowerCase().includes(needle) ||
      snippet.body.toLowerCase().includes(needle)
    );
  });
}

/** Expand `{{var}}` tokens with string values; unknown tokens stay literal. */
export function renderSnippetTemplate(body: string, vars: Record<string, string>): string {
  if (typeof body !== 'string') return '';
  const values = vars && typeof vars === 'object' ? vars : {};
  return body.replace(/\{\{\s*([A-Za-z_][A-Za-z0-9_]*)\s*\}\}/g, (match, name: string) =>
    Object.prototype.hasOwnProperty.call(values, name) ? String(values[name]) : match
  );
}

/** Deterministic LCS-based line diff with old/new line numbers. */
export function diffQueryTexts(beforeSql: string, afterSql: string): TextDiff {
  const before = safeLines(typeof beforeSql === 'string' ? beforeSql : '');
  const after = safeLines(typeof afterSql === 'string' ? afterSql : '');
  const rows = before.length;
  const cols = after.length;
  const table: number[][] = Array.from({ length: rows + 1 }, () => new Array<number>(cols + 1).fill(0));
  for (let i = rows - 1; i >= 0; i -= 1) {
    for (let j = cols - 1; j >= 0; j -= 1) {
      table[i][j] = before[i] === after[j] ? table[i + 1][j + 1] + 1 : Math.max(table[i + 1][j], table[i][j + 1]);
    }
  }
  const lines: DiffLine[] = [];
  let i = 0;
  let j = 0;
  while (i < rows && j < cols) {
    if (before[i] === after[j]) {
      lines.push({ kind: 'same', line: before[i], oldLineNo: i + 1, newLineNo: j + 1 });
      i += 1;
      j += 1;
    } else if (table[i + 1][j] >= table[i][j + 1]) {
      lines.push({ kind: 'remove', line: before[i], oldLineNo: i + 1 });
      i += 1;
    } else {
      lines.push({ kind: 'add', line: after[j], newLineNo: j + 1 });
      j += 1;
    }
  }
  while (i < rows) {
    lines.push({ kind: 'remove', line: before[i], oldLineNo: i + 1 });
    i += 1;
  }
  while (j < cols) {
    lines.push({ kind: 'add', line: after[j], newLineNo: j + 1 });
    j += 1;
  }
  return {
    lines,
    addedCount: lines.filter((line) => line.kind === 'add').length,
    removedCount: lines.filter((line) => line.kind === 'remove').length,
  };
}

function ident(value: string): string {
  return String(value).replace(/[^\w.-]/g, '_');
}

function typeOf(column: ErColumnDef): string {
  return safeText(column.dataType).replace(/[^\w()\s,]/g, '') || 'text';
}

function safeTables(tables: readonly ErTableDef[]): ErTableDef[] {
  if (!Array.isArray(tables)) return [];
  return tables.filter((table) => table && safeText(table.name)).map((table) => ({
    name: safeText(table.name),
    columns: Array.isArray(table.columns)
      ? table.columns.filter((column: ErColumnDef) => column && safeText(column.name))
      : [],
  }));
}

function safeRelations(relations: readonly ErRelationDef[]): ErRelationDef[] {
  if (!Array.isArray(relations)) return [];
  return relations.filter((relation) => relation && safeText(relation.fromTable) && safeText(relation.toTable));
}

function cardinality(relation: ErRelationDef): string {
  return safeText(relation.cardinality) || '1:N';
}

export function exportSchemaToMermaid(
  tables: readonly ErTableDef[],
  relations: readonly ErRelationDef[]
): string {
  const out = ['erDiagram'];
  for (const table of safeTables(tables)) {
    out.push(`  ${ident(table.name)} {`);
    for (const column of table.columns) {
      const flags = [
        column.isPrimaryKey ? 'PK' : '',
        column.isForeignKey ? 'FK' : '',
      ].filter(Boolean).join(',');
      out.push(`    ${typeOf(column)} ${ident(column.name)}${flags ? ' ' + flags : ''}`);
    }
    out.push('  }');
  }
  for (const relation of safeRelations(relations)) {
    out.push(
      `  ${ident(relation.fromTable)} ${cardinality(relation)} ${ident(relation.toTable)} : ${ident(relation.fromColumn)}`
    );
  }
  return out.join('\n');
}

export function exportSchemaToDbml(
  tables: readonly ErTableDef[],
  relations: readonly ErRelationDef[]
): string {
  const out: string[] = [];
  for (const table of safeTables(tables)) {
    out.push(`Table ${ident(table.name)} {`);
    for (const column of table.columns) {
      const flags: string[] = [];
      if (column.isPrimaryKey) flags.push('pk');
      if (column.isForeignKey) flags.push('ref');
      if (column.nullable === false) flags.push('not null');
      out.push(`  ${ident(column.name)} ${typeOf(column)}${flags.length ? ' [' + flags.join(', ') + ']' : ''}`);
    }
    out.push('}');
  }
  for (const relation of safeRelations(relations)) {
    out.push(
      `ref: ${ident(relation.fromTable)}.${ident(relation.fromColumn)} > ${ident(relation.toTable)}.${ident(relation.toColumn)}`
    );
  }
  return out.join('\n');
}

export function exportSchemaToPlantUml(
  tables: readonly ErTableDef[],
  relations: readonly ErRelationDef[]
): string {
  const out = ['@startuml'];
  for (const table of safeTables(tables)) {
    out.push(`entity ${ident(table.name)} {`);
    for (const column of table.columns) {
      const flags: string[] = [];
      if (column.isPrimaryKey) flags.push('PK');
      if (column.isForeignKey) flags.push('FK');
      out.push(`  ${ident(column.name)} : ${typeOf(column)}${flags.length ? ' ' + flags.join(',') : ''}`);
    }
    out.push('}');
  }
  for (const relation of safeRelations(relations)) {
    const marker = cardinality(relation) === '1:1' ? '||--||' : cardinality(relation) === 'N:M' ? '}--{' : '}|--{';
    out.push(`${ident(relation.fromTable)} ${marker} ${ident(relation.toTable)}`);
  }
  out.push('@enduml');
  return out.join('\n');
}
