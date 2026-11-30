/** Pure visual SQL compiler for PostgreSQL, MySQL, and DuckDB dialects. */
export interface VqbTable {
  id: string;
  name: string;
  schema?: string;
  alias?: string;
}

export type VqbJoinType = 'INNER' | 'LEFT' | 'RIGHT' | 'FULL';

export interface VqbJoin {
  type: VqbJoinType;
  leftTableId: string;
  leftColumn: string;
  rightTableId: string;
  rightColumn: string;
  alias?: string;
}

export interface VqbColumn {
  tableId: string;
  column: string;
  alias?: string;
  aggregate?: 'COUNT' | 'SUM' | 'AVG' | 'MIN' | 'MAX';
}

export interface VqbPredicate {
  tableId: string;
  column: string;
  operator: '=' | '!=' | '>' | '<' | '>=' | '<=' | 'LIKE' | 'IN';
  value: string;
  join?: 'AND' | 'OR';
}

export interface VqbOrder {
  tableId: string;
  column: string;
  direction: 'ASC' | 'DESC';
}

export interface VqbSpec {
  tables: VqbTable[];
  joins: VqbJoin[];
  selected: VqbColumn[];
  predicates: VqbPredicate[];
  groupBy: VqbColumn[];
  having?: VqbPredicate[];
  orderBy: VqbOrder[];
  limit?: number;
}

export interface VqbDialect {
  id: string;
  quoteIdent?: (name: string) => string;
  stringLiteral?: (value: string) => string;
}

function text(value: unknown): string {
  return typeof value === 'string' ? value.trim() : '';
}

function quote(dialect: VqbDialect, name: string): string {
  const value = text(name);
  if (dialect.quoteIdent) return dialect.quoteIdent(value);
  const mark = dialect.id === 'mysql' ? '`' : '"';
  const escaped = value.split('.').map((part) => mark + part.split(mark).join(mark + mark) + mark);
  return escaped.join('.');
}

function literal(dialect: VqbDialect, value: string): string {
  if (dialect.stringLiteral) return dialect.stringLiteral(value);
  return `'${value.replace(/'/g, "''")}'`;
}

function valueLiteral(dialect: VqbDialect, value: string): string {
  const raw = text(value);
  if (/^-?\d+(?:\.\d+)?$/.test(raw)) return raw;
  if (/^(true|false|null)$/i.test(raw)) return raw.toUpperCase();
  return literal(dialect, raw.replace(/^['"]|['"]$/g, ''));
}

function ref(dialect: VqbDialect, tables: VqbTable[], tableId: string, column: string): string {
  const table = tables.find((item) => item.id === tableId);
  return table ? `${quote(dialect, table.alias || table.name)}.${quote(dialect, column)}` : quote(dialect, column);
}

function selectExpression(dialect: VqbDialect, tables: VqbTable[], column: VqbColumn): string {
  const base = ref(dialect, tables, column.tableId, column.column);
  const expression = column.aggregate ? `${column.aggregate}(${base})` : base;
  return column.alias ? `${expression} AS ${quote(dialect, column.alias)}` : expression;
}

function predicates(
  dialect: VqbDialect,
  tables: VqbTable[],
  items: VqbPredicate[],
  connector: 'AND' | 'OR' = 'AND'
): string[] {
  const out: string[] = [];
  for (const item of items) {
    if (!item || !text(item.column)) continue;
    const left = ref(dialect, tables, item.tableId, item.column);
    if (item.operator === 'IN') {
      const values = text(item.value).split(',').map((part) => valueLiteral(dialect, part)).join(', ');
      out.push(`${left} IN (${values})`);
    } else {
      out.push(`${left} ${item.operator} ${valueLiteral(dialect, item.value)}`);
    }
  }
  return out.length > 0 ? [`${connector === 'OR' ? out.join(' OR ') : out.join(' AND ')}`] : [];
}

/** Compile a visual specification into a safely quoted SQL string. */
export function compileVisualQuery(spec: VqbSpec, dialect: VqbDialect): string {
  const tables = Array.isArray(spec.tables) ? spec.tables.filter((item) => item && text(item.name)) : [];
  if (tables.length === 0) return '';
  const selected = Array.isArray(spec.selected) ? spec.selected.filter((item) => item && text(item.column)) : [];
  const projection = selected.length > 0
    ? selected.map((item) => selectExpression(dialect, tables, item)).join(', ')
    : '*';
  const lines = [`SELECT ${projection}`];

  const from = tables[0];
  let fromClause = quote(dialect, from.name);
  if (from.schema) fromClause = `${quote(dialect, from.schema)}.${fromClause}`;
  if (from.alias) fromClause += ` AS ${quote(dialect, from.alias)}`;
  lines.push(`FROM ${fromClause}`);

  const known = new Set(tables.map((item) => item.id));
  for (const join of Array.isArray(spec.joins) ? spec.joins : []) {
    if (!join || !known.has(join.leftTableId) || !known.has(join.rightTableId)) continue;
    const right = tables.find((item) => item.id === join.rightTableId);
    if (!right) continue;
    let target = quote(dialect, right.name);
    if (right.schema) target = `${quote(dialect, right.schema)}.${target}`;
    const joinAlias = text(join.alias) || text(right.alias);
    if (joinAlias) target += ` AS ${quote(dialect, joinAlias)}`;
    const on = `${ref(dialect, tables, join.leftTableId, join.leftColumn)} = ${ref(dialect, tables, join.rightTableId, join.rightColumn)}`;
    lines.push(`${text(join.type) || 'INNER'} JOIN ${target} ON ${on}`);
  }

  const where = predicates(dialect, tables, Array.isArray(spec.predicates) ? spec.predicates : []);
  if (where.length > 0) lines.push(`WHERE ${where[0]}`);

  const groupBy = Array.isArray(spec.groupBy) ? spec.groupBy.filter((item) => item && text(item.column)) : [];
  if (groupBy.length > 0) lines.push(`GROUP BY ${groupBy.map((item) => ref(dialect, tables, item.tableId, item.column)).join(', ')}`);

  const having = predicates(dialect, tables, Array.isArray(spec.having) ? spec.having : []);
  if (having.length > 0) lines.push(`HAVING ${having[0]}`);

  const orderBy = Array.isArray(spec.orderBy) ? spec.orderBy.filter((item) => item && text(item.column)) : [];
  if (orderBy.length > 0) {
    lines.push(
      `ORDER BY ${orderBy.map((item) => `${ref(dialect, tables, item.tableId, item.column)} ${item.direction === 'DESC' ? 'DESC' : 'ASC'}`).join(', ')}`
    );
  }

  const limit = Number(spec.limit);
  if (Number.isFinite(limit) && limit > 0) lines.push(`LIMIT ${Math.floor(limit)}`);
  return `${lines.join('\n')};`;
}
