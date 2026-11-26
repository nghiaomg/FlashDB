<script lang="ts">
  import Icon from './Icon.svelte';
  import { te, t } from '@/lib/i18n';
  import { bridge } from '@/lib/bridge';
  import { kindOf } from '@/stores/connections.svelte';

  let { connectionId }: { connectionId: string } = $props();

  type DiagnosticsTool = 'active' | 'locks' | 'slow' | 'size' | 'unused' | 'hitrate';

  const TOOLS: Array<{ id: DiagnosticsTool; icon: string; labelKey: string }> = [
    { id: 'active', icon: 'activity', labelKey: 'diagnostics.activeQueries' },
    { id: 'locks', icon: 'lock', labelKey: 'diagnostics.lockContention' },
    { id: 'slow', icon: 'clock', labelKey: 'diagnostics.slowestQueries' },
    { id: 'size', icon: 'database', labelKey: 'diagnostics.tablesSize' },
    { id: 'unused', icon: 'search', labelKey: 'diagnostics.unusedIndexes' },
    { id: 'hitrate', icon: 'zap', labelKey: 'diagnostics.cacheHitRates' },
  ];

  let activeTool = $state<DiagnosticsTool>('active');
  let rows = $state<Record<string, unknown>[]>([]);
  let fields = $state<string[]>([]);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let pgStatEnabled = $state<boolean | null>(null);
  let autoRefresh = $state(false);
  let locksMode = $state<'contentions' | 'all'>('contentions');
  let refreshKey = $state(0);
  let loadToken = 0;

  const isPostgres = $derived(kindOf(connectionId) === 'postgres');

  const toolTitle = $derived(
    activeTool === 'active'
      ? t('diagnostics.activeQueriesTitle')
      : activeTool === 'locks'
        ? locksMode === 'contentions'
          ? t('diagnostics.lockContentionTitle')
          : t('diagnostics.activeLocksTitle')
        : activeTool === 'slow'
          ? t('diagnostics.slowestQueriesTitle')
          : activeTool === 'size'
            ? t('diagnostics.tablesSizeTitle')
            : activeTool === 'unused'
              ? t('diagnostics.unusedIndexesTitle')
              : t('diagnostics.cacheHitRatesTitle')
  );

  const supportsLive = $derived(activeTool === 'active' || activeTool === 'locks');

  $effect(() => {
    if (!isPostgres) {
      loadToken += 1;
      loading = false;
      rows = [];
      fields = [];
      error = null;
      return;
    }
    const tool = activeTool;
    const conn = connectionId;
    void refreshKey;
    const token = ++loadToken;
    loading = true;
    error = null;
    void loadData(tool, conn, token);
  });

  $effect(() => {
    if (!autoRefresh || !supportsLive) return;
    const timer = setInterval(() => {
      refreshKey += 1;
    }, 2000);
    return () => clearInterval(timer);
  });

  function isQueryField(field: string): boolean {
    const lower = field.toLowerCase();
    return lower.includes('query') || lower.includes('template');
  }

  function setResult(nextRows: Record<string, unknown>[]) {
    rows = nextRows;
    fields = nextRows.length > 0 ? Object.keys(nextRows[0]) : [];
  }

  async function loadData(tool: DiagnosticsTool, conn: string, token: number) {
    try {
      if (tool === 'locks') {
        const sql = `
          SELECT
            blocked_locks.pid     AS "Blocked PID",
            blocked_activity.usename  AS "Blocked User",
            blocked_activity.query    AS "Blocked Query",
            blocking_locks.pid    AS "Blocking PID",
            blocking_activity.usename AS "Blocking User",
            blocking_activity.query   AS "Blocking Query",
            blocked_locks.mode    AS "Lock Mode",
            substring(cast(now() - blocked_activity.query_start as text) from 1 for 8) AS "Wait Time"
          FROM pg_catalog.pg_locks         blocked_locks
          JOIN pg_catalog.pg_stat_activity blocked_activity ON blocked_activity.pid = blocked_locks.pid
          JOIN pg_catalog.pg_locks         blocking_locks
              ON blocking_locks.locktype = blocked_locks.locktype
              AND blocking_locks.database IS NOT DISTINCT FROM blocked_locks.database
              AND blocking_locks.relation IS NOT DISTINCT FROM blocked_locks.relation
              AND blocking_locks.page IS NOT DISTINCT FROM blocked_locks.page
              AND blocking_locks.tuple IS NOT DISTINCT FROM blocked_locks.tuple
              AND blocking_locks.virtualxid IS NOT DISTINCT FROM blocked_locks.virtualxid
              AND blocking_locks.transactionid IS NOT DISTINCT FROM blocked_locks.transactionid
              AND blocking_locks.classid IS NOT DISTINCT FROM blocked_locks.classid
              AND blocking_locks.objid IS NOT DISTINCT FROM blocked_locks.objid
              AND blocking_locks.objsubid IS NOT DISTINCT FROM blocked_locks.objsubid
              AND blocking_locks.pid != blocked_locks.pid
          JOIN pg_catalog.pg_stat_activity blocking_activity ON blocking_activity.pid = blocking_locks.pid
          WHERE NOT blocked_locks.granted;
        `;
        const res = await bridge.query.run(conn, sql);
        if (token !== loadToken) return;
        if (!res.ok) {
          error = te(res.error) || t('diagnostics.failedLockContentions');
          return;
        }
        if (res.rows.length > 0) {
          locksMode = 'contentions';
          setResult(res.rows);
          return;
        }
        const fallbackSql = `
          SELECT
            l.pid AS "PID",
            a.usename AS "User",
            l.locktype AS "Lock Type",
            l.mode AS "Lock Mode",
            l.granted AS "Granted",
            a.query AS "Active Query"
          FROM pg_locks l
          JOIN pg_stat_activity a ON a.pid = l.pid
          WHERE l.pid != pg_backend_pid()
          ORDER BY l.pid;
        `;
        const fallback = await bridge.query.run(conn, fallbackSql);
        if (token !== loadToken) return;
        if (fallback.ok) {
          locksMode = 'all';
          setResult(fallback.rows);
        } else {
          error = te(fallback.error) || t('diagnostics.failedActiveLocks');
        }
        return;
      }

      if (tool === 'slow') {
        const check = await bridge.query.run(
          conn,
          "SELECT EXISTS (SELECT 1 FROM pg_extension WHERE extname = 'pg_stat_statements') AS enabled;"
        );
        if (token !== loadToken) return;
        let enabled = false;
        if (check.ok && check.rows.length > 0) enabled = Boolean(check.rows[0].enabled);
        pgStatEnabled = enabled;
        if (!enabled) {
          rows = [];
          fields = [];
          return;
        }
        const checkCols = await bridge.query.run(
          conn,
          "SELECT column_name FROM information_schema.columns WHERE table_name = 'pg_stat_statements' AND column_name = 'total_exec_time';"
        );
        if (token !== loadToken) return;
        const hasNewCol = checkCols.ok && checkCols.rows.length > 0;
        const totalCol = hasNewCol ? 'total_exec_time' : 'total_time';
        const meanCol = hasNewCol ? 'mean_exec_time' : 'mean_time';
        const res = await bridge.query.run(
          conn,
          `
          SELECT
            calls AS "Calls",
            round(${totalCol}::numeric, 2) AS "Total Time (ms)",
            round(${meanCol}::numeric, 2) AS "Mean Time (ms)",
            rows AS "Rows",
            query AS "Query Template"
          FROM pg_stat_statements
          ORDER BY ${totalCol} DESC
          LIMIT 20;
        `
        );
        if (token !== loadToken) return;
        if (res.ok) setResult(res.rows);
        else error = te(res.error) || t('diagnostics.failedData');
        return;
      }

      let sql = '';
      if (tool === 'active') {
        sql = `
          SELECT
            pid AS "PID",
            usename AS "User",
            client_addr AS "Client IP",
            substring(cast(now() - query_start as text) from 1 for 8) AS "Duration",
            state AS "State",
            query AS "Query"
          FROM pg_stat_activity
          WHERE state != 'idle' AND query NOT LIKE '%pg_stat_activity%' AND pid != pg_backend_pid()
          ORDER BY now() - query_start DESC;
        `;
      } else if (tool === 'size') {
        sql = `
          SELECT
            schemaname AS "Schema",
            relname AS "Table Name",
            pg_size_pretty(pg_total_relation_size(relid)) AS "Total Size",
            pg_size_pretty(pg_relation_size(relid)) AS "Table Size",
            pg_size_pretty(pg_total_relation_size(relid) - pg_relation_size(relid)) AS "Index Size",
            n_live_tup AS "Row Estimate"
          FROM pg_stat_user_tables
          ORDER BY pg_total_relation_size(relid) DESC
          LIMIT 20;
        `;
      } else if (tool === 'unused') {
        sql = `
          SELECT
            schemaname AS "Schema",
            relname AS "Table",
            indexrelname AS "Index Name",
            idx_scan AS "Index Scans"
          FROM pg_stat_user_indexes
          JOIN pg_index USING(indexrelid)
          WHERE idx_scan = 0 AND indisunique = 'f'
          ORDER BY indexrelname;
        `;
      } else if (tool === 'hitrate') {
        sql = `
          SELECT
            'Index Hit Rate' AS "Metric",
            coalesce(round(100.0 * sum(idx_blks_hit) / nullif(sum(idx_blks_hit + idx_blks_read), 0), 2), 0.0) AS "Rate (%)"
          FROM pg_statio_user_indexes
          UNION ALL
          SELECT
            'Table Cache Hit Rate' AS "Metric",
            coalesce(round(100.0 * sum(heap_blks_hit) / nullif(sum(heap_blks_hit + heap_blks_read), 0), 2), 0.0) AS "Rate (%)"
          FROM pg_statio_user_tables;
        `;
      }
      const res = await bridge.query.run(conn, sql);
      if (token !== loadToken) return;
      if (res.ok) setResult(res.rows);
      else error = te(res.error) || t('diagnostics.failedData');
    } catch (err) {
      if (token !== loadToken) return;
      error = te(err instanceof Error ? err.message : null) || t('diagnostics.failedData');
    } finally {
      if (token === loadToken) loading = false;
    }
  }

  async function cancelQuery(pid: unknown, force: boolean) {
    const pidNumber = Number(pid);
    if (!Number.isFinite(pidNumber)) return;
    const action = force ? 'pg_terminate_backend' : 'pg_cancel_backend';
    try {
      const res = await bridge.query.run(connectionId, `SELECT ${action}(${pidNumber}) AS ok;`);
      if (res.ok && res.rows.length > 0 && Boolean(res.rows[0].ok)) {
        error = null;
        refreshKey += 1;
      } else {
        error = te(res.ok ? null : res.error) ||
          (force ? t('diagnostics.terminationFailed') : t('diagnostics.cancelFailed'));
      }
    } catch (err) {
      error = te(err instanceof Error ? err.message : null) ||
        (force ? t('diagnostics.terminationFailed') : t('diagnostics.cancelFailed'));
    }
  }

  async function enablePgStat() {
    loading = true;
    error = null;
    try {
      const res = await bridge.query.run(
        connectionId,
        'CREATE EXTENSION IF NOT EXISTS pg_stat_statements;'
      );
      if (res.ok) {
        pgStatEnabled = null;
        refreshKey += 1;
      } else {
        error = te(res.error) || t('diagnostics.enableFailed');
        loading = false;
      }
    } catch (err) {
      error = te(err instanceof Error ? err.message : null) || t('diagnostics.enableFailed');
      loading = false;
    }
  }
</script>

<div class="fp-diagnostics">
  <div class="fp-diagnostics-head">
    <h2 class="fp-diag-page-title">{t('diagnostics.title')}</h2>
    {#if isPostgres}
      <button
        class="fp-btn sm ghost"
        style="margin-left:auto"
        onclick={() => (refreshKey += 1)}
        disabled={loading}
      >
        <Icon name="refresh" size={12} /> {t('common.refresh')}
      </button>
    {/if}
  </div>

  {#if !isPostgres}
    <div class="fp-diagnostics-body">
      <div class="fp-callout blue">{t('diagnostics.postgresOnly')}</div>
    </div>
  {:else}
    <div class="fp-diag-layout">
      <nav class="fp-diag-menu">
        {#each TOOLS as tool (tool.id)}
          <button
            class="fp-btn sm"
            class:solid={activeTool === tool.id}
            class:ghost={activeTool !== tool.id}
            style="justify-content:flex-start"
            onclick={() => (activeTool = tool.id)}
          >
            <Icon name={tool.icon} size={13} />
            <span>{t(tool.labelKey)}</span>
          </button>
        {/each}
      </nav>

      <div class="fp-diag-main">
        <div class="fp-diag-toolbar">
          <h3 class="fp-diag-card-title">{toolTitle}</h3>
          {#if supportsLive}
            <button
              class="fp-btn sm"
              class:solid={autoRefresh}
              class:outline={!autoRefresh}
              onclick={() => (autoRefresh = !autoRefresh)}
            >
              <span class="fp-live-dot" data-on={autoRefresh}></span>
              {autoRefresh
                ? t('diagnostics.liveMonitoring')
                : t('diagnostics.startLiveMonitor')}
            </button>
          {/if}
        </div>

        <div class="fp-diag-card">
          {#if loading}
            <div class="fp-diag-empty">
              <span class="fp-spinner"></span>
            </div>
          {:else if error}
            <div class="fp-diag-empty">
              <div class="fp-callout red">{error}</div>
            </div>
          {:else if activeTool === 'slow' && pgStatEnabled === false}
            <div class="fp-diag-empty fp-diag-extension">
              <Icon name="alert" size={20} />
              <div class="fp-diag-card-title">{t('diagnostics.extensionMissingTitle')}</div>
              <p>{t('diagnostics.extensionMissingDescription')}</p>
              <button class="fp-btn solid sm" onclick={enablePgStat}>
                {t('diagnostics.enableExtension')}
              </button>
            </div>
          {:else if rows.length === 0}
            <div class="fp-diag-empty">{t('diagnostics.noData')}</div>
          {:else}
            <div class="fp-diag-table-wrap">
              <table class="fp-diag-table">
                <thead>
                  <tr>
                    {#each fields as field (field)}
                      <th>{field}</th>
                    {/each}
                    {#if supportsLive}
                      <th style={activeTool === 'locks' && locksMode === 'contentions'
                        ? 'width:240px'
                        : 'width:130px'}>
                        {t('diagnostics.actions')}
                      </th>
                    {/if}
                  </tr>
                </thead>
                <tbody>
                  {#each rows as row, index (index)}
                    <tr>
                      {#each fields as field (field)}
                        {@const value = row[field]}
                        <td>
                          {#if isQueryField(field)}
                            <div class="fp-diag-query-cell">{String(value ?? '')}</div>
                          {:else if typeof value === 'object' && value !== null}
                            {JSON.stringify(value)}
                          {:else if value === null || value === undefined}
                            <span class="fp-null">{t('common.null')}</span>
                          {:else}
                            {value}
                          {/if}
                        </td>
                      {/each}

                      {#if activeTool === 'active'}
                        <td>
                          <div class="fp-diag-actions">
                            <button
                              class="fp-btn soft xs"
                              onclick={() => cancelQuery(row['PID'], false)}
                            >
                              {t('diagnostics.cancel')}
                            </button>
                            <button
                              class="fp-btn danger xs"
                              onclick={() => cancelQuery(row['PID'], true)}
                            >
                              {t('diagnostics.kill')}
                            </button>
                          </div>
                        </td>
                      {:else if activeTool === 'locks'}
                        <td>
                          {#if locksMode === 'contentions'}
                            <div style="display:flex;flex-direction:column;gap:6px">
                              <div class="fp-diag-actions" style="align-items:center">
                                <span class="fp-diag-pid blocked-label">
                                  {t('diagnostics.blocking', {
                                    pid: String(row['Blocking PID'] ?? ''),
                                  })}
                                </span>
                                <button
                                  class="fp-btn soft xs"
                                  onclick={() => cancelQuery(row['Blocking PID'], false)}
                                >
                                  {t('diagnostics.cancel')}
                                </button>
                                <button
                                  class="fp-btn danger xs"
                                  onclick={() => cancelQuery(row['Blocking PID'], true)}
                                >
                                  {t('diagnostics.kill')}
                                </button>
                              </div>
                              <div class="fp-diag-actions" style="align-items:center">
                                <span class="fp-diag-pid blocked-label">
                                  {t('diagnostics.blocked', {
                                    pid: String(row['Blocked PID'] ?? ''),
                                  })}
                                </span>
                                <button
                                  class="fp-btn soft xs"
                                  onclick={() => cancelQuery(row['Blocked PID'], false)}
                                >
                                  {t('diagnostics.cancel')}
                                </button>
                                <button
                                  class="fp-btn danger xs"
                                  onclick={() => cancelQuery(row['Blocked PID'], true)}
                                >
                                  {t('diagnostics.kill')}
                                </button>
                              </div>
                            </div>
                          {:else}
                            <div class="fp-diag-actions">
                              <button
                                class="fp-btn soft xs"
                                onclick={() => cancelQuery(row['PID'], false)}
                              >
                                {t('diagnostics.cancel')}
                              </button>
                              <button
                                class="fp-btn danger xs"
                                onclick={() => cancelQuery(row['PID'], true)}
                              >
                                {t('diagnostics.kill')}
                              </button>
                            </div>
                          {/if}
                        </td>
                      {/if}
                    </tr>
                  {/each}
                </tbody>
              </table>
            </div>
          {/if}
        </div>
      </div>
    </div>
  {/if}
</div>

<style>
  .fp-diag-page-title {
    font-size: 13.5px;
    font-weight: 600;
    margin: 0;
    color: var(--gray-12);
  }
  .fp-diag-layout {
    display: flex;
    flex: 1;
    min-height: 0;
    overflow: hidden;
  }
  .fp-diag-menu {
    width: 200px;
    min-width: 200px;
    border-right: 1px solid var(--gray-a4);
    padding: 12px;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .fp-diag-menu button {
    justify-content: flex-start;
    text-align: left;
    gap: 7px;
  }
  .fp-diag-main {
    flex: 1;
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
    padding: 12px;
    gap: 10px;
  }
  .fp-diag-toolbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }
  .fp-diag-card {
    flex: 1;
    min-height: 0;
    margin-bottom: 0;
    display: flex;
    flex-direction: column;
  }
  .fp-diag-card > .fp-diag-table-wrap {
    flex: 1;
    min-height: 0;
    overflow: auto;
  }
  .fp-diag-extension {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 10px;
    min-height: 100%;
  }
  .fp-diag-extension p {
    max-width: 480px;
    margin: 0;
    text-align: center;
    font-size: 12.5px;
    color: var(--gray-11);
    line-height: 1.5;
  }
  .fp-diag-table-wrap {
    overflow: auto;
  }  .fp-diag-table {
    border-collapse: collapse;
    width: 100%;
    font-size: 12px;
  }
  .fp-diag-table th,
  .fp-diag-table td {
    text-align: left;
    padding: 7px 10px;
    border-bottom: 1px solid var(--gray-a3);
    vertical-align: middle;
  }
  .fp-diag-table th {
    position: sticky;
    top: 0;
    z-index: 1;
    background: var(--gray-a2);
    color: var(--gray-11);
    font-weight: 600;
    white-space: nowrap;
  }
  .fp-diag-table tbody tr:hover td {
    background: var(--gray-a2);
  }
  .fp-diag-pid {
    font-size: 11px;
    color: var(--red-11);
    white-space: nowrap;
  }
  .blocked-label {
    color: var(--amber-11);
  }
</style>
