/**
 * Pure schema and query anti-pattern linter. No imports, no side effects.
 * Every finding carries a stable code, a severity and a concrete fix.
 */

export type LintSeverity = 'INFO' | 'WARN' | 'CRITICAL';

export interface LintFinding {
  code: string;
  severity: LintSeverity;
  target: string;
  fixSql?: string;
}

export interface LintColumnSpec {
  name: string;
  dataType: string;
  isPrimaryKey?: boolean;
}

export interface LintForeignKeySpec {
  column: string;
  refTable: string;
  refColumn: string;
}

export interface LintIndexSpec {
  columns: string[];
}

export interface LintTableSpec {
  name: string;
  columns: LintColumnSpec[];
  foreignKeys?: LintForeignKeySpec[];
  indexes?: LintIndexSpec[];
  rowCount?: number;
}

export interface LintInput {
  tables: LintTableSpec[];
  queries?: string[];
}

function q(value: string): string {
  return '"' + String(value).replace(/"/g, '""') + '"';
}

function upper(value: string): string {
  return String(value ?? '').toUpperCase();
}

function hasColumnPrefix(index: LintIndexSpec, column: string): boolean {
  return index.columns.length > 0 && index.columns[0].toLowerCase() === column.toLowerCase();
}

const MONEY_NAMES: string[] = ['amount', 'price', 'total', 'balance', 'salary', 'cost'];
const FLOAT_TYPES: string[] = ['FLOAT', 'DOUBLE', 'REAL', 'FLOAT8', 'FLOAT4'];

/** Audits table definitions and SQL statements against reliability rules. */
export function lintSchemaAndQueries(input: LintInput): LintFinding[] {
  const findings: LintFinding[] = [];

  for (const table of input.tables ?? []) {
    const primaryKeys = table.columns.filter((column) => column.isPrimaryKey);
    if (primaryKeys.length === 0) {
      const candidate = table.columns.filter((column) => column.name.toLowerCase() === 'id')[0] ?? table.columns[0];
      findings.push({
        code: 'MISSING_PK',
        severity: 'CRITICAL',
        target: table.name,
        fixSql: candidate
          ? `ALTER TABLE ${q(table.name)} ${upper('add')} ${upper('primary')} ${upper('key')} (${q(candidate.name)});`
          : undefined,
      });
    }

    const indexes = table.indexes ?? [];
    for (const fk of table.foreignKeys ?? []) {
      if (!indexes.some((index) => hasColumnPrefix(index, fk.column))) {
        findings.push({
          code: 'UNINDEXED_FK',
          severity: 'CRITICAL',
          target: `${table.name}.${fk.column}`,
          fixSql: `${upper('create')} ${upper('index')} ${q(`idx_${table.name}_${fk.column}`)} ${upper('on')} ${q(table.name)} (${q(fk.column)});`,
        });
      }
    }

    for (const column of table.columns) {
      const name = column.name.toLowerCase();
      const isMoney = MONEY_NAMES.some((part) => name.indexOf(part) !== -1);
      const type = upper(column.dataType);
      if (isMoney && FLOAT_TYPES.some((part) => type.indexOf(part) !== -1)) {
        findings.push({
          code: 'FLOAT_MONEY',
          severity: 'CRITICAL',
          target: `${table.name}.${column.name}`,
          fixSql: `ALTER TABLE ${q(table.name)} ${upper('alter')} ${upper('column')} ${q(column.name)} TYPE NUMERIC(18, 2);`,
        });
      }
    }

    if (table.rowCount === undefined) {
      findings.push({
        code: 'NO_STATS',
        severity: 'INFO',
        target: table.name,
        fixSql: 'analyze this table to refresh planner statistics',
      });
    }
    if ((table.rowCount ?? 0) > 1000000 && primaryKeys.length === 0) {
      findings.push({
        code: 'LARGE_TABLE_NO_PK',
        severity: 'WARN',
        target: table.name,
      });
    }
  }

  for (const raw of input.queries ?? []) {
    const sql = String(raw ?? '');
    const compact = sql.replace(/\s+/g, ' ').trim();
    const upperSql = upper(compact);

    if (/SELECT\s+\*/.test(upperSql)) {
      findings.push({
        code: 'SELECT_STAR',
        severity: 'WARN',
        target: compact.slice(0, 80),
        fixSql: `SELECT <columns> FROM <table>;`,
      });
    }

    if (/LIKE\s+%/.test(upperSql.replace(/'/g, ''))) {
      findings.push({
        code: 'LEADING_WILDCARD',
        severity: 'WARN',
        target: compact.slice(0, 80),
        fixSql: 'use a trigram index for leading wildcard matching',
      });
    }

    const offsetMatch = /OFFSET\s+(\d+)/i.exec(compact);
    if (offsetMatch && Number(offsetMatch[1]) >= 1000) {
      findings.push({
        code: 'DEEP_OFFSET',
        severity: 'WARN',
        target: compact.slice(0, 80),
        fixSql: 'use keyset pagination with a seek predicate',
      });
    }

    if (/^\s*(UPDATE|DELETE)\b/i.test(sql) && !/\bWHERE\b/i.test(sql)) {
      const verb = /^\s*(UPDATE|DELETE)/i.exec(sql)?.[1].toUpperCase() ?? 'UPDATE';
      findings.push({
        code: 'UNGUARDED_WRITE',
        severity: 'CRITICAL',
        target: compact.slice(0, 80),
        fixSql: `${verb} <target> WHERE <predicate>;`,
      });
    }
  }

  return findings;
}

/** Counts findings per severity, useful for compact drawer summaries. */
export function summarizeLintFindings(findings: LintFinding[]): {
  info: number;
  warn: number;
  critical: number;
} {
  let info = 0;
  let warn = 0;
  let critical = 0;
  for (const finding of findings) {
    if (finding.severity === 'INFO') info += 1;
    else if (finding.severity === 'WARN') warn += 1;
    else critical += 1;
  }
  return { info, warn, critical };
}
