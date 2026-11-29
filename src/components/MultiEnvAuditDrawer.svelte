<script lang="ts">
  import { untrack } from 'svelte';
  import Dialog from './ui/Dialog.svelte';
  import Icon from './Icon.svelte';
  import { bridge } from '@/lib/bridge';
  import { te, t, tp } from '@/lib/i18n';
  import {
    appendAuditEntry,
    classifySqlStatement,
    compareMultiEnvResults,
    exportAuditTrailCsv,
    exportAuditTrailJson,
    type AuditEntry,
    type EnvCompareItem,
    type SqlCategory,
  } from '@/lib/multiEnvRunner';

  let {
    open,
    connections = [],
    initialSql = '',
    auditEntries = [],
    onClose,
  }: {
    open: boolean;
    connections?: { id: string; name: string }[];
    initialSql?: string;
    auditEntries?: AuditEntry[];
    onClose: () => void;
  } = $props();

  let tab = $state<'compare' | 'audit'>('compare');
  let sql = $state(untrack(() => initialSql));
  let selected = $state<string[]>(untrack(() => connections.map((item) => item.id)));
  let entries = $state<AuditEntry[]>(untrack(() => [...auditEntries]));
  let category = $state<SqlCategory | ''>('');
  let items = $state<EnvCompareItem[]>([]);
  let status = $state<'in_sync' | 'drifted' | 'error'>('in_sync');
  let message = $state('');
  let busy = $state(false);

  const filtered = $derived(category ? entries.filter((entry) => entry.category === category) : entries);

  function toggleConnection(id: string) {
    selected = selected.includes(id) ? selected.filter((item) => item !== id) : [...selected, id];
  }

  async function runCompare() {
    if (!sql.trim()) return;
    busy = true;
    message = '';
    try {
      const chosen = connections.filter((item) => selected.includes(item.id));
      const runs = await Promise.all(
        chosen.map(async (item) => {
          const started = Date.now();
          const result = await bridge.query.run(item.id, sql);
          const durationMs = result.ok ? result.elapsedMs : Date.now() - started;
          entries = appendAuditEntry(entries, {
            connectionId: item.id,
            sql,
            category: classifySqlStatement(sql),
            rowCount: result.ok ? result.rowCount : null,
            durationMs,
            status: result.ok ? 'ok' : 'error',
            ...(result.ok ? {} : { error: result.error }),
          });
          if (!result.ok) {
            return { envId: item.id, label: item.name, columns: [], rows: [], durationMs, error: result.error };
          }
          return {
            envId: item.id,
            label: item.name,
            columns: result.fields.map((field) => field.name),
            rows: result.rows,
            durationMs,
          };
        })
      );
      const comparison = compareMultiEnvResults(runs);
      items = comparison.items;
      status = comparison.status;
    } catch (error) {
      message = error instanceof Error ? error.message : String(error);
    } finally {
      busy = false;
    }
  }

  async function exportAudit(format: 'csv' | 'json') {
    const text = format === 'csv' ? exportAuditTrailCsv(filtered) : exportAuditTrailJson(filtered);
    const result = await bridge.saveTextFile(
      `flashdb-audit.${format}`,
      text,
      format === 'json' ? 'application/json;charset=utf-8' : 'text/csv;charset=utf-8'
    );
    message = result.canceled
      ? t('logs.exportCanceled')
      : result.ok
        ? t('logs.exportDone', { path: result.path ?? '' })
        : t('logs.exportFailed', { error: result.error ?? '' });
  }
</script>

<Dialog
  {open}
  onClose={() => onClose()}
  title={t('workspaceTools.title')}
  description={t('workspaceTools.description')}
  width={860}
>
  <div class="fp-ma-tabs" role="tablist" aria-label={t('workspaceTools.title')}>
    <button
      type="button"
      role="tab"
      aria-selected={tab === 'compare'}
      class="fp-btn sm"
      class:soft={tab === 'compare'}
      onclick={() => (tab = 'compare')}
    >
      {t('workspaceTools.dataDiff')}
    </button>
    <button
      type="button"
      role="tab"
      aria-selected={tab === 'audit'}
      class="fp-btn sm"
      class:soft={tab === 'audit'}
      onclick={() => (tab = 'audit')}
    >
      {t('logs.title')}
    </button>
  </div>

  {#if tab === 'compare'}
    <div class="fp-ma-toolbar">
      <span class="fp-sublabel">{t('logs.allConnections')}</span>
      {#each connections as item (item.id)}
        <label class="fp-ma-check">
          <input
            type="checkbox"
            checked={selected.includes(item.id)}
            onchange={() => toggleConnection(item.id)}
          />
          <span>{item.name}</span>
        </label>
      {/each}
    </div>
    <textarea
      class="fp-textarea"
      rows="5"
      bind:value={sql}
      spellcheck="false"
      aria-label={t('common.sql')}
    ></textarea>
    <div class="fp-ma-toolbar">
      <button class="fp-btn solid" onclick={() => void runCompare()} disabled={busy || selected.length === 0}>
        {t('workspaceTools.run')}
      </button>
      <span class="fp-badge">{status}</span>
    </div>
    <div class="fp-ma-list">
      {#each items as item (item.envId)}
        <div class="fp-ma-row">
          <span>{item.label}</span>
          <span class="fp-badge">
            {item.error ? 'ERR' : item.matchesBaseline ? 'OK' : 'DRIFT'}
          </span>
          <span class="fp-sublabel">{tp('common.rows', item.rowCount)}</span>
          <span class="fp-sublabel">CRC {item.fingerprint}</span>
          <span class="fp-sublabel">{t('common.milliseconds', { count: item.durationMs })}</span>
          {#if item.error}<span class="fp-sublabel">{te(item.error) || item.error}</span>{/if}
        </div>
      {:else}
        <div class="fp-sublabel fp-ma-empty">{t('common.noItems')}</div>
      {/each}
    </div>
  {:else}
    <div class="fp-ma-toolbar">
      <label class="fp-field">
        <span>{t('logs.level')}</span>
        <select class="fp-select" bind:value={category}>
          <option value="">{t('logs.allLevels')}</option>
          <option value="READ">READ</option>
          <option value="DML">DML</option>
          <option value="DDL">DDL</option>
          <option value="ADMIN">ADMIN</option>
        </select>
      </label>
      <button class="fp-btn sm" onclick={() => void exportAudit('csv')} disabled={filtered.length === 0}>
        {t('result.exportCsv')}
      </button>
      <button class="fp-btn sm" onclick={() => void exportAudit('json')} disabled={filtered.length === 0}>
        {t('result.exportJson')}
      </button>
    </div>
    <div class="fp-ma-list">
      {#each filtered as entry (entry.id)}
        <div class="fp-ma-row">
          <span class="fp-badge">{entry.category}</span>
          <span class="fp-sublabel">{entry.connectionId}</span>
          <span class="fp-ma-sql">{entry.sql}</span>
          <span class="fp-sublabel">{tp('common.rows', entry.rowCount ?? 0)}</span>
          <span class="fp-sublabel">{t('common.milliseconds', { count: entry.durationMs })}</span>
          <span class="fp-badge">{entry.status === 'ok' ? 'OK' : 'ERR'}</span>
        </div>
      {:else}
        <div class="fp-sublabel fp-ma-empty">{t('logs.empty')}</div>
      {/each}
    </div>
  {/if}

  {#if message}
    <div class="fp-sublabel fp-ma-message">{message}</div>
  {/if}

  {#snippet footer()}
    <button class="fp-btn ghost" onclick={() => onClose()}>{t('common.close')}</button>
  {/snippet}
</Dialog>

<style>
  .fp-ma-tabs { display: flex; gap: 6px; margin-bottom: 10px; }
  .fp-ma-toolbar { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; margin-bottom: 10px; }
  .fp-ma-check { display: flex; align-items: center; gap: 5px; font-size: 12px; }
  .fp-ma-list { max-height: 400px; overflow: auto; border-top: 1px solid var(--gray-a4); }
  .fp-ma-row { display: flex; gap: 8px; align-items: center; padding: 6px 2px; border-bottom: 1px solid var(--gray-a3); font-size: 11.5px; }
  .fp-ma-sql { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .fp-ma-empty { padding: 16px 4px; }
  .fp-ma-message { padding: 6px 0; }
</style>
