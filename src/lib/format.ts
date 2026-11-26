import { getLanguage, t, tp } from '@/lib/i18n';

export interface IntervalParts {
  months: number;
  days: number;
  micros: number;
}

export interface IntervalValue {
  __interval: IntervalParts;
}

export function isInterval(value: unknown): value is IntervalValue {
  return (
    typeof value === 'object' &&
    value !== null &&
    '__interval' in (value as Record<string, unknown>)
  );
}

function intervalParts(value: IntervalValue): IntervalParts {
  const raw = value.__interval as Partial<IntervalParts> | undefined;
  return {
    months: Number(raw?.months ?? 0),
    days: Number(raw?.days ?? 0),
    micros: Number(raw?.micros ?? 0),
  };
}

function signed(value: number, unit: string): string {
  return `${value}${unit}`;
}

function formatSeconds(micros: number): string {
  const sign = micros < 0 ? '-' : '';
  const abs = Math.abs(micros);
  const whole = Math.floor(abs / 1_000_000);
  const fraction = abs % 1_000_000;
  if (fraction === 0) return `${sign}${whole}`;
  const digits = fraction.toString().padStart(6, '0').replace(/0+$/, '');
  return `${sign}${whole}.${digits}`;
}

/** Locale-neutral ISO-8601 representation used for SQL literals, copy and export. */
export function intervalToIso(value: unknown): string {
  if (!isInterval(value)) return String(value ?? '');
  const { months, days, micros } = intervalParts(value);
  const dateParts: string[] = [];
  if (months) dateParts.push(signed(months, 'M'));
  if (days) dateParts.push(signed(days, 'D'));

  const timeParts: string[] = [];
  const abs = Math.abs(micros);
  const hours = Math.floor(abs / 3_600_000_000);
  const minutes = Math.floor((abs % 3_600_000_000) / 60_000_000);
  const seconds = abs % 60_000_000;
  if (hours) timeParts.push(signed(micros < 0 ? -hours : hours, 'H'));
  if (minutes) timeParts.push(signed(micros < 0 ? -minutes : minutes, 'M'));
  if (seconds) {
    timeParts.push(`${formatSeconds(micros < 0 ? -seconds : seconds)}S`);
  }

  if (dateParts.length === 0 && timeParts.length === 0) return 'PT0S';
  const date = dateParts.length > 0 ? dateParts.join('') : '0D';
  return `P${date}${timeParts.length > 0 ? `T${timeParts.join('')}` : ''}`;
}

/** Humanized interval, phrased through the active locale's catalogs. */
export function formatInterval(value: unknown): string {
  if (!isInterval(value)) return String(value ?? '');
  const { months, days, micros } = intervalParts(value);
  const parts: string[] = [];

  if (months !== 0) parts.push(tp('format.months', months, { count: months }));
  if (days !== 0) parts.push(tp('format.days', days, { count: days }));

  const abs = Math.abs(micros);
  const hours = Math.floor(abs / 3_600_000_000);
  const minutes = Math.floor((abs % 3_600_000_000) / 60_000_000);
  const secondsMicros = abs % 60_000_000;
  const sign = micros < 0 ? -1 : 1;
  if (hours) parts.push(tp('format.hours', sign * hours, { count: sign * hours }));
  if (minutes) parts.push(tp('format.minutes', sign * minutes, { count: sign * minutes }));
  if (secondsMicros) {
    const seconds = Number(formatSeconds(sign * secondsMicros));
    parts.push(tp('format.seconds', seconds, { count: seconds }));
  }

  return parts.length > 0 ? parts.join(' ') : t('format.zeroInterval');
}

/** Plain-text display of a cell value; intervals are localized, JSON is compact. */
export function displayText(value: unknown): string {
  if (value === null || value === undefined) return 'NULL';
  if (isInterval(value)) return formatInterval(value);
  if (typeof value === 'object') return JSON.stringify(value);
  if (typeof value === 'boolean') return value ? 'true' : 'false';
  return String(value);
}

/** Neutral value for clipboard/export: intervals become ISO-8601 strings. */
export function neutralValue(value: unknown): unknown {
  if (isInterval(value)) return intervalToIso(value);
  if (Array.isArray(value)) return value.map((item) => neutralValue(item));
  return value;
}

export function neutralRow(row: Record<string, unknown>): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(row)) out[key] = neutralValue(value);
  return out;
}

export function formatRelativeTime(ts: number): string {
  const diff = Date.now() - ts;
  if (diff < 60_000) return t('format.justNow');
  if (diff < 3_600_000) {
    const minutes = Math.floor(diff / 60_000);
    return tp('format.minutesAgo', minutes, { count: minutes });
  }
  if (diff < 86_400_000) {
    const hours = Math.floor(diff / 3_600_000);
    return tp('format.hoursAgo', hours, { count: hours });
  }
  return new Date(ts).toLocaleDateString(getLanguage() === 'vi' ? 'vi-VN' : 'en-US');
}

export function formatCompactNumber(value: number): string {
  return new Intl.NumberFormat(getLanguage() === 'vi' ? 'vi-VN' : 'en-US', {
    notation: 'compact',
    maximumFractionDigits: 1,
  }).format(value);
}

export function formatNumber(value: number): string {
  return new Intl.NumberFormat(getLanguage() === 'vi' ? 'vi-VN' : 'en-US').format(value);
}
