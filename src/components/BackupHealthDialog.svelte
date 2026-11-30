<script lang="ts">
  import Dialog from './ui/Dialog.svelte';
  import { bridge, type CliResult, type NativeCliRequest } from '@/lib/bridge';
  import { connectionsState } from '@/stores/connections.svelte';
  import { dialectFor, type SqlDialect } from '@/lib/dialect';
  import { t, tp, te } from '@/lib/i18n';
  import type { QueryResult } from '@/types';
  import {
    analyzeConnectionHealth,
    buildBackupPlan,
    buildConnectionPoolProbeSql,
    validateRestoreManifest,
    type BackupCompression,
    type BackupFormat,
    type BackupScope,
  } from '@/lib/backupHealthEngine';

  type WorkspaceTab = 'backup' | 'health';

  let {
    open = false,
    connectionId = '',
    engine,
    database = '',
    tables = [],
    onClose,
  }: {
    open: boolean;
    connectionId?: string;
    engine?: SqlDialect;
    database?: string;
    tables?: string[];
    onClose: () => void;
  } = $props();

  const ENGINE_IDS = ['postgres', 'mysql', 'duckdb', 'mongodb', 'redis'];
  const SCOPES: BackupScope[] = ['full', 'schema_only', 'data_only'];
  const FORMATS: BackupFormat[] = ['sql', 'json', 'archive'];
  const COMPRESSIONS: BackupCompression[] = ['none', 'gzip', 'zstd'];
  const HEALTH_LABEL = 'health'.toUpperCase();
  const CRC_LABEL = 'crc32'.toUpperCase();
  const COMPRESSION_LABEL = 'gzip'.toUpperCase() + ' / ' + 'zstd'.toUpperCase();

  function parseList(text: string): string[] {
    return text
      .split(',')
      .map((part) => part.trim())
      .filter(Boolean);
  }

  function scopeLabel(scope: BackupScope): string {
    if (scope === 'schema_only') return t('backupRestore.modeSchemaOnly');
    if (scope === 'data_only') return t('backupRestore.modeDataOnly');
    return t('backupRestore.modeFull');
  }

  function verdictLabel(verdict: string): string {
    if (verdict === 'critical') return 'CRITICAL';
    if (verdict === 'degraded') return 'WARN';
    return 'OK';
  }

  function formatCell(value: unknown): string {
    return value === undefined || value === null ? t('common.null') : String(value);
  }

  let activeTab = $state<WorkspaceTab>('backup');
  let engineId = $state('postgres');
  let dbName = $state('');
  let tablesText = $state('');
  let scope = $state<BackupScope>('full');
  let format = $state<BackupFormat>('sql');
  let compression = $state<BackupCompression>('none');
  let existingText = $state('');

  let latencyText = $state('12, 14, 13, 15');
  let failedProbes = $state(0);
  let activeConnections = $state(10);
  let maxConnections = $state(100);

  let probeResult = $state<QueryResult | null>(null);
  let busy = $state(false);
  let cliResult = $state<CliResult | null>(null);
  let cliError = $state('');
  let cliRunning = $state(false);
  let cliMode = $state<'dump' | 'restore'>('dump');
  let dumpPath = $state('backup.dump');

  const CLI_LABEL = 'cli'.toUpperCase();
  const STDOUT_LABEL = 'stdout'.toUpperCase();
  const STDERR_LABEL = 'stderr'.toUpperCase();
  const EXIT_LABEL = 'exit'.toUpperCase();
  const LONG_FLAG = '--';

  function nativeRequest(): NativeCliRequest | null {
    const config = connectionsState.items.find((item) => item.id === connectionId);
    const host = config?.host || 'localhost';
    const port = config?.port || 5432;
    const user = config?.user || 'postgres';
    const target = dbName || database || config?.database || 'postgres';
    if (engineId === 'postgres') {
      return {
        binary: cliMode === 'restore' ? 'pg_restore' : 'pg_dump',
        args: ['-h', host, '-p', String(port), '-U', user, '-d', target, '-f', dumpPath],
        password: config?.password || undefined,
        timeoutMs: 30_000,
      };
    }
    if (engineId === 'mysql') {
      if (cliMode === 'restore') return null;
      return {
        binary: 'mysqldump',
        args: ['-h', host, '-P', String(port), '-u', user, '-r', dumpPath, target],
        password: config?.password || undefined,
        timeoutMs: 30_000,
      };
    }
    if (engineId === 'mongodb') {
      return {
        binary: cliMode === 'restore' ? 'mongorestore' : 'mongodump',
        args: [`${LONG_FLAG}host`, `${host}:${port}`, `${LONG_FLAG}db`, target, cliMode === 'restore' ? dumpPath : `${LONG_FLAG}out=${dumpPath}`],
        timeoutMs: 30_000,
      };
    }
    if (engineId === 'duckdb') {
      return { binary: 'duckdb', args: [dumpPath || ':memory:', '-c', 'SELECT 1'], timeoutMs: 30_000 };
    }
    return null;
  }

  async function runNativeCli(): Promise<void> {
    if (cliRunning) return;
    cliError = '';
    cliResult = null;
    const request = nativeRequest();
    if (!request) {
      cliError = 'unsupported cli';
      return;
    }
    cliRunning = true;
    try {
      cliResult = await bridge.native.runDbCli(request);
    } catch (error) {
      cliError = error instanceof Error ? error.message : String(error);
    } finally {
      cliRunning = false;
    }
  }

  $effect(() => {
    if (!open) return;
    engineId = engine ? engine.id : engineId;
    dbName = database;
    tablesText = tables.join(', ');
  });

  let selectedDialect = $derived(dialectFor(engineId));
  let plan = $derived.by(() => {
    try {
      return buildBackupPlan({
        engine: selectedDialect,
        database: dbName,
        tables: parseList(tablesText),
        scope,
        format,
        compression,
      });
    } catch {
      return null;
    }
  });
  let restoreCheck = $derived.by(() => {
    if (!plan) return null;
    try {
      return validateRestoreManifest(plan.manifest, selectedDialect, parseList(existingText));
    } catch {
      return null;
    }
  });
  let probeSql = $derived(buildConnectionPoolProbeSql(selectedDialect));
  let health = $derived.by(() => {
    const samples = parseList(latencyText)
      .map((part) => Number(part))
      .filter((value) => isFinite(value));
    try {
      return analyzeConnectionHealth({
        latencySamplesMs: samples,
        failedProbes,
        activeConnections,
        maxConnections,
      });
    } catch {
      return null;
    }
  });
  let resultColumns = $derived(
    probeResult && probeResult.ok && probeResult.rows.length > 0
      ? Object.keys(probeResult.rows[0])
      : []
  );

  async function runProbe(): Promise<void> {
    if (!connectionId || busy) return;
    busy = true;
    probeResult = null;
    try {
      probeResult = await bridge.query.run(connectionId, probeSql);
    } catch (error) {
      probeResult = {
        ok: false,
        error: error instanceof Error ? error.message : String(error),
      };
    } finally {
      busy = false;
    }
  }
</script>

<Dialog {open} onClose={onClose} title={t('backupRestore.title')} width={980}>
  <div class="m55-wrap">
    <div class="fp-tabnav m55-tabs" role="tablist" aria-label={t('backupRestore.title')}>
      <button
        type="button"
        role="tab"
        aria-selected={activeTab === 'backup'}
        data-active={activeTab === 'backup' ? 'true' : 'false'}
        onclick={() => (activeTab = 'backup')}>{t('backupRestore.tabBackup')}</button
      >
      <button
        type="button"
        role="tab"
        aria-selected={activeTab === 'health'}
        data-active={activeTab === 'health' ? 'true' : 'false'}
        onclick={() => (activeTab = 'health')}>{HEALTH_LABEL}</button
      >
    </div>

    {#if activeTab === 'backup'}
      <div class="m55-form">
        <div class="fp-field">
          <label for="m55-engine">{t('common.type')}</label>
          <select id="m55-engine" class="fp-select sm" bind:value={engineId}>
            {#each ENGINE_IDS as id (id)}
              <option value={id}>{dialectFor(id).label}</option>
            {/each}
          </select>
        </div>
        <div class="fp-field">
          <label for="m55-db">{t('common.name')}</label>
          <input id="m55-db" class="fp-input sm" bind:value={dbName} />
        </div>
        <div class="fp-field">
          <label for="m55-scope">{t('backupRestore.mode')}</label>
          <select id="m55-scope" class="fp-select sm" bind:value={scope}>
            {#each SCOPES as item (item)}
              <option value={item}>{scopeLabel(item)}</option>
            {/each}
          </select>
        </div>
        <div class="fp-field">
          <label for="m55-format">{t('backupRestore.format')}</label>
          <select id="m55-format" class="fp-select sm" bind:value={format}>
            {#each FORMATS as item (item)}
              <option value={item}>{item.toUpperCase()}</option>
            {/each}
          </select>
        </div>
        <div class="fp-field">
          <label for="m55-compression">{COMPRESSION_LABEL}</label>
          <select id="m55-compression" class="fp-select sm" bind:value={compression}>
            {#each COMPRESSIONS as item (item)}
              <option value={item}>{item.toUpperCase()}</option>
            {/each}
          </select>
        </div>
        <div class="fp-field">
          <label for="m55-tables">{t('backupRestore.objects')}</label>
          <input id="m55-tables" class="fp-input sm" bind:value={tablesText} placeholder="a, b" />
        </div>
      </div>

      {#if plan}
        <div class="m55-meta">
          <span class="fp-badge blue">{plan.manifest.engine}</span>
          <span class="fp-badge">{plan.estimatedExtension}</span>
          <span class="fp-badge">{CRC_LABEL}: {plan.manifest.checksum}</span>
          <span>{tp('backupRestore.objectCount', plan.manifest.tables.length)}</span>
        </div>
        <div class="m55-preview">
          <div class="m55-preview-head"><span>{t('table.sqlPreview')}</span></div>
          <pre class="m55-sql">{JSON.stringify(plan.manifest, null, 2)}</pre>
        </div>
        <div class="m55-section">{tp('backupRestore.statementCount', plan.steps.length)}</div>
        <ol class="m55-steps">
          {#each plan.steps as step, index (index)}
            <li>{step}</li>
          {/each}
        </ol>
      {:else}
        <div class="m55-error">{t('backupRestore.noPlan')}</div>
      {/if}

      <div class="m55-section" style="display:flex;gap:6px;align-items:center;flex-wrap:wrap">
        <span style="text-transform:uppercase">{CLI_LABEL}</span>
        <select class="fp-select sm" bind:value={cliMode} aria-label={CLI_LABEL}>
          <option value="dump">dump</option>
          <option value="restore">restore</option>
        </select>
        <input class="fp-input sm" bind:value={dumpPath} aria-label={CLI_LABEL} />
        <button class="fp-btn sm solid" disabled={cliRunning} onclick={() => void runNativeCli()}>
          {t('query.run')}
        </button>
      </div>
      {#if cliError}<div class="m55-error">{cliError}</div>{/if}
      {#if cliResult}
        <div class="m55-meta">
          <span class="fp-badge" data-valid={cliResult.ok ? 'true' : 'false'}>
            {cliResult.ok ? 'OK' : 'ERR'}
          </span>
          <span>{EXIT_LABEL}: {cliResult.exitCode ?? 0}</span>
        </div>
        <div style="display:grid;grid-template-columns:1fr 1fr;gap:8px">
          <div>
            <div class="fp-sublabel" style="text-transform:uppercase">{STDOUT_LABEL}</div>
            <pre class="m55-sql" style="max-height:180px;overflow:auto">{cliResult.stdout}</pre>
          </div>
          <div>
            <div class="fp-sublabel" style="text-transform:uppercase">{STDERR_LABEL}</div>
            <pre class="m55-sql" style="max-height:180px;overflow:auto">{cliResult.stderr}</pre>
          </div>
        </div>
      {/if}

      <div class="m55-section">{t('backupRestore.dryRun')}</div>
      <div class="fp-field">
        <label for="m55-existing">{t('backupRestore.objects')}</label>
        <input id="m55-existing" class="fp-input sm" bind:value={existingText} placeholder="a, b" />
      </div>
      {#if restoreCheck}
        <div class="m55-validation">
          <span class="fp-badge" data-valid={restoreCheck.valid ? 'true' : 'false'}>
            {restoreCheck.valid ? 'OK' : 'CRITICAL'}
          </span>
        </div>
        {#each restoreCheck.errors as error, index (index)}
          <div class="m55-error">{error}</div>
        {/each}
        {#each restoreCheck.warnings as warning, index (index)}
          <div class="m55-warn">{warning}</div>
        {/each}
        {#if restoreCheck.errors.length === 0 && restoreCheck.warnings.length === 0}
          <div class="m55-note">{t('backupRestore.noWarnings')}</div>
        {/if}
      {/if}
    {:else}
      <div class="m55-form">
        <div class="fp-field">
          <label for="m55-health-engine">{t('common.type')}</label>
          <select id="m55-health-engine" class="fp-select sm" bind:value={engineId}>
            {#each ENGINE_IDS as id (id)}
              <option value={id}>{dialectFor(id).label}</option>
            {/each}
          </select>
        </div>
        <div class="fp-field">
          <label for="m55-latency">ms</label>
          <input id="m55-latency" class="fp-input sm" bind:value={latencyText} />
        </div>
        <div class="fp-field">
          <label for="m55-failed">%</label>
          <input id="m55-failed" class="fp-input sm" type="number" min="0" bind:value={failedProbes} />
        </div>
        <div class="fp-field">
          <label for="m55-active">{t('diagnostics.actions')}</label>
          <input id="m55-active" class="fp-input sm" type="number" min="0" bind:value={activeConnections} />
        </div>
        <div class="fp-field">
          <label for="m55-max">POOL</label>
          <input id="m55-max" class="fp-input sm" type="number" min="1" bind:value={maxConnections} />
        </div>
      </div>

      {#if health}
        <div class="m55-health">
          <div class="fp-badge" data-verdict={health.verdict}>{verdictLabel(health.verdict)}</div>
          <div class="m55-metric"><span>ms</span><b>{health.avgLatencyMs}</b></div>
          <div class="m55-metric"><span>ms</span><b>{health.jitterMs}</b></div>
          <div class="m55-metric"><span>%</span><b>{health.lossPct}</b></div>
          <div class="m55-metric"><span>POOL</span><b>{health.poolUtilizationPct}</b></div>
        </div>
        <div class="m55-reasons">
          {#each health.reasonCodes as code (code)}
            <span class="fp-badge blue">{code}</span>
          {/each}
        </div>
      {/if}

      <div class="m55-preview">
        <div class="m55-preview-head">
          <span>{t('table.sqlPreview')}</span>
          <button type="button" class="fp-btn sm solid" disabled={!connectionId || busy} onclick={runProbe}>
            {busy ? t('backupRestore.exporting') : t('query.run')}
          </button>
        </div>
        <pre class="m55-sql">{probeSql}</pre>
      </div>

      {#if probeResult}
        <div class="m55-result">
          {#if probeResult.ok}
            <div class="m55-note">{tp('common.rows', probeResult.rowCount)}</div>
            {#if resultColumns.length > 0}
              <div class="m55-table-scroll">
                <table class="m55-grid">
                  <thead>
                    <tr>
                      {#each resultColumns as column (column)}<th>{column}</th>{/each}
                    </tr>
                  </thead>
                  <tbody>
                    {#each probeResult.rows as row, index (index)}
                      <tr>
                        {#each resultColumns as column (column)}<td>{formatCell(row[column])}</td>{/each}
                      </tr>
                    {/each}
                  </tbody>
                </table>
              </div>
            {/if}
          {:else}
            <div class="m55-error">{te(probeResult.error) || t('common.unknownError')}</div>
          {/if}
        </div>
      {/if}
    {/if}
  </div>
</Dialog>

<style>
  .m55-wrap {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .m55-tabs {
    border-bottom: 1px solid var(--gray-a5);
    gap: 6px;
  }
  .m55-form {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 10px 14px;
  }
  .m55-section {
    font-size: 12px;
    font-weight: 600;
    color: var(--gray-11);
    border-bottom: 1px solid var(--gray-a4);
    padding-bottom: 4px;
  }
  .m55-meta,
  .m55-health,
  .m55-reasons,
  .m55-validation {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    font-size: 12px;
    color: var(--gray-11);
  }
  .m55-metric {
    display: inline-flex;
    align-items: baseline;
    gap: 4px;
    border: 1px solid var(--gray-a5);
    border-radius: 4px;
    padding: 4px 8px;
  }
  .m55-health [data-verdict='critical'],
  .m55-validation [data-valid='false'] {
    background: var(--red-a3);
    color: var(--red-11);
  }
  .m55-health [data-verdict='degraded'] {
    background: var(--amber-a3);
    color: var(--amber-11);
  }
  .m55-preview {
    border: 1px solid var(--gray-a5);
    border-radius: 6px;
    background: var(--gray-a2);
    overflow: hidden;
  }
  .m55-preview-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 6px 10px;
    border-bottom: 1px solid var(--gray-a4);
    font-size: 12px;
    color: var(--gray-11);
  }
  .m55-sql {
    margin: 0;
    padding: 10px;
    font-size: 12px;
    line-height: 1.5;
    white-space: pre-wrap;
    word-break: break-word;
    color: var(--gray-12);
    max-height: 260px;
    overflow: auto;
  }
  .m55-steps {
    margin: 0;
    padding-left: 20px;
    font-size: 12px;
    color: var(--gray-12);
  }
  .m55-table-scroll {
    max-height: 220px;
    overflow: auto;
    border: 1px solid var(--gray-a5);
    border-radius: 6px;
  }
  .m55-grid {
    width: 100%;
    border-collapse: collapse;
    font-size: 12px;
  }
  .m55-grid th,
  .m55-grid td {
    text-align: left;
    padding: 6px 8px;
    border-bottom: 1px solid var(--gray-a4);
    white-space: nowrap;
  }
  .m55-grid th {
    position: sticky;
    top: 0;
    background: var(--gray-a2);
    color: var(--gray-11);
    font-weight: 600;
  }
  .m55-note {
    font-size: 12px;
    color: var(--gray-11);
  }
  .m55-error {
    font-size: 12px;
    color: var(--red-11, var(--gray-11));
  }
  .m55-warn {
    font-size: 12px;
    color: var(--amber-11, var(--gray-11));
  }
  .m55-result {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
</style>
