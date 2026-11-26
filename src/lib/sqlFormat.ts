import type { FormatOptions, FormatOptionsWithLanguage } from 'sql-formatter';

const DEFAULT_OPTIONS: FormatOptions = {
  keywordCase: 'upper',
  identifierCase: 'preserve',
  dataTypeCase: 'preserve',
  functionCase: 'upper',
  tabWidth: 2,
  useTabs: false,
  logicalOperatorNewline: 'before',
  indentStyle: 'standard',
  expressionWidth: 50,
  linesBetweenQueries: 2,
  denseOperators: false,
  newlineBeforeSemicolon: false,
};

let formatterModule: typeof import('sql-formatter') | null = null;

async function getFormatter() {
  if (!formatterModule) {
    formatterModule = await import('sql-formatter');
  }
  return formatterModule;
}

export async function formatSqlText(
  input: string,
  language: FormatOptionsWithLanguage['language'] = 'postgresql',
  options?: Partial<FormatOptions>
): Promise<string> {
  if (!input.trim()) return input;
  try {
    const { format } = await getFormatter();
    return format(input, { ...DEFAULT_OPTIONS, language, ...options });
  } catch {
    return input;
  }
}

/**
 * Split a SQL script into statements, ignoring semicolons inside single/double
 * quotes, dollar-quoted blocks and comments.
 */
export function splitSqlStatements(input: string): string[] {
  const statements: string[] = [];
  let current = '';
  let single = false;
  let double = false;
  let lineComment = false;
  let blockDepth = 0;
  let dollarTag: string | null = null;

  for (let i = 0; i < input.length; i++) {
    const char = input[i];
    const next = input[i + 1] ?? '';

    if (lineComment) {
      current += char;
      if (char === '\n') lineComment = false;
      continue;
    }
    if (blockDepth > 0) {
      current += char;
      if (char === '/' && next === '*') {
        current += next;
        blockDepth++;
        i++;
      } else if (char === '*' && next === '/') {
        current += next;
        blockDepth--;
        i++;
      }
      continue;
    }
    if (dollarTag) {
      if (input.startsWith(dollarTag, i)) {
        current += dollarTag;
        i += dollarTag.length - 1;
        dollarTag = null;
      } else {
        current += char;
      }
      continue;
    }
    if (single) {
      current += char;
      if (char === "'") {
        if (next === "'") {
          current += next;
          i++;
        } else {
          single = false;
        }
      }
      continue;
    }
    if (double) {
      current += char;
      if (char === '"') {
        if (next === '"') {
          current += next;
          i++;
        } else {
          double = false;
        }
      }
      continue;
    }

    if (char === '-' && next === '-') {
      current += char + next;
      lineComment = true;
      i++;
      continue;
    }
    if (char === '/' && next === '*') {
      current += char + next;
      blockDepth = 1;
      i++;
      continue;
    }
    if (char === "'") {
      single = true;
      current += char;
      continue;
    }
    if (char === '"') {
      double = true;
      current += char;
      continue;
    }
    if (char === '$') {
      const rest = input.slice(i);
      const match = /^\$[A-Za-z_0-9]*\$/.exec(rest);
      if (match) {
        dollarTag = match[0];
        current += dollarTag;
        i += dollarTag.length - 1;
        continue;
      }
    }
    if (char === ';') {
      if (current.trim()) statements.push(current.trim());
      current = '';
      continue;
    }
    current += char;
  }

  if (current.trim()) statements.push(current.trim());
  return statements.filter((statement) => {
    const stripped = statement
      .replace(/--[^\n]*/g, '')
      .replace(/\/\*[\s\S]*?\*\//g, '')
      .trim();
    return stripped.length > 0;
  });
}
