/**
 * Deterministic, read-only ER graph/layout builder. No DOM or store access:
 * callers feed schema snapshots in and render the returned SVG geometry.
 */
export interface ErColumn {
  name: string;
  type?: string;
  isPk?: boolean;
  fkTargetTable?: string;
  fkTargetColumn?: string;
}

export interface ErTableInput {
  schema: string;
  table: string;
  columns: ErColumn[];
}

export interface ErPoint {
  x: number;
  y: number;
}

export interface ErNode {
  key: string;
  schema: string;
  table: string;
  x: number;
  y: number;
  width: number;
  height: number;
  columns: ErColumn[];
}

export interface ErEdge {
  id: string;
  fromKey: string;
  toKey: string;
  fromColumn: string;
  toColumn: string;
  inferred: boolean;
  fromAnchor: ErPoint;
  toAnchor: ErPoint;
  path: string;
}

export interface ErDiagram {
  nodes: ErNode[];
  edges: ErEdge[];
  width: number;
  height: number;
  truncated: boolean;
}

export interface ErLayoutOptions {
  maxTables?: number;
  nodeWidth?: number;
  rowHeight?: number;
  gapX?: number;
  gapY?: number;
}

const HEADER_HEIGHT = 34;
const PADDING = 12;
const DEFAULT_MAX_TABLES = 40;

function clampInteger(value: number, min: number, max: number): number {
  if (!Number.isFinite(value)) return min;
  return Math.max(min, Math.min(max, Math.floor(value)));
}

function keyOf(schema: string, table: string): string {
  return schema ? `${schema}.${table}` : table;
}

function normalizedName(value: string): string {
  return value.trim().toLowerCase();
}

function columnIndex(node: ErNode, name: string): number {
  const needle = normalizedName(name);
  const index = node.columns.findIndex((column) => normalizedName(column.name) === needle);
  return index === -1 ? 0 : index;
}

function anchor(node: ErNode, index: number, right: boolean, rowHeight: number): ErPoint {
  return {
    x: right ? node.x + node.width : node.x,
    y: node.y + HEADER_HEIGHT + PADDING + index * rowHeight + rowHeight / 2,
  };
}

function edgePath(from: ErPoint, to: ErPoint, selfReference: boolean): string {
  if (selfReference) {
    const top = Math.min(from.y, to.y) - 22;
    return `M ${from.x} ${from.y} C ${from.x + 64} ${top}, ${to.x - 64} ${top}, ${to.x} ${to.y}`;
  }
  const direction = to.x >= from.x ? 1 : -1;
  const bend = clampInteger(Math.abs(to.x - from.x) / 2, 24, 120);
  return `M ${from.x} ${from.y} C ${from.x + direction * bend} ${from.y}, ${to.x - direction * bend} ${to.y}, ${to.x} ${to.y}`;
}

export function buildErDiagram(
  tables: readonly ErTableInput[],
  options: ErLayoutOptions = {}
): ErDiagram {
  const maxTables = clampInteger(options.maxTables ?? DEFAULT_MAX_TABLES, 0, 500);
  const nodeWidth = clampInteger(options.nodeWidth ?? 240, 80, 800);
  const rowHeight = clampInteger(options.rowHeight ?? 22, 12, 80);
  const gapX = clampInteger(options.gapX ?? 48, 8, 400);
  const gapY = clampInteger(options.gapY ?? 40, 8, 400);

  const seen = new Set<string>();
  const unique: ErTableInput[] = [];
  for (const input of tables) {
    if (!input || !input.table || !input.table.trim()) continue;
    const schema = (input.schema ?? '').trim();
    const table = input.table.trim();
    const key = normalizedName(keyOf(schema, table));
    if (seen.has(key)) continue;
    seen.add(key);
    unique.push({ schema, table, columns: Array.isArray(input.columns) ? input.columns : [] });
  }
  unique.sort((a, b) =>
    normalizedName(keyOf(a.schema, a.table)).localeCompare(normalizedName(keyOf(b.schema, b.table)))
  );
  const truncated = unique.length > maxTables;
  const chosen = unique.slice(0, maxTables);
  const maxColumns = chosen.reduce((count, table) => Math.max(count, table.columns.length), 1);
  const nodeHeight = HEADER_HEIGHT + PADDING * 2 + Math.max(1, maxColumns) * rowHeight;
  const columnsPerRow = Math.max(1, Math.ceil(Math.sqrt(chosen.length)));

  const nodes: ErNode[] = chosen.map((table, index) => ({
    key: keyOf(table.schema, table.table),
    schema: table.schema,
    table: table.table,
    x: PADDING + (index % columnsPerRow) * (nodeWidth + gapX),
    y: PADDING + Math.floor(index / columnsPerRow) * (nodeHeight + gapY),
    width: nodeWidth,
    height: nodeHeight,
    columns: table.columns,
  }));

  const byName = new Map<string, ErNode>();
  const byKey = new Map<string, ErNode>();
  for (const node of nodes) {
    byKey.set(normalizedName(node.key), node);
    byName.set(normalizedName(node.table), node);
    if (node.schema) byName.set(normalizedName(node.key), node);
  }

  const findTarget = (name: string, source: ErNode): ErNode | undefined => {
    const needle = normalizedName(name);
    if (!needle) return undefined;
    const qualified = source.schema ? normalizedName(keyOf(source.schema, needle)) : '';
    return byKey.get(qualified) ?? byName.get(needle);
  };

  const edges: ErEdge[] = [];
  const edgeIds = new Set<string>();
  for (const node of nodes) {
    for (const column of node.columns) {
      if (!column || !column.name) continue;
      let target: ErNode | undefined;
      let targetColumn = '';
      let inferred = false;

      if (column.fkTargetTable) {
        target = findTarget(column.fkTargetTable, node);
        targetColumn = column.fkTargetColumn ?? 'id';
      } else if (column.name.toLowerCase().endsWith('_id')) {
        const base = column.name.slice(0, -3);
        target = findTarget(base, node) ?? findTarget(`${base}s`, node);
        targetColumn = 'id';
        inferred = true;
      }
      if (!target) continue;

      const targetIndex = columnIndex(target, targetColumn);
      const resolvedColumn = target.columns[targetIndex]?.name ?? targetColumn;
      const id = `${node.key}.${column.name}->${target.key}.${resolvedColumn}`;
      if (edgeIds.has(id)) continue;
      edgeIds.add(id);

      const toRight = target.x + target.width <= node.x;
      const fromPoint = anchor(node, columnIndex(node, column.name), !toRight, rowHeight);
      const toPoint = anchor(target, targetIndex, toRight, rowHeight);
      edges.push({
        id,
        fromKey: node.key,
        toKey: target.key,
        fromColumn: column.name,
        toColumn: resolvedColumn,
        inferred,
        fromAnchor: fromPoint,
        toAnchor: toPoint,
        path: edgePath(fromPoint, toPoint, node.key === target.key),
      });
    }
  }

  const width = nodes.reduce((max, node) => Math.max(max, node.x + node.width), PADDING * 2);
  const height = nodes.reduce((max, node) => Math.max(max, node.y + node.height), PADDING * 2);
  return { nodes, edges, width, height, truncated };
}
