import { t } from '@/lib/i18n';

const BOOL_OIDS = [16];
const NUMERIC_OIDS = [20, 21, 23, 26, 700, 701, 790, 1700];
const JSON_OIDS = [114, 3802];
const DATE_TIME_OIDS = [1082, 1083, 1114, 1184, 1266, 600, 601, 702, 703, 1969];

export function isBoolOid(oid: number): boolean {
  return BOOL_OIDS.includes(oid);
}

export function isNumericOid(oid: number): boolean {
  return NUMERIC_OIDS.includes(oid);
}

export function isJsonOid(oid: number): boolean {
  return JSON_OIDS.includes(oid);
}

export function isDateTimeOid(oid: number): boolean {
  return DATE_TIME_OIDS.includes(oid);
}

/** Colored dot for a PostgreSQL type family; null renders no dot. */
export function typeDotColor(oid: number): string | null {
  if (isBoolOid(oid)) return '#3b82f6';
  if (isNumericOid(oid)) return '#8b5cf6';
  if (oid === 25 || oid === 1043) return '#64748b';
  if (isJsonOid(oid)) return '#f97316';
  if (oid === 17) return '#14b8a6';
  if (isDateTimeOid(oid)) return '#22c55e';
  return null;
}

export function typeLabel(oid: number): string {
  if (isBoolOid(oid)) return t('format.typeLabels.boolean');
  if (isNumericOid(oid)) return t('format.typeLabels.numeric');
  if (isJsonOid(oid)) return t('format.typeLabels.json');
  if (oid === 25 || oid === 1043) return t('format.typeLabels.text');
  if (oid === 17) return t('format.typeLabels.bytea');
  if (isDateTimeOid(oid)) return t('format.typeLabels.dateTime');
  return t('format.typeLabels.unknown', { oid });
}
