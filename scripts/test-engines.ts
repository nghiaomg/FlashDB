import { strict as assert } from 'node:assert';

async function main(): Promise<void> {
  const globals = globalThis as unknown as Record<string, unknown>;
  globals.$state = (value: unknown): unknown => value;
  globals.$derived = (value: unknown): unknown => value;

  const loadModule = (path: string): Promise<Record<string, unknown>> => import(path);

  const bridge = await loadModule('../src/lib/bridge');


  const qg = await import('../src/lib/queryGuard');
  const seed = (await loadModule('../src/lib/seedGenerator')) as unknown as {
    generateSeedRows: (cols: { name: string; dataType: string }[], count: number, value: number) => Record<string, unknown>[];
    buildSeedInsertSql: (cols: { name: string; dataType: string }[], count: number, value: number | undefined, schema: string, table: string, driver: string) => string;
  };
  const ac = (await loadModule('../src/lib/sqlAutocomplete')) as unknown as {
    getCompletions: (sql: string, offset: number, context: unknown) => { items: { label: string; insertText: string }[] };
    getWordToken: (text: string, offset: number) => { token?: string; qualified?: boolean };
    schemaContextFromSql: (text: string) => { tables?: string[] };
  };
  const env = await import('../src/lib/multiEnvRunner');
  const sched = await import('../src/lib/scheduledTasks');
  const shell = await import('../src/lib/shellEmulator');
  const xlsx = (await loadModule('../src/lib/xlsxBridge')) as unknown as {
    excelSerialToIsoDate: (serial: number) => string;
  };
  const backupHealth = await import('../src/lib/backupHealthEngine');
  const snippets = await import('../src/lib/snippetErExport');
  const charts = (await loadModule('../src/lib/chartBuilder')) as unknown as {
    inferChartAxes: (columns: string[], rows: Record<string, unknown>[]) => { xColumn: string | null };
    escapeChartXml: (value: string) => string;
    computeCartesianPoints: (values: number[], width: number, height: number) => unknown[];
    renderStandaloneChartSvg: (spec: unknown) => string;
  };
  const migration = await import('../src/lib/migrationPipeline');
  const profiler = await import('../src/lib/dataProfiler');
  const bench = await import('../src/lib/queryBenchmark');
  const sqlFormat = await import('../src/lib/sqlFormat');
  const logs = await import('../src/lib/logSanitizer');
  const stats = await import('../src/lib/resultStats');
  const workspace = await import('../src/lib/workspaceState');
  const llm = await import('../src/lib/llmClient');
  const vqb = await import('../src/lib/visualQueryBuilder');
  const copilot = await import('../src/lib/aiQueryCopilot');
  const pgOps = await import('../src/lib/pgAdvancedOps');
  const multi = await import('../src/lib/multiEngineAdvanced');
  const transformer = await import('../src/lib/scriptTransformer');
  const seeder = await import('../src/lib/realisticSeeder');
  const linter = await import('../src/lib/schemaLinter');
  const backup = (await loadModule('../src/lib/backup')) as unknown as {
    getSupportedBackupFormats: (engine: string) => string[];
  };
  const dataImport = await import('../src/lib/dataImport');
  const monitor = await import('../src/lib/serverMonitor');
  const nosql = await import('../src/lib/nosqlBuilders');
  const diff = (await loadModule('../src/lib/schemaDiff')) as unknown as {
    diffSchemas: (source: unknown[], target: unknown[], options: unknown) => { steps: { kind: string }[] };
  };
  const masking = await import('../src/lib/dataMasking');

  let total = 0;
  const groups: string[] = [];
  const ok = (value: boolean, label: string): void => {
    assert.ok(value, label);
    total++;
  };
  const eq = <T>(actual: T, expected: T, label: string): void => {
    assert.strictEqual(actual, expected, label);
    total++;
  };
  const group = (name: string, run: () => void): void => {
    run();
    groups.push(name);
    console.log('PASS ' + name + ' (' + total + ' cumulative assertions)');
  };

  group('[M41] queryGuard', () => {
    ok(qg.formatSql('select id from users').includes('SELECT'), 'keyword uppercase');
    ok(qg.formatSql('select id from users').includes('FROM'), 'clause uppercase');
    ok(qg.formatSql("select 'x;y' from t").includes("'x;y'"), 'string literal preserved');
    eq(qg.extractQueryParams('SELECT :id, x::text, {{name}}').join(','), 'id,name', 'params extracted');
    eq(qg.bindQueryParams('SELECT :id', { id: 7 }), 'SELECT 7', 'numeric binding');
    ok(qg.bindQueryParams('SELECT :v', { v: "x';DROP" }).includes("'x'';DROP'"), 'escape binding');
    let threw = false;
    try { qg.bindQueryParams('SELECT :x', {}); } catch { threw = true; }
    ok(threw, 'missing param throws');
    eq(qg.inspectQuerySafety('DROP TABLE t', false).riskLevel, 'critical', 'drop critical');
    eq(qg.inspectQuerySafety('SELECT 1', false).riskLevel, 'none', 'select safe');
    eq(qg.inspectQuerySafety('DELETE FROM t', false).riskLevel, 'warn', 'unfiltered delete warn');
  });

  group('[M42] seedGenerator', () => {
    const cols = [{ name: 'id', dataType: 'integer' }, { name: 'email', dataType: 'text' }];
    const rows = seed.generateSeedRows(cols, 3, 7);
    eq(rows.length, 3, 'seed row count');
    ok('id' in rows[0] && 'email' in rows[0], 'seed columns');
    const sql = seed.buildSeedInsertSql(cols, 3, 7, 'public', 'users', 'postgres');
    ok(sql.includes('INSERT INTO'), 'insert prefix');
    ok(sql.includes('"public"."users"'), 'quoted target');
    ok(seed.generateSeedRows([], 0, 1).length === 0, 'zero rows');
  });

  group('[M43] sqlAutocomplete', () => {
    const kw = ac.getCompletions('SEL', 3, {});
    ok(kw.items.some((item) => item.label === 'SELECT'), 'keyword suggestion');
    const tbl = ac.getCompletions('FROM us', 7, { tables: ['users', 'orders'] });
    ok((tbl.items ?? []).some((item) => item.insertText === 'users'), 'table suggestion');
    const tok = ac.getWordToken('a.b', 3);
    ok(tok !== undefined && tok.token === 'b', 'word token');
    ok(tok !== undefined && tok.qualified === true, 'qualified token');
    ok((ac.schemaContextFromSql('SELECT a FROM orders').tables ?? []).includes('orders'), 'context tables');
    ok(ac.getCompletions('x', 999, {}).items.length >= 0, 'out-of-range offset safe');
  });

  group('[M45] multiEnvRunner', () => {
    eq(env.classifySqlStatement('SELECT 1'), 'READ', 'read classify');
    eq(env.classifySqlStatement('DELETE FROM t'), 'DML', 'dml classify');
    eq(env.classifySqlStatement('CREATE TABLE t'), 'DDL', 'ddl classify');
    ok(env.fingerprintResultSet(['a'], [{ a: 1 }]).length > 0, 'fingerprint produced');
    ok(!env.redactSqlLiterals("SELECT 'secret'").includes('secret'), 'literal redacted');
    const runs = [
      { envId: 'a', label: 'A', columns: ['n'], rows: [{ n: 1 }], durationMs: 1 },
      { envId: 'b', label: 'B', columns: ['n'], rows: [{ n: 1 }], durationMs: 1 },
    ];
    eq(env.compareMultiEnvResults(runs).status, 'in_sync', 'in sync');
    ok(env.exportAuditTrailJson([]).includes('['), 'audit json');
  });

  group('[M46] scheduledTasks + shellEmulator', () => {
    const now = Date.parse('2026-01-01T00:00:00.000Z');
    eq(sched.computeNextRunAt(null, 1, now), '2026-01-01T00:00:05.000Z', 'interval clamp');
    const task = { id: 't', name: 'n', connectionId: 'c', sql: 'SELECT 1', intervalSeconds: 60, enabled: true };
    ok(sched.isTaskDue(task, now) === true, 'due task');
    ok(sched.evaluateAlertRule({ column: 'n', operator: 'gt', value: 5 }, [{ n: 9 }], ['n']).triggered, 'alert gt');
    ok((shell.translatePsqlMetaCommand('\\dt').sql ?? '').includes('information_schema.tables'), 'psql dt');
    eq(shell.translateMongoshCommand('show dbs').operation, 'list_dbs', 'mongosh dbs');
    const dump = shell.buildNativePgDumpCommand({ host: 'h', port: 5432, user: 'u', database: 'd', format: 'custom', outputPath: 'x.dump' });
    ok(dump.includes('--format=custom') && !dump.includes('password'), 'dump builder');
    const restore = shell.buildNativePgRestoreCommand({ host: 'h', port: 5432, user: 'u', database: 'd', format: 'custom', outputPath: 'x.dump' });
    ok(restore.startsWith('pg_restore'), 'restore builder');
  });

  group('[M47] xlsxBridge', () => {
    eq(xlsx.excelSerialToIsoDate(1).slice(0, 10), '1900-01-01', 'excel serial 1');
    ok(xlsx.excelSerialToIsoDate(45000).length >= 10, 'serial date length');
  });

  group('[M48] backupHealthEngine', () => {
    eq(backupHealth.backupEngineId('postgres'), 'postgresql', 'engine id');
    eq(backupHealth.backupEngineId('mariadb'), 'mysql', 'mariadb alias');
    ok(backupHealth.manifestChecksum({ version: 1, engine: 'postgres', database: 'd', tables: [], scope: 'full', format: 'sql', compression: 'none', createdAt: 'x', checksum: '' }).startsWith('crc32:'), 'checksum');
    ok(backupHealth.buildConnectionPoolProbeSql('postgres').toUpperCase().includes('SELECT'), 'probe sql');
  });

  group('[M49] snippetErExport', () => {
    eq(snippets.renderSnippetTemplate('SELECT {{x}}', { x: '1' }), 'SELECT 1', 'template render');
    const found = snippets.filterSnippets([{ id: '1', title: 'Top', dialect: 'postgres', tags: ['x'], body: 'SELECT 1' }], 'top', 'postgres');
    eq(found.length, 1, 'snippet filter');
    ok(snippets.exportSchemaToMermaid([{ name: 'users', columns: [] }], []).includes('erDiagram'), 'mermaid output');
    ok(snippets.exportSchemaToDbml([{ name: 'users', columns: [] }], []).includes('Table'), 'dbml output');
    ok(snippets.diffQueryTexts('a\nb', 'a\nc').lines.length > 0, 'text diff');
  });

  group('[M50] chartBuilder', () => {
    ok(charts.inferChartAxes(['x', 'y'], [{ x: 'a', y: 1 }]).xColumn === 'x', 'axis inference');
    eq(charts.escapeChartXml('<a>'), '&lt;a&gt;', 'xml escape');
    ok(charts.computeCartesianPoints([1, 2], 100, 50).length === 2, 'cartesian points');
    const svg = charts.renderStandaloneChartSvg({ kind: 'bar', labels: ['a'], values: [1] });
    ok(svg.includes('<svg'), 'svg render');
  });

  group('[M51] migrationPipeline', () => {
    eq(migration.migrationEngineId('pg'), 'postgresql', 'pg alias');
    eq(migration.migrationEngineId('mongo'), 'mongodb', 'mongo alias');
    ok(migration.mapColumnTypeAcrossEngines('integer', 'postgres', 'mysql').length > 0, 'type mapping');
    const plan = migration.buildCrossEngineMigrationPlan({
      sourceEngine: 'postgres', targetEngine: 'mysql', targetTable: 'users',
      columns: [{ name: 'id', sourceType: 'integer', isPrimaryKey: true }], rows: [{ id: 1 }],
    });
    ok(plan.ddlStatements.length > 0 && plan.dataStatements.length > 0, 'migration plan');
  });

  group('[M52] dataProfiler + queryBenchmark', () => {
    const profile = profiler.profileDataset(['n'], [{ n: 1 }, { n: 2 }, { n: 3 }, { n: 4 }, { n: 100 }]);
    eq(profile.columns[0].inferredType, 'number', 'numeric inference');
    eq(profile.columns[0].outlierCount, 1, 'IQR outlier');
    const empty = bench.summarizeLatencySamples([]);
    eq(empty.count, 0, 'empty samples');
    const summary = bench.summarizeLatencySamples([10, 20, 30, 40, 50, 60, 70, 80, 90, 100], 10000);
    eq(summary.p50Ms, 50, 'p50');
    eq(summary.qps, 1, 'qps');
    eq(bench.compareBenchmarks(summary, summary).verdict, 'neutral', 'neutral verdict');
  });

  group('[M53] sqlFormat', () => {
    eq(sqlFormat.splitSqlStatements("SELECT 'a;b'; SELECT 2;").length, 2, 'split with literal');
    eq(sqlFormat.splitSqlStatements('').length, 0, 'empty split');
    ok(sqlFormat.splitSqlStatements('SELECT 1 -- x\n; SELECT 2').length === 2, 'comment split');
  });

  group('[M55] logSanitizer + resultStats', () => {
    ok(logs.sanitizeLogText('postgresql://u:p@h/db').includes('[REDACTED]@'), 'uri redaction');
    eq(logs.sanitizeLogText(''), '', 'empty log');
    const s = stats.computeColumnStats([{ a: 1 }, { a: null }], 'a');
    eq(s.nonNull, 1, 'nonNull count');
    ok(stats.formatResultsAsMarkdown([{ name: 'a' }], [{ a: 'x|y' }]).includes('x\\|y'), 'markdown escape');
  });

  group('[M56] workspaceState', () => {
    const session = workspace.emptyWorkspaceSession();
    eq(session.version, 1, 'session version');
    const restored = workspace.restoreWorkspaceSession('bad json');
    eq(restored.tabs.length, 0, 'corrupt fallback');
    const items = [{ id: 'a', label: 'Run Query', kind: 'command' as const }];
    eq(workspace.searchPaletteItems('rq', items).length, 1, 'acronym search');
    const toggled = workspace.toggleSplitLayout(session);
    ok(toggled.split.enabled && !session.split.enabled, 'split toggle immutable');
    const roundTrip = workspace.restoreWorkspaceSession(workspace.serializeWorkspaceSession(session));
    eq(roundTrip.tabs.length, 0, 'round trip');
  });

  group('[M57] llmClient + visualQueryBuilder + aiQueryCopilot', () => {
    ok(llm.maskApiKey('sk-abcdefgh').includes('****'), 'api key mask');
    eq(llm.parseSseChunk('[DONE]').length, 0, 'done frame');
    const dialect = { id: 'postgres', label: 'PostgreSQL', kind: 'sql' };
    const sql = vqb.compileVisualQuery({
      tables: [{ id: 't1', name: 'users' }], joins: [], selected: [{ tableId: 't1', column: 'id' }],
      predicates: [], groupBy: [], orderBy: [],
    }, dialect);
    ok(sql.includes('SELECT'), 'visual query');
    const prompt = copilot.buildCopilotPrompt('generate', { dialect, schemaSummary: 'users(id)' });
    ok(prompt.userMessage.length > 0, 'copilot prompt');
    ok(copilot.generateOfflineHeuristicQuery(dialect, 'users(id)', 'list users').length > 0, 'offline heuristic');
  });

  group('[M59] pgAdvancedOps', () => {
    eq(pgOps.quoteIdent('a"b'), '"a""b"', 'identifier quoting');
    eq(pgOps.sqlLiteral("x'y"), "'x''y'", 'literal escaping');
    ok(pgOps.redactConninfo('postgres://u:p@h/db').includes('redacted') || !pgOps.redactConninfo('postgres://u:p@h/db').includes(':p@'), 'conninfo redaction');
    ok(pgOps.buildCreatePublicationSql({ name: 'pub', tables: ['users'] }).includes('CREATE'), 'publication sql');
  });

  group('[M60] multiEngineAdvanced', () => {
    ok(multi.buildGridFsBucketQuery({ bucket: 'fs', operation: 'find' }).includes('fs.files'), 'gridfs query');
    const report = multi.parseReplicaSetStatus({ members: [{ name: 'a', health: 1, stateStr: 'PRIMARY' }] });
    ok(report.members.length === 1, 'replica parse');
    ok(multi.REPLICA_LAG_WARN_SECONDS > 0, 'lag threshold');
    let threw = false;
    try { multi.buildGridFsBucketQuery({ bucket: 'bad bucket!', operation: 'find' }); } catch { threw = true; }
    ok(threw, 'invalid bucket rejected');
  });

  group('[M61] scriptTransformer', () => {
    ok(!transformer.validateTransformExpression('window.location').valid, 'sandbox block');
    ok(transformer.validateTransformExpression('row.x * 2').valid, 'valid expression');
    const result = transformer.applyTransformPipeline(['x'], [{ x: '  a ' }], [{ id: '1', kind: 'trim', column: 'x' }]);
    eq(result.rows[0].x, 'a', 'trim applied');
    const expr = transformer.applyTransformPipeline(['x'], [{ x: 3 }], [{ id: '2', kind: 'expr', column: 'x', value: 'row.x * 2' }]);
    eq(expr.rows[0].x, 6, 'expr applied');
    ok(transformer.BUILTIN_TRANSFORM_PRESETS.length === 4, 'presets');
  });

  group('[M62] realisticSeeder + schemaLinter', () => {
    const sorted = seeder.topologicalSortTables([{ name: 'a', columns: [] }, { name: 'b', columns: [] }]);
    eq(sorted.order.length, 2, 'topological order');
    ok(!sorted.hasCycle, 'no cycle');
    ok(seeder.seedDataToJson({ a: [{ id: 1 }] }).includes('"id"'), 'seed json');
    const findings = linter.lintSchemaAndQueries({ tables: [{ name: 't', columns: [{ name: 'id', dataType: 'integer' }] }] });
    ok(Array.isArray(findings), 'lint array');
    const summary = linter.summarizeLintFindings(findings);
    ok(typeof summary.critical === 'number', 'lint summary');
  });

  group('[M21/M28/M29/M32/M35] backup + schemaDiff + nosql + dataImport + monitor', () => {
    eq(backup.getSupportedBackupFormats('postgres').length, 3, 'pg formats');
    eq(backup.getSupportedBackupFormats('mongodb').length, 2, 'mongo formats');
    const ddl = diff.diffSchemas([], [{ name: 't', columns: [{ name: 'id', dataType: 'integer' }] }], { dialect: { id: 'postgres', quoteIdent: (n: string) => '"' + n + '"', quoteQualified: (s: string, n: string) => '"' + s + '"."' + n + '"', stringLiteral: (v: string) => "'" + v + "'", textCast: (e: string) => e, jsonCast: (l: string) => l, uuidExpr: () => '', supportsIlike: true, formatLanguage: 'postgresql', label: 'PostgreSQL', kind: 'sql', defaultPort: 5432, defaultSchema: () => 'public' } });
    ok(ddl.steps.some((step) => step.kind === 'create_table'), 'create table step');
    eq(nosql.classifyRedisTtl(-1).status, 'persistent', 'redis persistent');
    ok(nosql.buildRedisInspectCommand('k', 'hash').startsWith('HGETALL'), 'redis inspect');
    const parsed = dataImport.parseImportPayload('a,b\n1,2', { format: 'csv' });
    eq(parsed?.rows.length ?? -1, 1, 'csv parse');
    ok((monitor.buildActivityQuery('postgres') ?? '').includes('pg_stat_activity'), 'activity query');
    eq(monitor.buildKillSessionCommand('postgres', '5'), 'SELECT pg_cancel_backend(5);', 'kill command');
    const masked = masking.detectSensitiveColumns(['email', 'password']);
    eq(masked.email, 'email', 'pii email');
    eq(masked.password, 'credential', 'pii credential');
  });

  group('[M65] native ops bridge contract', () => {
    const bridgeMod = bridge as {
      NATIVE_COMMAND_NAMES: readonly string[];
      buildNativeCliPayload: (request: { binary: string; args?: string[]; env?: Record<string, string>; timeoutMs?: number; password?: string }) => Record<string, unknown>;
      buildScheduledTaskPayload: (task: { id: string; name: string; payload: string; dueAtMs: number; intervalMs?: number | null; enabled?: boolean; lastRunMs?: number | null }) => Record<string, unknown>;
      bridge: {
        native: Record<string, unknown>;
        scheduler: Record<string, unknown>;
        query: Record<string, unknown>;
      };
    };
    eq(bridgeMod.NATIVE_COMMAND_NAMES.length, 9, 'nine native commands');
    ok(bridgeMod.NATIVE_COMMAND_NAMES.includes('run_native_db_cli'), 'cli command name');
    ok(bridgeMod.NATIVE_COMMAND_NAMES.includes('register_running_query'), 'register command name');
    ok(bridgeMod.NATIVE_COMMAND_NAMES.includes('cancel_running_query'), 'cancel command name');
    ok(bridgeMod.NATIVE_COMMAND_NAMES.includes('list_running_queries'), 'list command name');
    ok(bridgeMod.NATIVE_COMMAND_NAMES.includes('upsert_scheduled_task'), 'upsert command name');
    ok(bridgeMod.NATIVE_COMMAND_NAMES.includes('list_due_scheduled_tasks'), 'due command name');
    ok(bridgeMod.NATIVE_COMMAND_NAMES.includes('mark_scheduled_task_run'), 'mark command name');
    ok(bridgeMod.NATIVE_COMMAND_NAMES.includes('remove_scheduled_task'), 'remove command name');
    const cli = bridgeMod.buildNativeCliPayload({ binary: 'pg_dump', args: ['-f', 'x'], timeoutMs: 1000, password: 'p' });
    eq(cli.binary, 'pg_dump', 'cli binary');
    eq(cli.timeout_ms, 1000, 'cli timeout snake case');
    eq(cli.password, 'p', 'cli password payload');
    ok(Array.isArray(cli.args), 'cli args array');
    ok(typeof cli.env === 'object' && cli.env !== null, 'cli env object');
    const minimal = bridgeMod.buildNativeCliPayload({ binary: 'duckdb' });
    ok(!('password' in minimal), 'no password key when absent');
    ok(!('timeout_ms' in minimal), 'no timeout key when absent');
    const task = bridgeMod.buildScheduledTaskPayload({ id: 't', name: 'n', payload: 'SELECT 1', dueAtMs: 5, intervalMs: 10, lastRunMs: 4 });
    eq(task.due_at_ms, 5, 'task due snake case');
    eq(task.interval_ms, 10, 'task interval snake case');
    eq(task.last_run_ms, 4, 'task last run snake case');
    const minimalTask = bridgeMod.buildScheduledTaskPayload({ id: 't', name: 'n', payload: '', dueAtMs: 1 });
    ok(!('interval_ms' in minimalTask), 'no interval when absent');
    ok(typeof bridgeMod.bridge.native.runDbCli === 'function', 'native wrapper present');
    ok(typeof bridgeMod.bridge.query.registerRunning === 'function', 'register wrapper present');
    ok(typeof bridgeMod.bridge.query.cancelRunning === 'function', 'cancel wrapper present');
    ok(typeof bridgeMod.bridge.query.listRunning === 'function', 'list wrapper present');
    ok(typeof bridgeMod.bridge.scheduler.upsert === 'function', 'scheduler upsert present');
    ok(typeof bridgeMod.bridge.scheduler.listDue === 'function', 'scheduler due present');
    ok(typeof bridgeMod.bridge.scheduler.markRun === 'function', 'scheduler mark present');
    ok(typeof bridgeMod.bridge.scheduler.remove === 'function', 'scheduler remove present');
  });

  console.log('ALL ENGINE SUITES PASSED: ' + total + ' assertions across ' + groups.length + ' modules');
}

void main();
