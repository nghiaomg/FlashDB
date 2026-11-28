import type { QueryField } from '@/types';
import { bridge } from '@/lib/bridge';
import { neutralRow, neutralValue } from '@/lib/format';

type FieldLike = QueryField | string;

function fieldName(field: FieldLike): string {
  return typeof field === 'string' ? field : field.name;
}

export function rowsToCsv(rows: Record<string, unknown>[], fields: FieldLike[]): string {
  if (rows.length === 0 && fields.length === 0) return '';
  const cols = fields.length > 0 ? fields.map(fieldName) : Object.keys(rows[0] ?? {});
  const header = cols.map(csvEscape).join(',');
  const body = rows
    .map((row) => cols.map((column) => csvEscape(neutralValue(row[column]))).join(','))
    .join('\r\n');
  return body ? `${header}\r\n${body}` : header;
}

// Spreadsheet applications evaluate cells beginning with these characters as formulas.
// Prefixing with an apostrophe forces the value to be treated as text on import.
const CSV_FORMULA_START = /^[=+\-@\t\r]/;

function csvNeutralize(text: string): string {
  return CSV_FORMULA_START.test(text) ? `'${text}` : text;
}

function csvEscape(value: unknown): string {
  if (value === null || value === undefined) return '';
  const text = typeof value === 'object' ? JSON.stringify(value) : String(value);
  const safe = csvNeutralize(text);
  if (/[",\r\n]/.test(safe)) return `"${safe.replace(/"/g, '""')}"`;
  return safe;
}

export function rowsToJson(rows: Record<string, unknown>[]): string {
  return JSON.stringify(rows.map(neutralRow), null, 2);
}

export async function saveTextFile(
  fileName: string,
  content: string,
  mimeType = 'text/plain;charset=utf-8'
): Promise<{ ok: boolean; canceled?: boolean; error?: string }> {
  return bridge.saveTextFile(fileName, content, mimeType);
}

export async function exportCsv(
  fileName: string,
  rows: Record<string, unknown>[],
  fields: FieldLike[]
): Promise<void> {
  await saveTextFile(fileName, rowsToCsv(rows, fields), 'text/csv;charset=utf-8');
}

export async function exportJson(
  fileName: string,
  rows: Record<string, unknown>[]
): Promise<void> {
  await saveTextFile(fileName, rowsToJson(rows), 'application/json;charset=utf-8');
}
