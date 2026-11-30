/** Pure PII column detection and value masking for query result grids. */

export type PiiCategory = 'email' | 'phone' | 'credential' | 'national_id' | 'financial';

export interface MaskOptions {
  unmaskedColumns?: string[];
  unmaskedCells?: string[];
}

const REDACTED = '[redacted]';

const PATTERNS: { category: PiiCategory; pattern: RegExp }[] = [
  { category: 'email', pattern: /(^|[_-])(email|e_mail|mail)([_-]|$)/i },
  { category: 'phone', pattern: /(^|[_-])(phone|mobile|tel|telephone|sdt)([_-]|$)/i },
  {
    category: 'credential',
    pattern: /(^|[_-])(password|passwd|pwd|token|secret|api_?key|credential|auth)([_-]|$)/i,
  },
  {
    category: 'national_id',
    pattern: /(^|[_-])(cccd|ssn|national_?id|citizen_?id|cmnd)([_-]|$)/i,
  },
  {
    category: 'financial',
    pattern: /(^|[_-])(salary|income|card|card_?number|iban|account_?number)([_-]|$)/i,
  },
];

/** Map source column names to a PII category using lowercase technical keys. */
export function detectSensitiveColumns(columns: string[]): Record<string, PiiCategory> {
  const detected: Record<string, PiiCategory> = {};
  for (const column of Array.isArray(columns) ? columns : []) {
    if (typeof column !== 'string' || !column.trim()) continue;
    for (const entry of PATTERNS) {
      if (entry.pattern.test(column.trim())) {
        detected[column] = entry.category;
        break;
      }
    }
  }
  return detected;
}

function tail(value: string, keep = 4): string {
  const digits = value.replace(/\D/g, '');
  const suffix = (digits || value).slice(-keep);
  return '*'.repeat(Math.max(0, Math.min(8, (digits || value).length - suffix.length))) + suffix;
}

/** Mask one value according to its detected PII category. */
export function maskCellValue(value: unknown, category: PiiCategory): string {
  if (value === null || value === undefined) return '';
  const text = typeof value === 'object' ? JSON.stringify(value) : String(value);
  if (category === 'email') {
    const at = text.lastIndexOf('@');
    if (at <= 0) return REDACTED;
    return text.slice(0, 1) + '***@' + text.slice(at + 1);
  }
  if (category === 'credential') return REDACTED;
  return tail(text);
}

/** Mask detected columns while preserving explicitly unmasked columns/cells. */
export function maskResultRows(
  columns: string[],
  rows: Record<string, unknown>[],
  options: MaskOptions = {}
): Record<string, unknown>[] {
  const detected = detectSensitiveColumns(columns);
  const unmaskedColumns = options.unmaskedColumns ?? [];
  const unmaskedCells = options.unmaskedCells ?? [];
  return (Array.isArray(rows) ? rows : []).map((row, index) => {
    const next: Record<string, unknown> = { ...row };
    for (const [column, category] of Object.entries(detected)) {
      if (unmaskedColumns.includes(column) || unmaskedCells.includes(`${index}:${column}`)) continue;
      if (column in next) next[column] = maskCellValue(next[column], category);
    }
    return next;
  });
}
