/** Pure statistical column profiler and anomaly detector. */

export type InferredColumnType = 'number' | 'string' | 'boolean' | 'date' | 'json' | 'null' | 'mixed';
export type AnomalyKind = 'high_null' | 'constant_value' | 'numeric_outliers' | 'mixed_types';

export interface TopValue {
  value: string;
  count: number;
  pct: number;
}

export interface ColumnProfile {
  column: string;
  inferredType: InferredColumnType;
  totalRows: number;
  nullCount: number;
  nullPct: number;
  distinctCount: number;
  cardinalityPct: number;
  min: number | null;
  max: number | null;
  mean: number | null;
  median: number | null;
  p95: number | null;
  stddev: number | null;
  outlierCount: number;
  minLen: number | null;
  maxLen: number | null;
  topValues: TopValue[];
  anomalies: AnomalyKind[];
}

export interface DatasetProfile {
  rowCount: number;
  columnCount: number;
  columns: ColumnProfile[];
}

const round = (value: number): number => Math.round(value * 1000) / 1000;

function valueType(value: unknown): InferredColumnType {
  if (value === null || value === undefined) return 'null';
  if (typeof value === 'number') return Number.isFinite(value) ? 'number' : 'null';
  if (typeof value === 'boolean') return 'boolean';
  if (value instanceof Date) return 'date';
  if (typeof value === 'object') return 'json';
  const text = String(value).trim();
  if (!text) return 'null';
  if (/^\d{4}-\d{2}-\d{2}(?:[t ].*)?$/i.test(text)) return 'date';
  if (/^[\[{]/.test(text)) {
    try {
      JSON.parse(text);
      return 'json';
    } catch {
      return 'string';
    }
  }
  if (Number.isFinite(Number(text))) return 'number';
  return 'string';
}

function percentile(sorted: number[], fraction: number): number {
  if (sorted.length === 0) return 0;
  const index = Math.max(0, Math.min(sorted.length - 1, Math.ceil(fraction * sorted.length) - 1));
  return sorted[index];
}

function numericStats(values: number[], out: ColumnProfile): void {
  if (values.length === 0) return;
  const sorted = [...values].sort((a, b) => a - b);
  const sum = values.reduce((total, value) => total + value, 0);
  const mean = sum / values.length;
  const variance = values.reduce((total, value) => total + (value - mean) * (value - mean), 0) / values.length;
  const q1 = percentile(sorted, 0.25);
  const q3 = percentile(sorted, 0.75);
  const fence = 1.5 * (q3 - q1);
  out.min = round(sorted[0]);
  out.max = round(sorted[sorted.length - 1]);
  out.mean = round(mean);
  out.median = round(percentile(sorted, 0.5));
  out.p95 = round(percentile(sorted, 0.95));
  out.stddev = round(Math.sqrt(Math.max(0, variance)));
  out.outlierCount = values.filter((value) => value < q1 - fence || value > q3 + fence).length;
}

/** Profile every requested column, including distribution and anomaly flags. */
export function profileDataset(
  columns: string[],
  rows: Record<string, unknown>[],
  topN = 5
): DatasetProfile {
  const names = Array.isArray(columns) ? columns : [];
  const documents = Array.isArray(rows) ? rows : [];
  const limit = Math.max(1, Math.floor(topN));
  const profiles: ColumnProfile[] = names.map((column) => {
    const values = documents.map((row) => (row ? row[column] : undefined));
    const nonNull = values.filter((value) => value !== null && value !== undefined);
    const nullCount = values.length - nonNull.length;
    const types: InferredColumnType[] = [];
    for (const value of nonNull) {
      const type = valueType(value);
      if (types.indexOf(type) < 0) types.push(type);
    }
    const inferredType: InferredColumnType =
      types.length === 0 ? 'null' : types.length === 1 ? types[0] : 'mixed';
    const numericValues = nonNull
      .map((value) => (typeof value === 'number' ? value : Number(String(value).trim())))
      .filter((value) => Number.isFinite(value));
    const stringValues = nonNull.filter((value) => typeof value === 'string').map((value) => String(value));
    const distinct = new Set(nonNull.map((value) => JSON.stringify(value)));
    const counts = new Map<string, number>();
    for (const value of nonNull) {
      const key = typeof value === 'string' ? value : JSON.stringify(value);
      counts.set(key, (counts.get(key) ?? 0) + 1);
    }
    const entries: [string, number][] = [];
    counts.forEach((count, value) => entries.push([value, count]));
    const topValues: TopValue[] = entries
      .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
      .slice(0, limit)
      .map(([value, count]) => ({
        value,
        count,
        pct: values.length === 0 ? 0 : round((count / values.length) * 100),
      }));
    const profile: ColumnProfile = {
      column,
      inferredType,
      totalRows: values.length,
      nullCount,
      nullPct: values.length === 0 ? 0 : round((nullCount / values.length) * 100),
      distinctCount: distinct.size,
      cardinalityPct: values.length === 0 ? 0 : round((distinct.size / values.length) * 100),
      min: null,
      max: null,
      mean: null,
      median: null,
      p95: null,
      stddev: null,
      outlierCount: 0,
      minLen: stringValues.length > 0 ? Math.min(...stringValues.map((value) => value.length)) : null,
      maxLen: stringValues.length > 0 ? Math.max(...stringValues.map((value) => value.length)) : null,
      topValues,
      anomalies: [],
    };
    numericStats(numericValues, profile);
    const anomalies: AnomalyKind[] = [];
    if (profile.nullPct >= 50 && values.length > 0) anomalies.push('high_null');
    if (values.length > 0 && distinct.size <= 1) anomalies.push('constant_value');
    if (profile.outlierCount > 0) anomalies.push('numeric_outliers');
    if (inferredType === 'mixed') anomalies.push('mixed_types');
    profile.anomalies = anomalies;
    return profile;
  });
  return { rowCount: documents.length, columnCount: names.length, columns: profiles };
}
