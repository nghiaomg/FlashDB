export interface ColumnStats {
  total: number;
  nonNull: number;
  nulls: number;
  numericCount: number;
  min: number | null;
  max: number | null;
  sum: number | null;
  avg: number | null;
}

function numericValue(value: unknown): number | null {
  if (typeof value === 'number') return Number.isFinite(value) ? value : null;
  if (typeof value === 'string') {
    const trimmed = value.trim();
    if (!trimmed) return null;
    const parsed = Number(trimmed);
    return Number.isFinite(parsed) ? parsed : null;
  }
  return null;
}

export function computeColumnStats(
  rows: Record<string, unknown>[],
  columnName: string
): ColumnStats {
  let total = 0;
  let nonNull = 0;
  let nulls = 0;
  let numericCount = 0;
  let min: number | null = null;
  let max: number | null = null;
  let sum = 0;

  for (const row of rows ?? []) {
    total++;
    const value = row?.[columnName];
    if (value === null || value === undefined) {
      nulls++;
      continue;
    }
    nonNull++;
    const numeric = numericValue(value);
    if (numeric === null) continue;
    numericCount++;
    sum += numeric;
    if (min === null || numeric < min) min = numeric;
    if (max === null || numeric > max) max = numeric;
  }

  const safeSum = numericCount === 0 || !Number.isFinite(sum) ? null : sum;
  const rawAvg = numericCount > 0 && safeSum !== null ? safeSum / numericCount : null;
  return {
    total,
    nonNull,
    nulls,
    numericCount,
    min,
    max,
    sum: safeSum,
    avg: rawAvg !== null && Number.isFinite(rawAvg) ? rawAvg : null,
  };
}

function markdownCell(value: unknown): string {
  if (value === null || value === undefined) return 'NULL';
  if (value instanceof Date) return value.toISOString();
  const raw = typeof value === 'object' ? JSON.stringify(value) : String(value);
  return raw.replace(/\r\n?/g, ' ').replace(/\n/g, ' ').replace(/\|/g, '\\|');
}

export function formatResultsAsMarkdown(
  columns: { name: string }[],
  rows: Record<string, unknown>[],
  maxRows = 100
): string {
  const names = (columns ?? []).map((column) => column.name);
  if (names.length === 0) return '';

  const header = `| ${names.map(markdownCell).join(' | ')} |`;
  const separator = `| ${names.map(() => '---').join(' | ')} |`;
  const limit = Math.max(0, Math.floor(Number(maxRows) || 0));
  const data = (rows ?? [])
    .slice(0, limit)
    .map((row) => `| ${names.map((name) => markdownCell(row?.[name])).join(' | ')} |`);

  return [header, separator, ...data].join('\n');
}
