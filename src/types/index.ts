export type Driver = 'postgres' | 'mysql' | 'duckdb' | 'mongodb' | 'redis';
export type EngineKind = 'sql' | 'document' | 'keyvalue';
export type Environment = 'dev' | 'staging' | 'prod' | 'local' | 'custom';
export type Language = 'en' | 'vi';

export interface ConnectionConfig {
  id: string;
  name: string;
  driver: Driver;
  host: string;
  port: number;
  database: string;
  user: string;
  password: string;
  ssl?: boolean | 'require' | 'prefer';
  env: Environment;
  envLabel?: string;
  color?: string;
  connectionTimeoutMillis?: number;
  statementTimeout?: number;
  options?: Record<string, string>;
  sshEnabled?: boolean;
  sshHost?: string;
  sshPort?: number;
  sshUser?: string;
  sshAuthMethod?: string;
  sshPassword?: string;
  sshPrivateKeyPath?: string;
  sshPassphrase?: string;
  sslMode?: string;
  caCertPath?: string;
  clientCertPath?: string;
  clientKeyPath?: string;
}

export interface QueryField {
  name: string;
  dataTypeID: number;
}

export interface QueryResultOk {
  ok: true;
  rows: Record<string, unknown>[];
  fields: QueryField[];
  rowCount: number;
  elapsedMs: number;
  command?: string;
}

export interface QueryResultErr {
  ok: false;
  error: string;
}

export type QueryResult = QueryResultOk | QueryResultErr;

export interface BatchResult {
  ok: boolean;
  results?: QueryResult[];
  error?: string;
}

export interface ConnectionTestResult {
  ok: boolean;
  serverVersion?: string;
  error?: string;
}

export interface ColumnInfo {
  column_name: string;
  data_type: string;
  is_nullable: string;
  column_default: string | null;
  character_maximum_length: number | null;
  ordinal_position: number;
}

export interface TableInfo {
  table_schema: string;
  table_name: string;
  table_type: string;
}

export interface IndexInfo {
  indexname: string;
  indexdef: string;
}

export interface PrimaryKeyInfo {
  column_name: string;
}

export interface Snippet {
  id: string;
  name: string;
  folder: string;
  sql: string;
  description?: string;
  tags?: string[];
  createdAt: number;
  updatedAt: number;
}

export interface QueryHistoryEntry {
  id: string;
  sql: string;
  ts: number;
  connectionId: string;
}

export interface DeleteHistoryEntry {
  id: string;
  schema: string;
  table: string;
  row: Record<string, unknown>;
  primaryKeys: string[];
  fields: QueryField[];
  deletedAt: number;
  connectionId: string;
  sqlUsed: string;
}

export interface RenameHistoryEntry {
  id: string;
  kind: 'table' | 'column';
  schema: string;
  table: string;
  oldName: string;
  newName: string;
  renamedAt: number;
}

export interface TableTabState {
  activeTab?: string;
  columnFilter?: string;
  selectedColumnNames?: string[];
  dataFilter?: string;
  pageSize?: number;
  page?: number;
  sortColumn?: string | null;
  sortDir?: 'ASC' | 'DESC' | null;
  advancedFilterGroups?: FilterGroup[];
  advancedFilterOuterConjunction?: 'AND' | 'OR';
  advancedFilterSql?: string;
  advancedFilterLabel?: string;
  advancedFilterJoins?: JoinConfig[];
}

export interface QueryTabModel {
  id: string;
  kind: 'query';
  title: string;
  sql: string;
}

export interface TableTabModel {
  id: string;
  kind: 'table';
  title: string;
  schema: string;
  table: string;
  state?: TableTabState;
}

export interface DiagnosticsTabModel {
  id: string;
  kind: 'diagnostics';
  title: string;
}

export type Tab = QueryTabModel | TableTabModel | DiagnosticsTabModel;

export interface FilterRule {
  id: string;
  column: string;
  operator: string;
  value: string;
}

export interface FilterGroup {
  id: string;
  conjunction: 'AND' | 'OR';
  rules: FilterRule[];
}

export interface JoinConfig {
  id: string;
  type: 'INNER JOIN' | 'LEFT JOIN' | 'RIGHT JOIN' | 'FULL JOIN';
  schema: string;
  table: string;
  sourceColumn: string;
  targetColumn: string;
}

export interface PlanNode {
  'Node Type': string;
  'Total Cost'?: number;
  'Plan Rows'?: number;
  'Plan Width'?: number;
  'Relation Name'?: string;
  'Startup Cost'?: number;
  'Index Name'?: string;
  Plans?: PlanNode[];
  [key: string]: unknown;
}

export interface AnalyzedNode extends PlanNode {
  selfCost: number;
  percent: number;
  isBottleneck: boolean;
  severity: 'danger' | 'warning' | 'normal';
  Plans?: AnalyzedNode[];
}
