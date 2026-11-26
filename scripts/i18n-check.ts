/**
 * Catalog + hardcoded-text check for the FlashPostgre renderer.
 *
 * Validates that:
 *  - the English and Vietnamese catalogs expose the same keys, with no empty
 *    values and well-formed plural pairs;
 *  - every literal `t()` / `tp()` key exists (and every dynamic key prefix
 *    matches at least one key);
 *  - every catalog key is still referenced somewhere in `src/`;
 *  - no user-facing English is hardcoded anywhere in `src/`, in Svelte scripts,
 *    templates, attributes, or plain modules. SQL statements, translation keys,
 *    MIME types, style strings and allowlisted proper nouns are not prose.
 *
 * The scanner closes four known leak shapes, and re-plants each one in a
 * self-test on every run so the check cannot silently degrade:
 *   1. a Svelte text node;
 *   2. a user-facing attribute;
 *   3. a plain module string;
 *   4. a `--` comment header (which alone must not pass for SQL).
 */

import * as fs from 'node:fs';
import * as path from 'node:path';
import { fileURLToPath } from 'node:url';
import { en } from '../src/lib/i18n/en';
import { vi } from '../src/lib/i18n/vi';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const srcDir = path.join(root, 'src');

const CATALOG_FILES = new Set([
  path.join(srcDir, 'lib', 'i18n', 'en.ts'),
  path.join(srcDir, 'lib', 'i18n', 'vi.ts'),
]);
const GENERATED_FILES = new Set([path.join(srcDir, 'version.ts')]);
/** The i18n infrastructure owns the catalogs and the canonical backend sentences. */
const INFRA_FILES = new Set([path.join(srcDir, 'lib', 'i18n', 'index.ts')]);

const errors: string[] = [];

function rel(file: string): string {
  return path.relative(root, file).replace(/\\/g, '/');
}

// ── Catalog shape ─────────────────────────────────────────────────────

interface Catalog {
  strings: Map<string, string>;
  plurals: Map<string, { one: string; other: string }>;
  keys: Set<string>;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function flattenCatalog(node: unknown, prefix: string, out: Catalog): void {
  if (typeof node === 'string') {
    if (!node.trim()) errors.push(`catalog: empty value at ${prefix}`);
    out.strings.set(prefix, node);
    out.keys.add(prefix);
    return;
  }
  if (!isRecord(node)) {
    errors.push(`catalog: non-string value at ${prefix}`);
    return;
  }
  const entries = Object.entries(node);
  const hasPluralKeys = entries.some(([key]) => key === 'one' || key === 'other');
  if (hasPluralKeys) {
    const extra = entries.find(([key]) => key !== 'one' && key !== 'other');
    if (extra) {
      errors.push(`catalog: malformed plural at ${prefix} (unexpected "${extra[0]}")`);
      return;
    }
    const one = node.one;
    const other = node.other;
    if (typeof one !== 'string' || typeof other !== 'string') {
      errors.push(`catalog: malformed plural at ${prefix} (needs "one" and "other" strings)`);
      return;
    }
    if (!one.trim() || !other.trim()) errors.push(`catalog: empty plural at ${prefix}`);
    out.plurals.set(prefix, { one, other });
    out.keys.add(`${prefix}.one`);
    out.keys.add(`${prefix}.other`);
    return;
  }
  for (const [key, value] of entries) {
    flattenCatalog(value, prefix ? `${prefix}.${key}` : key, out);
  }
}

const enCatalog: Catalog = { strings: new Map(), plurals: new Map(), keys: new Set() };
const viCatalog: Catalog = { strings: new Map(), plurals: new Map(), keys: new Set() };
flattenCatalog(en, '', enCatalog);
flattenCatalog(vi, '', viCatalog);

for (const key of enCatalog.keys) {
  if (!viCatalog.keys.has(key)) errors.push(`catalog: missing in vi: ${key}`);
}
for (const key of viCatalog.keys) {
  if (!enCatalog.keys.has(key)) errors.push(`catalog: extra in vi: ${key}`);
}

// ── Source files ──────────────────────────────────────────────────────

interface SourceFile {
  path: string;
  relative: string;
  content: string;
}

function walk(dir: string): string[] {
  const out: string[] = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) out.push(...walk(full));
    else if (/\.(ts|svelte)$/.test(entry.name)) out.push(full);
  }
  return out;
}

const allFiles: SourceFile[] = walk(srcDir).map((file) => ({
  path: file,
  relative: rel(file),
  content: fs.readFileSync(file, 'utf-8'),
}));

// ── Key references ────────────────────────────────────────────────────

const keyReferenceFiles = allFiles.filter((file) => !CATALOG_FILES.has(file.path));

const literalKeyRe = /\b(t|tp)\(\s*(['"`])([^'"`$]+)\2/g;
const dynamicPrefixRe = /\b(?:t|tp)\(\s*`([^`$]*)\$\{/g;

const directKeys = new Map<string, string>();
const dynamicPrefixes = new Set<string>();

for (const file of keyReferenceFiles) {
  for (const match of file.content.matchAll(literalKeyRe)) {
    const key = match[3];
    directKeys.set(key, file.relative);
  }
  for (const match of file.content.matchAll(dynamicPrefixRe)) {
    if (match[1]) dynamicPrefixes.add(match[1]);
  }
}

for (const [key, where] of directKeys) {
  const isPluralUse = keyReferenceUsesPlural(where, key);
  if (isPluralUse) {
    if (!enCatalog.plurals.has(key)) {
      errors.push(`${where}: tp("${key}") is not a plural catalog entry`);
    }
    continue;
  }
  if (!enCatalog.strings.has(key)) {
    if (enCatalog.plurals.has(key)) {
      errors.push(`${where}: t("${key}") refers to a plural entry; use tp()`);
    } else {
      errors.push(`${where}: t("${key}") is not defined in the catalog`);
    }
  }
}

function keyReferenceUsesPlural(fileName: string, key: string): boolean {
  const file = allFiles.find((item) => item.relative === fileName);
  if (!file) return false;
  const escaped = key.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  return new RegExp(`\\btp\\(\\s*['"\`]${escaped}['"\`]`).test(file.content);
}

for (const prefix of dynamicPrefixes) {
  const matches = [...enCatalog.keys].some((key) => key.startsWith(prefix));
  if (!matches) errors.push(`dynamic t(\`${prefix}\${…}\`) matches no catalog keys`);
}

// Every key must still be referenced: exact literal anywhere in the source
// minus the catalogs, a plural base, or a dynamic prefix.
const keyLikeRe = /\b[a-z][A-Za-z0-9_]*(?:\.[A-Za-z0-9_]+)+\b/g;
const sourceCorpus = keyReferenceFiles.map((file) => file.content).join('\n');
const referenced = new Set<string>();
for (const match of sourceCorpus.matchAll(keyLikeRe)) referenced.add(match[0]);

function isKeyReferenced(key: string): boolean {
  if (referenced.has(key)) return true;
  const plural = /^(.*)\.(one|other)$/.exec(key);
  if (plural && referenced.has(plural[1])) return true;
  for (const prefix of dynamicPrefixes) {
    if (key.startsWith(prefix)) return true;
  }
  // A referenced namespace (e.g. `snippets.starters` built from a runtime key)
  // covers its descendants.
  for (const ref of referenced) {
    if (ref.includes('.') && key.startsWith(`${ref}.`)) return true;
  }
  return false;
}

for (const key of enCatalog.keys) {
  if (!isKeyReferenced(key)) errors.push(`catalog: unused key: ${key}`);
}

// ── Hardcoded prose scanner ───────────────────────────────────────────

const ALLOWED_EXACT = new Set([
  // proper nouns / product names
  'FlashPostgre',
  'PostgreSQL',
  'MySQL',
  'MariaDB',
  'DuckDB',
  'SQLite',
  'Tauri',
  'Svelte',
  'Vite',
  'Node',
  'Electron',
  // short language/format badges
  'EN',
  'VI',
  'SQL',
  'JSON',
  'CSV',
  'PK',
  'NULL',
  // canonical backend sentences mapped by te(); the catalog owns the UI copy
  'Database layer is only available in the desktop app.',
  'No active connection. Connect first.',
  'Connection profile not found',
  'Connection failed',
  // PostgreSQL EXPLAIN plan field vocabulary, rendered verbatim
  'Node Type',
  'Total Cost',
  'Startup Cost',
  'Plan Rows',
  'Plan Width',
  'Relation Name',
  'Index Name',
  // keyboard / event / SQL tokens that legitimately appear as bare strings
  'Enter',
  'Escape',
  'Backspace',
  'Tab',
  'Shift',
  'Control',
  'Alt',
  'Meta',
  'Delete',
  'Insert',
  'Home',
  'End',
  'PageUp',
  'PageDown',
  'ArrowUp',
  'ArrowDown',
  'ArrowLeft',
  'ArrowRight',
]);

const TECHNICAL_WORDS = new Set([
  // SQL keywords / type names
  'SELECT',
  'INSERT',
  'UPDATE',
  'DELETE',
  'CREATE',
  'ALTER',
  'DROP',
  'TRUNCATE',
  'WITH',
  'EXPLAIN',
  'ANALYZE',
  'VACUUM',
  'GRANT',
  'REVOKE',
  'BEGIN',
  'COMMIT',
  'ROLLBACK',
  'COPY',
  'CALL',
  'MERGE',
  'PRAGMA',
  'SHOW',
  'DESCRIBE',
  'FROM',
  'WHERE',
  'FOR',
  'EACH',
  'TABLE',
  'INTO',
  'SET',
  'JOIN',
  'INNER',
  'LEFT',
  'RIGHT',
  'FULL',
  'OUTER',
  'CROSS',
  'VALUES',
  'INDEX',
  'TRIGGER',
  'EXTENSION',
  'DATABASE',
  'SCHEMA',
  'COLUMN',
  'RETURNING',
  'USING',
  'GROUP',
  'ORDER',
  'BY',
  'LIMIT',
  'OFFSET',
  'PRIMARY',
  'FOREIGN',
  'KEY',
  'REFERENCES',
  'UNIQUE',
  'CHECK',
  'CONSTRAINT',
  'CASCADE',
  'RESTRICT',
  'DEFAULT',
  'IF',
  'EXISTS',
  'NOT',
  'NULL',
  'TRUE',
  'FALSE',
  'AND',
  'OR',
  'LIKE',
  'ILIKE',
  'IN',
  'BETWEEN',
  'IS',
  'AS',
  'ON',
  'ASC',
  'DESC',
  'BEFORE',
  'AFTER',
  'INSTEAD',
  'OF',
  'ROW',
  'STATEMENT',
  'BASE',
  'VIEW',
  'NOW',
  'CURRENT_TIMESTAMP',
  'CURRENT_DATE',
  'CURRENT_TIME',
  // type/format abbreviations
  'UUID',
  'TEXT',
  'INTEGER',
  'INT',
  'BIGINT',
  'SMALLINT',
  'BOOLEAN',
  'JSONB',
  'TIMESTAMP',
  'TIMESTAMPTZ',
  'DATE',
  'TIME',
  'NUMERIC',
  'DECIMAL',
  'VARCHAR',
  'SERIAL',
  'BIGSERIAL',
  'BYTEA',
  'INET',
  'CITEXT',
  'TSVECTOR',
  'INTERVAL',
  'TLS',
  'SSL',
  'URL',
  'URI',
  'IPC',
  'UI',
  'API',
  'HTTP',
  'HTTPS',
]);

const SQL_PRIMARY =
  /\b(SELECT|INSERT|UPDATE|DELETE|CREATE|ALTER|DROP|TRUNCATE|WITH|EXPLAIN|VACUUM|ANALYZE|GRANT|REVOKE|BEGIN|COMMIT|ROLLBACK|COPY|CALL|MERGE|PRAGMA|SHOW|DESCRIBE)\b/;
const SQL_SECONDARY =
  /\b(FROM|WHERE|TABLE|INTO|SET|JOIN|VALUES|INDEX|TRIGGER|EXTENSION|DATABASE|SCHEMA|COLUMN|RETURNING|USING|GROUP BY|ORDER BY|LIMIT|OFFSET|PRIMARY KEY)\b/;

function looksSql(value: string): boolean {
  return SQL_PRIMARY.test(value) && (SQL_SECONDARY.test(value) || /[;()]/.test(value));
}

function looksUserFacing(value: string): boolean {
  const trimmed = value.trim();
  if (!trimmed || !/\p{L}/u.test(trimmed)) return false;
  if (ALLOWED_EXACT.has(trimmed)) return false;
  if (/^--/.test(trimmed)) return !looksSql(trimmed);
  if (trimmed.startsWith('#') || trimmed.includes('://')) return false;
  // SVG path data (Icon.svelte) is geometry, not prose.
  if (/^[Mm]-?\d[\d.,\sMmLlHhVvCcSsQqTtAaZz-]*$/.test(trimmed)) return false;
  if (/(var\(--|rgba?\(|hsla?\(|\d+px\b|font-family|backdrop-filter|box-shadow)/.test(trimmed)) {
    return false;
  }
  if (trimmed.includes(':') && (trimmed.includes(';') || trimmed.includes('px'))) return false;
  if (/^[a-z0-9_./:@%+{}()\-\\\s]+$/u.test(trimmed)) return false;
  if (/^[a-z][A-Za-z0-9_$]*$/.test(trimmed)) return false;
  if (/^[A-Za-z0-9_$]+(\.[A-Za-z0-9_$]+)+$/.test(trimmed)) return false;
  if (looksSql(trimmed)) return false;
  if (/^[\w@./\\-]+$/.test(trimmed)) return false;
  if (/^\d/.test(trimmed) && !/\s/.test(trimmed)) return false;

  const words = trimmed.match(/[\p{L}][\p{L}\p{M}'’-]*/gu) ?? [];
  if (words.length === 0) return false;
  for (const word of words) {
    if (TECHNICAL_WORDS.has(word)) continue;
    if (/^\p{Lu}+$/u.test(word)) {
      if (word.length === 1) continue;
      return true;
    }
    if (/\p{Lu}/u.test(word) && /\p{Ll}/u.test(word)) return true;
  }
  // Non-ASCII prose (e.g. Vietnamese) outside the catalog is a leak.
  if (/[^\x00-\x7F]/.test(trimmed) && /\p{L}/u.test(trimmed)) return true;
  return false;
}

// ── Literal extraction ────────────────────────────────────────────────

function readExpression(code: string, start: number): { end: number; content: string } {
  let depth = 1;
  let i = start;
  let content = '';
  while (i < code.length) {
    const ch = code[i];
    if (ch === "'" || ch === '"' || ch === '`') {
      const quote = ch;
      const from = i;
      i++;
      while (i < code.length) {
        if (code[i] === '\\') {
          i += 2;
          continue;
        }
        if (code[i] === quote) {
          i++;
          break;
        }
        i++;
      }
      content += code.slice(from, i);
      continue;
    }
    if (ch === '{') depth++;
    if (ch === '}') {
      depth--;
      if (depth === 0) return { end: i + 1, content };
    }
    content += ch;
    i++;
  }
  return { end: i, content };
}

interface Literal {
  value: string;
  template: boolean;
  interpolatesT: boolean;
  sql: boolean;
}

function unescape(next: string | undefined): string {
  switch (next) {
    case 'n':
      return '\n';
    case 't':
      return '\t';
    case 'r':
      return '\r';
    default:
      return next ?? '';
  }
}

function extractLiterals(code: string): Literal[] {
  const out: Literal[] = [];
  let i = 0;
  while (i < code.length) {
    const ch = code[i];

    if (ch === '/' && code[i + 1] === '/') {
      const next = code.indexOf('\n', i);
      if (next === -1) break;
      i = next + 1;
      continue;
    }
    if (ch === '/' && code[i + 1] === '*') {
      const end = code.indexOf('*/', i + 2);
      i = end === -1 ? code.length : end + 2;
      continue;
    }

    if (ch === "'" || ch === '"') {
      const quote = ch;
      let j = i + 1;
      let value = '';
      while (j < code.length) {
        const c = code[j];
        if (c === '\\') {
          value += unescape(code[j + 1]);
          j += 2;
          continue;
        }
        if (c === quote) break;
        if (c === '\n') break;
        value += c;
        j++;
      }
      out.push({ value, template: false, interpolatesT: false, sql: looksSql(value) });
      i = j + 1;
      continue;
    }

    if (ch === '`') {
      let j = i + 1;
      let staticPart = '';
      let interpolatesT = false;
      const parts: string[] = [];
      while (j < code.length) {
        const c = code[j];
        if (c === '\\') {
          staticPart += unescape(code[j + 1]);
          j += 2;
          continue;
        }
        if (c === '`') {
          if (staticPart) parts.push(staticPart);
          break;
        }
        if (c === '$' && code[j + 1] === '{') {
          if (staticPart) parts.push(staticPart);
          staticPart = '';
          const expression = readExpression(code, j + 2);
          if (/(^|[^\w.])t(?:p)?\s*\(/.test(expression.content)) interpolatesT = true;
          j = expression.end;
          continue;
        }
        staticPart += c;
        j++;
      }
      // SQL templates are assembled from several static parts around
      // identifiers and literals; judge them as one statement, not per part.
      const sql = looksSql(parts.join(' '));
      for (const part of parts) out.push({ value: part, template: true, interpolatesT, sql });
      i = j + 1;
      continue;
    }

    i++;
  }
  return out;
}

// ── Svelte template extraction ────────────────────────────────────────

function svelteScript(content: string): string {
  const out: string[] = [];
  const re = /<script\b[^>]*>([\s\S]*?)<\/script>/gi;
  let match: RegExpExecArray | null;
  while ((match = re.exec(content))) out.push(match[1]);
  return out.join('\n');
}

function svelteTemplate(content: string): string {
  return content
    .replace(/<script\b[^>]*>[\s\S]*?<\/script>/gi, ' ')
    .replace(/<style\b[^>]*>[\s\S]*?<\/style>/gi, ' ');
}

function textNodes(template: string): string[] {
  const out: string[] = [];
  let current = '';
  let i = 0;
  let depth = 0;
  let quote: string | null = null;

  const flush = () => {
    const text = current.replace(/&nbsp;|&amp;|&lt;|&gt;|&quot;|&#\d+;|&#x[0-9a-f]+;/gi, ' ');
    for (const line of text.split('\n')) {
      const normalized = line.replace(/\s+/g, ' ').trim();
      if (normalized) out.push(normalized);
    }
    current = '';
  };

  while (i < template.length) {
    const ch = template[i];
    if (depth > 0) {
      if (quote) {
        if (ch === '\\') {
          i += 2;
          continue;
        }
        if (ch === quote) quote = null;
        i++;
        continue;
      }
      if (ch === "'" || ch === '"' || ch === '`') {
        quote = ch;
        i++;
        continue;
      }
      if (ch === '{') depth++;
      else if (ch === '}') depth--;
      i++;
      continue;
    }
    if (ch === '{') {
      depth = 1;
      i++;
      continue;
    }
    if (ch === '<') {
      flush();
      let j = i + 1;
      let tagQuote: string | null = null;
      let tagBraces = 0;
      while (j < template.length) {
        const c = template[j];
        if (tagQuote) {
          if (c === '\\') {
            j += 2;
            continue;
          }
          if (c === tagQuote) tagQuote = null;
        } else if (c === '"' || c === "'") {
          tagQuote = c;
        } else if (c === '{') {
          tagBraces++;
        } else if (c === '}') {
          tagBraces = Math.max(0, tagBraces - 1);
        } else if (c === '>' && tagBraces === 0) {
          j++;
          break;
        }
        j++;
      }
      current = '\n';
      i = j;
      continue;
    }
    current += ch;
    i++;
  }
  flush();
  return out;
}

const USER_ATTRS =
  /\b(placeholder|title|aria-label|alt|description|actionLabel|label|message|text|tooltip)\s*=\s*(?:"([^"]*)"|'([^']*)')/g;
const LITERAL_EXPR = /\{\s*(['"])([^'"]*)\1\s*\}/g;

function scanFile(relative: string, content: string, checkHardcoded = true): string[] {
  const findings: string[] = [];
  if (!checkHardcoded) return findings;

  const isSvelte = relative.endsWith('.svelte');
  const script = isSvelte ? svelteScript(content) : content;

  for (const literal of extractLiterals(script)) {
    if (literal.interpolatesT || literal.sql) continue;
    if (looksUserFacing(literal.value)) {
      findings.push(`hardcoded text: ${JSON.stringify(literal.value.trim())}`);
    }
  }

  if (!isSvelte) return findings;

  const template = svelteTemplate(content);
  for (const text of textNodes(template)) {
    if (looksUserFacing(text)) {
      findings.push(`hardcoded text node: ${JSON.stringify(text)}`);
    }
  }

  for (const match of template.matchAll(USER_ATTRS)) {
    const value = match[2] ?? match[3] ?? '';
    if (!value.trim()) continue;
    if (looksUserFacing(value)) {
      findings.push(`hardcoded attribute ${match[1]}: ${JSON.stringify(value.trim())}`);
    }
  }

  for (const match of template.matchAll(LITERAL_EXPR)) {
    const value = match[2] ?? '';
    if (looksUserFacing(value)) {
      findings.push(`hardcoded template expression: ${JSON.stringify(value.trim())}`);
    }
  }

  return findings;
}

for (const file of allFiles) {
  if (CATALOG_FILES.has(file.path) || GENERATED_FILES.has(file.path)) continue;
  if (INFRA_FILES.has(file.path)) continue;
  for (const finding of scanFile(file.relative, file.content)) {
    errors.push(`${file.relative}: ${finding}`);
  }
}

// ── Self-tests: re-plant each leak the scanner exists to catch ────────

function selfTest(name: string, fileName: string, content: string, expectLeak: boolean): void {
  const findings = scanFile(fileName, content);
  const leaked = findings.length > 0;
  if (leaked !== expectLeak) {
    errors.push(
      `self-test failed: ${name} (${expectLeak ? 'expected a leak' : 'expected clean'})`
    );
  }
}

selfTest('svelte text node', 'leak.svelte', '<button>Save changes</button>', true);
selfTest(
  'user-facing attribute',
  'leak.svelte',
  '<input placeholder="Search tables" />',
  true
);
selfTest('plain module string', 'leak.ts', 'export const msg = "Something went wrong";', true);
selfTest('comment header is not SQL', 'leak.ts', "export const header = '-- pick a database';", true);
selfTest('literal interpolating t()', 'clean.ts', "const msg = `${t('common.save')} · ${x}`;", false);
selfTest('actual SQL statement', 'clean.ts', "const q = 'SELECT id FROM users WHERE id = 1';", false);
selfTest('translated template', 'clean.svelte', "<button>{t('common.save')}</button>", false);

// ── Report ────────────────────────────────────────────────────────────

if (errors.length > 0) {
  console.error(`i18n check failed with ${errors.length} error(s):\n`);
  for (const error of errors) console.error(`  - ${error}`);
  process.exit(1);
}

const keyCount = enCatalog.keys.size;
console.log(`i18n check passed: ${keyCount} keys, ${allFiles.length} source files scanned.`);
