/** Pure scheduler state helpers and threshold alert evaluator. */

export type AlertOperator = 'gt' | 'gte' | 'lt' | 'lte' | 'eq' | 'non_empty' | 'contains';

export interface AlertRule {
  column: string;
  operator: AlertOperator;
  value?: unknown;
}

export interface ScheduledTask {
  id: string;
  name: string;
  connectionId: string;
  sql: string;
  intervalSeconds: number;
  enabled: boolean;
  alertRule?: AlertRule;
  lastRunAt?: string;
  nextRunAt?: string;
  lastStatus?: string;
}

export interface AlertEvent {
  id: string;
  taskId: string;
  triggeredAt: string;
  reasonCode: string;
  observedValue: unknown;
}

export interface SqlDialectLike {
  quoteIdent: (name: string) => string;
  quoteQualified?: (schema: string, table: string) => string;
}

const MIN_INTERVAL_SECONDS = 5;

/** Compute the next ISO run time, clamping the interval to 5 seconds. */
export function computeNextRunAt(
  lastRunIso: string | null,
  intervalSeconds: number,
  nowMs?: number
): string {
  const parsed = Number(intervalSeconds);
  const seconds = Math.max(
    MIN_INTERVAL_SECONDS,
    Number.isFinite(parsed) ? Math.floor(parsed) : MIN_INTERVAL_SECONDS
  );
  const base = lastRunIso ? Date.parse(lastRunIso) : NaN;
  const anchor = Number.isFinite(base) ? base : typeof nowMs === 'number' ? nowMs : Date.now();
  return new Date(anchor + seconds * 1000).toISOString();
}

/** Whether an enabled task has reached its next run time. */
export function isTaskDue(task: ScheduledTask, nowMs?: number): boolean {
  if (!task || !task.enabled) return false;
  if (!task.nextRunAt) return true;
  const due = Date.parse(task.nextRunAt);
  const now = typeof nowMs === 'number' ? nowMs : Date.now();
  return !Number.isFinite(due) || due <= now;
}

/** Evaluate a threshold rule against result rows. */
export function evaluateAlertRule(
  rule: AlertRule,
  rows: Record<string, unknown>[],
  columns: string[]
): { triggered: boolean; observedValue: unknown; reasonCode: string } {
  if (!rule || !rule.column) {
    return { triggered: false, observedValue: null, reasonCode: 'missing_column' };
  }
  if (columns.length > 0 && columns.indexOf(rule.column) < 0) {
    return { triggered: false, observedValue: null, reasonCode: 'missing_column' };
  }
  const safeRows = Array.isArray(rows) ? rows : [];
  if (rule.operator === 'non_empty') {
    const observed = safeRows.filter((row) => {
      const value = row[rule.column];
      return value !== null && value !== undefined && String(value) !== '';
    }).length;
    return {
      triggered: observed > 0,
      observedValue: observed,
      reasonCode: observed > 0 ? 'non_empty_true' : 'non_empty_false',
    };
  }
  const observed =
    safeRows.length > 0 && safeRows[0] && rule.column in safeRows[0]
      ? safeRows[0][rule.column]
      : null;
  const threshold = rule.value;
  let triggered = false;
  if (rule.operator === 'contains') {
    triggered = String(observed ?? '').indexOf(String(threshold ?? '')) >= 0;
  } else {
    const left = Number(observed);
    const right = Number(threshold);
    const comparable = Number.isFinite(left) && Number.isFinite(right);
    if (rule.operator === 'eq') {
      triggered = comparable ? left === right : String(observed) === String(threshold);
    } else if (comparable) {
      if (rule.operator === 'gt') triggered = left > right;
      if (rule.operator === 'gte') triggered = left >= right;
      if (rule.operator === 'lt') triggered = left < right;
      if (rule.operator === 'lte') triggered = left <= right;
    }
  }
  return {
    triggered,
    observedValue: observed,
    reasonCode: rule.operator + (triggered ? '_true' : '_false'),
  };
}

/** Build a read-only snapshot query for a scheduled backup task. */
export function buildScheduledBackupQuery(
  dialect: SqlDialectLike,
  schema: string,
  table: string
): string {
  if (!schema.trim() || !table.trim()) throw new Error('missing table identifier');
  const target = dialect.quoteQualified
    ? dialect.quoteQualified(schema, table)
    : dialect.quoteIdent(schema) + '.' + dialect.quoteIdent(table);
  return 'SELECT * FROM ' + target + ';';
}
