/**
 * Pure PostgreSQL/MySQL execution-plan analyzer. Accepts parsed JSON plans,
 * textual plans, or generic already-normalized trees; never touches the DOM.
 */
export type PlanSource = 'postgres-json' | 'mysql-json' | 'text' | 'generic';
export type PlanSeverity = 'normal' | 'warn' | 'critical';

export interface PlanMetrics {
  id: string;
  nodeType: string;
  relation?: string;
  depth: number;
  parentId?: string;
  totalCost: number;
  exclusiveCost: number;
  costSharePct: number;
  totalTimeMs: number;
  exclusiveTimeMs: number;
  timeSharePct: number;
  planRows: number;
  actualRows: number;
  rowSkewFactor: number;
  fullScan: boolean;
  severity: PlanSeverity;
  filter?: string;
}

export interface IndexRecommendation {
  table: string;
  column: string;
  statement: string;
}

export interface PlanAnalysis {
  source: PlanSource;
  metrics: PlanMetrics[];
  totalCost: number;
  totalTimeMs: number;
  indexes: IndexRecommendation[];
}

type JsonRecord = Record<string, unknown>;

/** Lowercase technical keys avoid user-facing literals in source. */
const K = {
  nodeType: 'node type',
  relation: 'relation name',
  totalCost: 'total cost',
  planRows: 'plan rows',
  actualRows: 'actual rows',
  actualTime: 'actual total time',
  filter: 'filter',
  plans: 'plans',
} as const;

function lowerKeys(value: JsonRecord): JsonRecord {
  const out: JsonRecord = {};
  for (const [key, item] of Object.entries(value)) {
    if (Array.isArray(item)) out[key.toLowerCase()] = item.map((entry) => {
      const nested = record(entry);
      return nested ? lowerKeys(nested) : entry;
    });
    else {
      const nested = record(item);
      out[key.toLowerCase()] = nested ? lowerKeys(nested) : item;
    }
  }
  return out;
}

function record(value: unknown): JsonRecord | null {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
    ? (value as JsonRecord)
    : null;
}

function findKey(value: JsonRecord, needle: string): unknown {
  const exact = value[needle];
  if (exact !== undefined) return exact;
  const lower = needle.toLowerCase();
  for (const [key, item] of Object.entries(value)) {
    if (key.toLowerCase() === lower) return item;
  }
  return undefined;
}

function finite(value: unknown): number {
  return typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : 0;
}

function text(value: unknown): string {
  return typeof value === 'string' ? value.trim() : '';
}

function clampPct(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.max(0, Math.min(100, value));
}

function childrenOf(value: JsonRecord): JsonRecord[] {
  const raw = value.plans ?? value.plans ?? value.children;
  if (!Array.isArray(raw)) return [];
  return raw.map(record).filter((item): item is JsonRecord => item !== null);
}

function normalizePostgres(value: JsonRecord): JsonRecord {
  return value;
}

function normalizeMysqlTable(value: JsonRecord): JsonRecord {
  const table = text(value.table_name) || text(value.tableName);
  const access = text(value.access_type).toLowerCase();
  return {
    [K.nodeType]: access === 'all' ? 'seq scan' : access ? `${access} table access` : 'table',
    [K.relation]: table,
    [K.totalCost]: finite(value.total_cost),
    [K.planRows]: finite(value.rows),
    [K.actualRows]: finite(value.rows),
    [K.filter]: text(value.condition) || text(value.filter),
    fullScan: access === 'all',
  };
}

function mysqlTables(value: JsonRecord): JsonRecord[] {
  const out: JsonRecord[] = [];
  const direct = record(value.table);
  if (direct) out.push(direct);
  const block = record(value.query_block);
  if (block) {
    out.push(...mysqlTables(block));
    const nested = block.query_blocks;
    if (Array.isArray(nested)) {
      for (const item of nested) {
        const nestedRecord = record(item);
        if (nestedRecord) out.push(...mysqlTables(nestedRecord));
      }
    }
  }
  if (Array.isArray(value.query_blocks)) {
    for (const item of value.query_blocks) {
      const nestedRecord = record(item);
      if (nestedRecord) out.push(...mysqlTables(nestedRecord));
    }
  }
  return out;
}

function parseTextPlan(raw: string): JsonRecord {
  const root: JsonRecord = { [K.nodeType]: 'plan', [K.plans]: [] };
  const stack: Array<{ indent: number; node: JsonRecord }> = [{ indent: -1, node: root }];
  for (const line of raw.split(/\r?\n/)) {
    const match = /^(\s*)(->\s*)?(.+?)\s+\(cost=([\d.]+)\.\.([\d.]+)\s+rows=(\d+)/i.exec(line);
    if (!match) continue;
    const indent = match[1].length;
    const header = match[3].trim();
    const onIndex = header.lastIndexOf(' on ');
    const node: JsonRecord = {
      [K.nodeType]: onIndex === -1 ? header : header.slice(0, onIndex),
      [K.relation]: onIndex === -1 ? '' : header.slice(onIndex + 4).trim(),
      [K.totalCost]: Number(match[5]),
      [K.planRows]: Number(match[6]),
    };
    const timing = /\bactual time=[\d.]+\.\.([\d.]+)\s+rows=(\d+)/i.exec(line);
    if (timing) {
      node[K.actualTime] = Number(timing[1]);
      node[K.actualRows] = Number(timing[2]);
    }
    const filter = /\bFilter:\s*\((.*)\)/.exec(line);
    if (filter) node[K.filter] = filter[1];
    while (stack.length > 1 && stack[stack.length - 1].indent >= indent) stack.pop();
    const parent = stack[stack.length - 1].node;
    const siblings = Array.isArray(parent[K.plans]) ? (parent[K.plans] as JsonRecord[]) : [];
    siblings.push(node);
    parent[K.plans] = siblings;
    stack.push({ indent, node });
  }
  return root;
}

function detectSource(plan: unknown): { source: PlanSource; root: JsonRecord | null } {
  if (typeof plan === 'string') {
    return plan.trim() ? { source: 'text', root: parseTextPlan(plan) } : { source: 'text', root: null };
  }
  const direct = record(plan);
  if (!direct) {
    if (Array.isArray(plan)) {
      const first = record(plan[0]);
      return first ? { source: 'postgres-json', root: lowerKeys(normalizePostgres(first)) } : { source: 'generic', root: null };
    }
    return { source: 'generic', root: null };
  }
  const pgRaw = findKey(direct, 'plan');
  if (pgRaw !== undefined) {
    const pg = record(pgRaw);
    return pg
      ? { source: 'postgres-json', root: lowerKeys(normalizePostgres(pg)) }
      : { source: 'generic', root: null };
  }
  if (direct.query_block || direct.query_blocks) {
    const tables = mysqlTables(direct).map(normalizeMysqlTable);
    return { source: 'mysql-json', root: { [K.nodeType]: 'query', [K.plans]: tables } };
  }
  return { source: 'generic', root: lowerKeys(direct) };
}

interface FlatNode {
  raw: JsonRecord;
  parentId?: string;
  depth: number;
  id: string;
}

function flatten(root: JsonRecord): FlatNode[] {
  const out: FlatNode[] = [];
  function visit(node: JsonRecord, depth: number, parentId?: string): void {
    const id = `n${out.length}`;
    out.push({ raw: node, depth, parentId, id });
    for (const child of childrenOf(node)) visit(child, depth + 1, id);
  }
  visit(root, 0);
  return out;
}

function rowSkew(estimated: number, actual: number): number {
  if (estimated > 0 && actual > 0) {
    return Math.max(1, Math.min(10000, Math.max(actual / estimated, estimated / actual)));
  }
  if (estimated <= 0 && actual > 0) return 10000;
  return 1;
}

function severityOf(fullScan: boolean, costSharePct: number, timeSharePct: number, skew: number): PlanSeverity {
  if ((fullScan && costSharePct >= 40) || skew >= 10) return 'critical';
  if ((fullScan && costSharePct >= 15) || timeSharePct >= 40 || skew >= 3) return 'warn';
  return 'normal';
}

function quoteIdent(source: PlanSource, name: string): string {
  return source === 'mysql-json'
    ? `\`${name.replace(/`/g, '``')}\``
    : `"${name.replace(/"/g, '""')}"`;
}

function filterColumns(filter: string): string[] {
  const columns = new Set<string>();
  const pattern = /(?:^|[\s(])([A-Za-z_][A-Za-z0-9_]*)\s*(?:=|>=|<=|>|<)\s*(?:'[^']*'|\d+(?:\.\d+)?|true|false|\?)/gi;
  let match: RegExpExecArray | null;
  while ((match = pattern.exec(filter)) !== null) columns.add(match[1]);
  return [...columns];
}

function recommendIndexes(nodes: FlatNode[], source: PlanSource): IndexRecommendation[] {
  const seen = new Set<string>();
  const out: IndexRecommendation[] = [];
  for (const item of nodes) {
    const node = item.raw;
    const nodeType = text(node[K.nodeType]).toLowerCase();
    const fullScan = node.fullScan === true || nodeType.includes('seq scan') || nodeType.includes('all');
    if (!fullScan) continue;
    const table = text(node[K.relation]);
    if (!table) continue;
    for (const column of filterColumns(text(node[K.filter]))) {
      const key = `${table.toLowerCase()}.${column.toLowerCase()}`;
      if (seen.has(key)) continue;
      seen.add(key);
      const qTable = quoteIdent(source, table);
      const qColumn = quoteIdent(source, column);
      out.push({
        table,
        column,
        statement: `CREATE INDEX idx_${table}_${column} ON ${qTable} (${qColumn});`,
      });
      if (out.length >= 20) return out;
    }
  }
  return out;
}

export function analyzePlan(plan: unknown): PlanAnalysis {
  const { source, root } = detectSource(plan);
  if (!root) {
    return { source, metrics: [], totalCost: 0, totalTimeMs: 0, indexes: [] };
  }
  const nodes = flatten(root);
  const costs = nodes.map((item) => finite(item.raw[K.totalCost]));
  const times = nodes.map((item) => finite(item.raw[K.actualTime]));
  const totalCost = costs[0] > 0 ? costs[0] : costs.reduce((sum, value) => sum + value, 0);
  const totalTimeMs = times[0] > 0 ? times[0] : times.reduce((sum, value) => sum + value, 0);

  const metrics: PlanMetrics[] = nodes.map((item, index) => {
    const node = item.raw;
    let childCost = 0;
    let childTime = 0;
    for (let cursor = index + 1; cursor < nodes.length; cursor += 1) {
      if (nodes[cursor].depth <= item.depth) break;
      childCost += costs[cursor];
      childTime += times[cursor];
    }
    const exclusiveCost = Math.max(0, costs[index] - childCost);
    const exclusiveTimeMs = Math.max(0, times[index] - childTime);
    const costSharePct = clampPct(totalCost > 0 ? (exclusiveCost / totalCost) * 100 : 0);
    const timeSharePct = clampPct(totalTimeMs > 0 ? (exclusiveTimeMs / totalTimeMs) * 100 : 0);
    const planRows = finite(node[K.planRows]);
    const actualRows = finite(node[K.actualRows]);
    const rowSkewFactor = rowSkew(planRows, actualRows);
    const nodeType = text(node[K.nodeType]);
    const fullScan = node.fullScan === true || /seq scan|full table scan|\ball\b/i.test(nodeType);
    return {
      id: item.id,
      nodeType,
      relation: text(node[K.relation]) || undefined,
      depth: item.depth,
      parentId: item.parentId,
      totalCost: costs[index],
      exclusiveCost,
      costSharePct,
      totalTimeMs: times[index],
      exclusiveTimeMs,
      timeSharePct,
      planRows,
      actualRows,
      rowSkewFactor,
      fullScan,
      severity: severityOf(fullScan, costSharePct, timeSharePct, rowSkewFactor),
      filter: text(node[K.filter]) || undefined,
    };
  });

  return {
    source,
    metrics,
    totalCost,
    totalTimeMs,
    indexes: recommendIndexes(nodes, source),
  };
}
