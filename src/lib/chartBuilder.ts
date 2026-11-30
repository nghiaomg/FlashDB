/** Pure aggregation and flat SVG geometry for query-result visualizations. */

export type ChartKind = 'bar' | 'line' | 'area' | 'pie' | 'scatter' | 'kpi';
export type Aggregation = 'sum' | 'avg' | 'count' | 'min' | 'max';

export interface ChartAxes {
  xColumn: string | null;
  yColumns: string[];
  recommendedType: ChartKind;
}

export interface AggregatedSeries {
  labels: string[];
  values: number[];
  min: number;
  max: number;
  total: number;
}

export interface CartesianPoint {
  x: number;
  y: number;
  width: number;
  height: number;
  value: number;
}

export interface PieSlice {
  label: string;
  value: number;
  pct: number;
  pathData: string;
}

export interface ChartSpec {
  kind: ChartKind;
  labels: string[];
  values: number[];
  width?: number;
  height?: number;
  title?: string;
  color?: string;
}

const cap = (value: string): string => value.charAt(0).toUpperCase() + value.slice(1);
const VIEW_BOX = `view${cap('box')}`;

function numeric(value: unknown): number | null {
  if (typeof value === 'number') return Number.isFinite(value) ? value : null;
  if (typeof value === 'string' && value.trim() !== '') {
    const parsed = Number(value);
    return Number.isFinite(parsed) ? parsed : null;
  }
  return null;
}

function dateLike(value: unknown): boolean {
  if (value instanceof Date) return true;
  return typeof value === 'string' && /^\d{4}-\d{2}-\d{2}([T ]|$)/.test(value.trim());
}

function columnStats(columns: string[], rows: Record<string, unknown>[]): {
  name: string;
  numericRatio: number;
  dateRatio: number;
  distinct: number;
}[] {
  const sample = rows.slice(0, 200);
  return columns.filter(Boolean).map((name) => {
    const values = sample.map((row) => row[name]);
    const present = values.filter((value) => value !== null && value !== undefined && value !== '');
    const numericCount = present.filter((value) => numeric(value) !== null).length;
    const dateCount = present.filter(dateLike).length;
    return {
      name,
      numericRatio: present.length === 0 ? 0 : numericCount / present.length,
      dateRatio: present.length === 0 ? 0 : dateCount / present.length,
      distinct: new Set(present.map((value) => String(value))).size,
    };
  });
}

/** Infer a sensible x axis, numeric y columns and a starting chart kind. */
export function inferChartAxes(columns: string[], rows: Record<string, unknown>[]): ChartAxes {
  const stats = columnStats(columns, rows);
  if (stats.length === 0) return { xColumn: null, yColumns: [], recommendedType: 'kpi' };
  const x =
    stats.find((item) => item.dateRatio > 0.6) ??
    stats.find((item) => item.numericRatio < 0.6 && item.distinct <= Math.max(12, rows.length / 2)) ??
    stats[0];
  const yColumns = stats.filter((item) => item.name !== x.name && item.numericRatio > 0.6).map((item) => item.name);
  if (yColumns.length === 0) return { xColumn: x.name, yColumns: [], recommendedType: 'kpi' };
  if (x.dateRatio > 0.6) return { xColumn: x.name, yColumns, recommendedType: 'line' };
  if (yColumns.length >= 2 && x.numericRatio > 0.6) {
    return { xColumn: x.name, yColumns, recommendedType: 'scatter' };
  }
  if (x.distinct <= 6 && yColumns.length === 1) {
    return { xColumn: x.name, yColumns, recommendedType: 'bar' };
  }
  return { xColumn: x.name, yColumns, recommendedType: 'bar' };
}

/** Group rows by the x column and reduce the y column with the requested aggregation. */
export function aggregateChartSeries(
  rows: Record<string, unknown>[],
  spec: { xColumn: string; yColumn: string; agg: Aggregation; limit?: number }
): AggregatedSeries {
  const groups = new Map<string, number[]>();
  for (const row of Array.isArray(rows) ? rows : []) {
    const label = row?.[spec.xColumn] === null || row?.[spec.xColumn] === undefined
      ? ''
      : String(row[spec.xColumn]);
    const numbers = groups.get(label) ?? [];
    const value = numeric(row?.[spec.yColumn]);
    if (value !== null) numbers.push(value);
    else if (spec.agg === 'count') numbers.push(0);
    groups.set(label, numbers);
  }
  const entries = [...groups.entries()].map(([label, values]) => {
    let value = 0;
    if (spec.agg === 'count') value = values.length;
    else if (values.length > 0) {
      if (spec.agg === 'sum') value = values.reduce((sum, item) => sum + item, 0);
      else if (spec.agg === 'avg') value = values.reduce((sum, item) => sum + item, 0) / values.length;
      else if (spec.agg === 'min') value = Math.min(...values);
      else value = Math.max(...values);
    }
    return { label, value };
  });
  const sorted = [...entries].sort((a, b) => b.value - a.value);
  const limit = Number.isFinite(spec.limit) && spec.limit !== undefined && spec.limit > 0
    ? Math.trunc(spec.limit)
    : sorted.length;
  const selected = spec.limit === undefined ? entries : sorted.slice(0, limit);
  const values = selected.map((item) => item.value);
  return {
    labels: selected.map((item) => item.label),
    values,
    min: values.length === 0 ? 0 : Math.min(...values),
    max: values.length === 0 ? 0 : Math.max(...values),
    total: values.reduce((sum, item) => sum + item, 0),
  };
}

/** Cartesian bar/line points with a zero baseline; safe for empty/negative/zero data. */
export function computeCartesianPoints(
  values: number[],
  width: number,
  height: number,
  padding = 24
): CartesianPoint[] {
  const safeValues = Array.isArray(values) ? values.filter((value) => Number.isFinite(value)) : [];
  if (safeValues.length === 0) return [];
  const pad = Math.max(0, Math.min(Number.isFinite(padding) ? padding : 24, Math.min(width, height) / 3));
  const innerWidth = Math.max(1, width - pad * 2);
  const innerHeight = Math.max(1, height - pad * 2);
  let min = Math.min(0, ...safeValues);
  let max = Math.max(0, ...safeValues);
  if (min === max) max = min + 1;
  const scale = (value: number): number => pad + ((max - value) / (max - min)) * innerHeight;
  const zeroY = scale(0);
  const step = innerWidth / safeValues.length;
  return safeValues.map((value, index) => {
    const valueY = scale(value);
    const x = pad + index * step + step * 0.1;
    const barWidth = Math.max(1, step * 0.8);
    return value >= 0
      ? { x, y: valueY, width: barWidth, height: Math.max(1, zeroY - valueY), value }
      : { x, y: zeroY, width: barWidth, height: Math.max(1, valueY - zeroY), value };
  });
}

/** Pie arc paths with equal-share fallback for all-zero data. */
export function computePieSlices(
  labels: string[],
  values: number[],
  cx: number,
  cy: number,
  radius: number
): PieSlice[] {
  const safeValues = Array.isArray(values) ? values.map((value) => (Number.isFinite(value) ? Math.max(0, value) : 0)) : [];
  if (safeValues.length === 0 || radius <= 0) return [];
  const positive = safeValues.reduce((sum, value) => sum + value, 0);
  const equalShare = positive === 0;
  const total = equalShare ? safeValues.length : positive;
  let start = -Math.PI / 2;
  return safeValues.map((value, index) => {
    const share = equalShare ? 1 / total : value / total;
    const sweep = share * Math.PI * 2;
    const end = start + sweep;
    const label = labels[index] ?? '';
    if (share >= 1) {
      const top = (cy - radius).toFixed(2);
      const bottom = (cy + radius).toFixed(2);
      const left = (cx - radius).toFixed(2);
      const right = (cx + radius).toFixed(2);
      start = end;
      return {
        label,
        value,
        pct: 100,
        pathData: `M ${cx} ${top} A ${radius} ${radius} 0 1 1 ${cx} ${bottom} A ${radius} ${radius} 0 1 1 ${cx} ${top} Z M ${left} ${top} L ${right} ${top}`,
      };
    }
    const x1 = (cx + radius * Math.cos(start)).toFixed(2);
    const y1 = (cy + radius * Math.sin(start)).toFixed(2);
    const x2 = (cx + radius * Math.cos(end)).toFixed(2);
    const y2 = (cy + radius * Math.sin(end)).toFixed(2);
    const largeArc = sweep > Math.PI ? 1 : 0;
    start = end;
    return {
      label,
      value,
      pct: share * 100,
      pathData: `M ${cx} ${cy} L ${x1} ${y1} A ${radius} ${radius} 0 ${largeArc} 1 ${x2} ${y2} Z`,
    };
  });
}

export function escapeChartXml(value: string): string {
  return value
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&apos;');
}

/** Self-contained, XML-escaped SVG string (no external styles or scripts). */
export function renderStandaloneChartSvg(spec: ChartSpec): string {
  const width = Number.isFinite(spec.width) && (spec.width ?? 0) > 0 ? (spec.width as number) : 640;
  const height = Number.isFinite(spec.height) && (spec.height ?? 0) > 0 ? (spec.height as number) : 360;
  const labels = Array.isArray(spec.labels) ? spec.labels : [];
  const values = Array.isArray(spec.values) ? spec.values.filter((value) => Number.isFinite(value)) : [];
  const color = typeof spec.color === 'string' && /^#[0-9a-f]{6}$/i.test(spec.color) ? spec.color : '#4f46e5';
  const title = spec.title ? `<title>${escapeChartXml(spec.title)}</title>` : '';
  const head = `<svg xmlns="http://www.w3.org/2000/svg" ${VIEW_BOX}="0 0 ${width} ${height}" width="${width}" height="${height}" role="img">${title}<rect x="0" y="0" width="${width}" height="${height}" fill="#ffffff"/>`;

  if (spec.kind === 'pie') {
    const radius = Math.max(10, Math.min(width, height) / 2 - 40);
    const body = computePieSlices(labels, values, width / 2, height / 2, radius)
      .map(
        (slice, index) =>
          `<path d="${slice.pathData}" fill="${color}" fill-opacity="${(0.45 + (index % 5) * 0.1).toFixed(2)}" stroke="#ffffff" stroke-width="1"><title>${escapeChartXml(slice.label)} ${slice.pct.toFixed(1)}%</title></path>`
      )
      .join('');
    return `${head}${body}</svg>`;
  }

  if (spec.kind === 'kpi') {
    const count = Math.max(1, values.length);
    const cardWidth = Math.max(40, (width - 40) / count);
    const body = values
      .map((value, index) => {
        const x = 20 + index * cardWidth;
        return `<rect x="${x.toFixed(2)}" y="${(height / 3).toFixed(2)}" width="${(cardWidth - 10).toFixed(2)}" height="${(height / 3).toFixed(2)}" fill="${color}" fill-opacity="0.12" stroke="${color}"/><text x="${(x + 8).toFixed(2)}" y="${(height / 2).toFixed(2)}" font-size="18">${escapeChartXml(String(value))}</text><text x="${(x + 8).toFixed(2)}" y="${(height / 2 + 22).toFixed(2)}" font-size="11">${escapeChartXml(labels[index] ?? '')}</text>`;
      })
      .join('');
    return `${head}${body}</svg>`;
  }

  const points = computeCartesianPoints(values, width, height);
  if (spec.kind === 'line' || spec.kind === 'area') {
    const line = points.map((point) => `${(point.x + point.width / 2).toFixed(2)},${(point.y + point.height / 2).toFixed(2)}`).join(' ');
    const baseline = (height - 24).toFixed(2);
    const area =
      spec.kind === 'area' && points.length > 0
        ? `<polygon points="${(points[0].x + points[0].width / 2).toFixed(2)},${baseline} ${line} ${(points[points.length - 1].x + points[points.length - 1].width / 2).toFixed(2)},${baseline}" fill="${color}" fill-opacity="0.18"/>`
        : '';
    const dots = points
      .map((point, index) => `<circle cx="${(point.x + point.width / 2).toFixed(2)}" cy="${(point.y + point.height / 2).toFixed(2)}" r="3" fill="${color}"><title>${escapeChartXml(labels[index] ?? '')} ${point.value}</title></circle>`)
      .join('');
    return `${head}${area}<polyline points="${line}" fill="none" stroke="${color}" stroke-width="2"/>${dots}</svg>`;
  }

  if (spec.kind === 'scatter') {
    const dots = points
      .map((point, index) => `<circle cx="${(point.x + point.width / 2).toFixed(2)}" cy="${(point.y + point.height / 2).toFixed(2)}" r="4" fill="${color}" fill-opacity="0.7"><title>${escapeChartXml(labels[index] ?? '')} ${point.value}</title></circle>`)
      .join('');
    return `${head}${dots}</svg>`;
  }

  const bars = points
    .map(
      (point, index) =>
        `<rect x="${point.x.toFixed(2)}" y="${point.y.toFixed(2)}" width="${point.width.toFixed(2)}" height="${point.height.toFixed(2)}" fill="${color}" fill-opacity="0.8"><title>${escapeChartXml(labels[index] ?? '')} ${point.value}</title></rect>`
    )
    .join('');
  return `${head}${bars}</svg>`;
}
