/** Pure, sandboxed row/column transformation pipeline. */

export type TransformStepKind =
  | 'trim'
  | 'uppercase'
  | 'lowercase'
  | 'replace'
  | 'coalesce'
  | 'round'
  | 'multiply'
  | 'concat'
  | 'filter_eq'
  | 'filter_contains'
  | 'expr';

export interface TransformRule {
  id: string;
  kind: TransformStepKind;
  column: string;
  targetColumn?: string;
  value?: string | number;
  from?: string;
  to?: string;
  enabled?: boolean;
}

export interface TransformResult {
  columns: string[];
  rows: Record<string, unknown>[];
  modifiedCells: number;
  filteredOut: number;
  errors: string[];
}

const FORBIDDEN = [
  'window', 'document', 'globalThis', 'self', 'process', 'require', 'import', 'fetch',
  'XMLHttpRequest', 'WebSocket', 'localStorage', 'sessionStorage', 'eval', 'Function',
  'constructor', '__proto__', 'prototype',
];
const MAX_EXPRESSION_LENGTH = 512;

/** Reject sandbox escapes and oversized expressions. */
export function validateTransformExpression(expr: string): { valid: boolean; reason?: string } {
  if (typeof expr !== 'string' || !expr.trim()) return { valid: false, reason: 'empty expression' };
  if (expr.length > MAX_EXPRESSION_LENGTH) return { valid: false, reason: 'expression too long' };
  const boundary = '[^' + 'a-z0-9_' + '$' + ']';
  for (const token of FORBIDDEN) {
    const escaped = token.split('$').join('\\$');
    const pattern = new RegExp('(^|' + boundary + ')' + escaped + '(' + boundary + '|$)', 'i');
    if (pattern.test(expr)) return { valid: false, reason: 'forbidden token: ' + token };
  }
  return { valid: true };
}

interface ExprToken {
  type: 'number' | 'string' | 'identifier' | 'operator' | 'paren';
  text: string;
}

function tokenizeExpression(expr: string): ExprToken[] {
  const out: ExprToken[] = [];
  let i = 0;
  while (i < expr.length) {
    const char = expr[i];
    if (/\s/.test(char)) {
      i++;
      continue;
    }
    if (char === "'" || char === '"') {
      const quote = char;
      let text = '';
      i++;
      while (i < expr.length && expr[i] !== quote) {
        if (expr[i] === '\\' && i + 1 < expr.length) i++;
        text += expr[i];
        i++;
      }
      if (i >= expr.length) throw new Error('unterminated string');
      i++;
      out.push({ type: 'string', text });
      continue;
    }
    if (/[0-9.]/.test(char)) {
      let text = '';
      while (i < expr.length && /[0-9.]/.test(expr[i])) {
        text += expr[i];
        i++;
      }
      out.push({ type: 'number', text });
      continue;
    }
    if (/[A-Za-z_$]/.test(char)) {
      let text = '';
      while (i < expr.length && /[A-Za-z0-9_$.]/.test(expr[i])) {
        text += expr[i];
        i++;
      }
      out.push({ type: 'identifier', text });
      continue;
    }
    if (char === '(' || char === ')') {
      out.push({ type: 'paren', text: char });
      i++;
      continue;
    }
    const two = expr.slice(i, i + 2);
    if (['===', '!==', '>=', '<=', '&&', '||'].indexOf(two) >= 0) {
      out.push({ type: 'operator', text: two });
      i += 2;
      continue;
    }
    if ('+-*/><?:!'.indexOf(char) >= 0) {
      out.push({ type: 'operator', text: char });
      i++;
      continue;
    }
    throw new Error('unexpected token');
  }
  return out;
}

function evalExpression(expr: string, row: Record<string, unknown>): unknown {
  const tokens = tokenizeExpression(expr);
  let at = 0;
  const peek = (): ExprToken | undefined => tokens[at];
  const take = (text: string): boolean => {
    if (peek()?.text === text) {
      at++;
      return true;
    }
    return false;
  };
  const parsePrimary = (): unknown => {
    const token = peek();
    if (!token) throw new Error('missing operand');
    if (take('(')) {
      const value = parseTernary();
      if (!take(')')) throw new Error('missing parenthesis');
      return value;
    }
    at++;
    if (token.type === 'number') {
      const value = Number(token.text);
      if (!Number.isFinite(value)) throw new Error('invalid number');
      return value;
    }
    if (token.type === 'string') return token.text;
    if (token.type === 'identifier') {
      const parts = token.text.split('.');
      if (parts[0] !== 'row' || parts.length !== 2) throw new Error('only row fields allowed');
      return row[parts[1]];
    }
    throw new Error('invalid operand');
  };
  const parseMultiplicative = (): unknown => {
    let value = parsePrimary();
    while (peek()?.text === '*' || peek()?.text === '/') {
      const op = take('*') ? '*' : '/';
      const right = Number(parsePrimary());
      value = op === '*' ? Number(value) * right : Number(value) / right;
    }
    return value;
  };
  const parseAdditive = (): unknown => {
    let value = parseMultiplicative();
    while (peek()?.text === '+' || peek()?.text === '-') {
      const op = take('+') ? '+' : '-';
      const right = parseMultiplicative();
      if (op === '+' && (typeof value === 'string' || typeof right === 'string')) {
        value = String(value) + String(right);
      } else {
        value = Number(value) + (op === '+' ? Number(right) : -Number(right));
      }
    }
    return value;
  };
  const parseRelational = (): unknown => {
    let value = parseAdditive();
    while (['>', '<', '>=', '<='].indexOf(peek()?.text ?? '') >= 0) {
      const op = peek()?.text ?? '';
      at++;
      const right = parseAdditive();
      if (op === '>') value = Number(value) > Number(right);
      if (op === '<') value = Number(value) < Number(right);
      if (op === '>=') value = Number(value) >= Number(right);
      if (op === '<=') value = Number(value) <= Number(right);
    }
    return value;
  };
  const parseEquality = (): unknown => {
    let value = parseRelational();
    while (peek()?.text === '===' || peek()?.text === '!==') {
      const op = take('===') ? '===' : '!==';
      const right = parseRelational();
      value = op === '===' ? value === right : value !== right;
    }
    return value;
  };
  const parseAnd = (): unknown => {
    let value = parseEquality();
    while (peek()?.text === '&&') {
      take('&&');
      const right = parseEquality();
      value = Boolean(value) && Boolean(right);
    }
    return value;
  };
  const parseOr = (): unknown => {
    let value = parseAnd();
    while (peek()?.text === '||') {
      take('||');
      const right = parseAnd();
      value = Boolean(value) || Boolean(right);
    }
    return value;
  };
  const parseTernary = (): unknown => {
    const condition = parseOr();
    if (take('?')) {
      const truthy = parseTernary();
      if (!take(':')) throw new Error('missing colon');
      const falsy = parseTernary();
      return condition ? truthy : falsy;
    }
    return condition;
  };
  const result = parseTernary();
  if (at < tokens.length) throw new Error('trailing tokens');
  return result;
}

const textOf = (value: unknown): string =>
  value === null || value === undefined ? '' : typeof value === 'object' ? JSON.stringify(value) : String(value);

/** Execute a bounded, non-mutating transformation pipeline. */
export function applyTransformPipeline(
  columns: string[],
  rows: Record<string, unknown>[],
  rules: TransformRule[],
  maxRows = 10000
): TransformResult {
  const names = [...(Array.isArray(columns) ? columns : [])];
  const source = Array.isArray(rows) ? rows : [];
  const limit = Math.max(0, Math.min(100000, Math.floor(maxRows)));
  const active = (Array.isArray(rules) ? rules : []).filter((rule) => rule && rule.enabled !== false);
  const errors: string[] = [];
  let modifiedCells = 0;
  let filteredOut = 0;
  const output: Record<string, unknown>[] = [];

  for (const row of source.slice(0, limit)) {
    const next: Record<string, unknown> = { ...row };
    let keep = true;
    for (const rule of active) {
      if (!rule.column || !(rule.column in next)) {
        if (rule.kind !== 'expr') continue;
      }
      const before = next[rule.column];
      switch (rule.kind) {
        case 'trim':
          next[rule.column] = textOf(before).trim();
          break;
        case 'uppercase':
          next[rule.column] = textOf(before).toUpperCase();
          break;
        case 'lowercase':
          next[rule.column] = textOf(before).toLowerCase();
          break;
        case 'replace':
          next[rule.column] = textOf(before).split(String(rule.from ?? '')).join(String(rule.to ?? ''));
          break;
        case 'coalesce':
          if (before === null || before === undefined || textOf(before) === '') next[rule.column] = rule.value ?? '';
          break;
        case 'round': {
          const numeric = Number(before);
          if (!Number.isFinite(numeric)) {
            errors.push('non numeric round input');
            break;
          }
          next[rule.column] = Math.round(numeric);
          break;
        }
        case 'multiply': {
          const numeric = Number(before) * Number(rule.value ?? 1);
          if (!Number.isFinite(numeric)) {
            errors.push('non numeric multiply input');
            break;
          }
          next[rule.column] = numeric;
          break;
        }
        case 'concat': {
          const suffix = String(rule.value ?? '');
          const extra = suffix.charAt(0) === '$' ? next[suffix.slice(1)] : suffix;
          next[rule.column] = textOf(before) + textOf(extra);
          break;
        }
        case 'filter_eq':
          keep = textOf(before) === textOf(rule.value);
          break;
        case 'filter_contains':
          keep = textOf(before).indexOf(textOf(rule.value)) >= 0;
          break;
        case 'expr': {
          const check = validateTransformExpression(String(rule.value ?? ''));
          if (!check.valid) {
            errors.push(check.reason ?? 'invalid expression');
            break;
          }
          try {
            const value = evalExpression(String(rule.value), next);
            const target = rule.targetColumn ?? rule.column;
            next[target] = value;
            if (names.indexOf(target) < 0) names.push(target);
          } catch (err) {
            errors.push(err instanceof Error ? err.message : 'expression failed');
          }
          break;
        }
      }
      if (before !== next[rule.column]) modifiedCells++;
    }
    if (keep) output.push(next);
    else filteredOut++;
  }
  const uniqueErrors: string[] = [];
  for (const message of errors) if (uniqueErrors.indexOf(message) < 0) uniqueErrors.push(message);
  return { columns: names, rows: output, modifiedCells, filteredOut, errors: uniqueErrors };
}

export interface TransformPreset {
  name: string;
  rule: TransformRule;
}

export const BUILTIN_TRANSFORM_PRESETS: TransformPreset[] = [
  { name: 'trim whitespace', rule: { id: 'preset-trim', kind: 'trim', column: '' } },
  { name: 'normalize email lowercase', rule: { id: 'preset-email', kind: 'lowercase', column: 'email' } },
  { name: 'round currency', rule: { id: 'preset-round', kind: 'round', column: 'amount' } },
  { name: 'filter non null', rule: { id: 'preset-filter', kind: 'filter_eq', column: 'status', value: 'active' } },
];
