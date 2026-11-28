<script lang="ts">
  import Dialog from './ui/Dialog.svelte';
  import Icon from './Icon.svelte';
  import { bridge } from '@/lib/bridge';
  import { t, tp } from '@/lib/i18n';
  import {
    clearLogs,
    filterLogs,
    formatLogsForExport,
    logsState,
    type LogLevel,
  } from '@/stores/logs.svelte';

  let {
    open,
    onClose,
    connectionId,
  }: {
    open: boolean;
    onClose: () => void;
    connectionId: string;
  } = $props();

  let level = $state<LogLevel | ''>('');
  let scope = $state<'current' | 'all'>('current');
  let query = $state('');
  let expanded = $state<string[]>([]);
  let message = $state('');

  const entries = $derived(
    filterLogs({
      level: level || undefined,
      connectionId: scope === 'current' ? connectionId || undefined : undefined,
      query,
    })
  );

  function levelLabel(value: LogLevel): string {
    if (value === 'info') return t('logs.levelInfo');
    if (value === 'warn') return t('logs.levelWarn');
    if (value === 'error') return t('logs.levelError');
    return t('logs.levelQuery');
  }

  function toggleDetail(id: string) {
    expanded = expanded.includes(id) ? expanded.filter((item) => item !== id) : [...expanded, id];
  }

  async function exportLogs(format: 'text' | 'json') {
    const text = formatLogsForExport(entries, format);
    const result = await bridge.saveTextFile(
      `flashdb-logs.${format}`,
      text,
      format === 'json' ? 'application/json;charset=utf-8' : 'text/plain;charset=utf-8'
    );
    message = result.canceled
      ? t('logs.exportCanceled')
      : result.ok
        ? t('logs.exportDone', { path: result.path ?? '' })
        : t('logs.exportFailed', { error: result.error ?? '' });
  }

  function clearVisible() {
    clearLogs(scope === 'current' ? connectionId || undefined : undefined);
    message = t('logs.cleared');
  }
</script>

<Dialog
  {open}
  onClose={() => onClose()}
  title={t('logs.title')}
  description={t('logs.description')}
  width={860}
>
  <div class="fp-panel-toolbar">
    <label class="fp-field">
      <span>{t('logs.level')}</span>
      <select class="fp-select" bind:value={level}>
        <option value="">{t('logs.allLevels')}</option>
        <option value="info">{t('logs.levelInfo')}</option>
        <option value="warn">{t('logs.levelWarn')}</option>
        <option value="error">{t('logs.levelError')}</option>
        <option value="query">{t('logs.levelQuery')}</option>
      </select>
    </label>
    <label class="fp-field">
      <span>{t('logs.scope')}</span>
      <select class="fp-select" bind:value={scope}>
        <option value="current">{t('logs.currentConnection')}</option>
        <option value="all">{t('logs.allConnections')}</option>
      </select>
    </label>
    <label class="fp-field fp-panel-grow">
      <span>{t('logs.search')}</span>
      <input class="fp-input" type="search" bind:value={query} placeholder={t('logs.searchPlaceholder')} />
    </label>
  </div>

  <div class="fp-panel-actions">
    <button class="fp-btn sm" onclick={() => void exportLogs('text')} disabled={entries.length === 0}>
      <Icon name="download" size={12} /> {t('logs.exportText')}
    </button>
    <button class="fp-btn sm" onclick={() => void exportLogs('json')} disabled={entries.length === 0}>
      <Icon name="download" size={12} /> {t('logs.exportJson')}
    </button>
    <button class="fp-btn sm danger" onclick={clearVisible} disabled={logsState.items.length === 0}>
      <Icon name="trash" size={12} /> {t('logs.clear')}
    </button>
  </div>

  {#if message}
    <div class="fp-sublabel fp-panel-message">{message}</div>
  {/if}

  <div class="fp-panel-list">
    {#if entries.length === 0}
      <div class="fp-sublabel fp-panel-empty">{t('logs.empty')}</div>
    {:else}
      {#each entries as entry (entry.id)}
        <div class="fp-log-row">
          <div class="fp-log-main">
            <span class="fp-badge">{new Date(entry.timestamp).toLocaleTimeString()}</span>
            <span class="fp-badge" data-level={entry.level}>{levelLabel(entry.level)}</span>
            <span class="fp-log-message">{entry.message}</span>
            {#if entry.durationMs !== undefined}
              <span class="fp-sublabel">{t('logs.duration', { ms: entry.durationMs })}</span>
            {/if}
            {#if entry.rowCount !== undefined}
              <span class="fp-sublabel">{tp('logs.rows', entry.rowCount)}</span>
            {/if}
            <button class="fp-icon-btn sm" onclick={() => toggleDetail(entry.id)} aria-expanded={expanded.includes(entry.id)}>
              <Icon name={expanded.includes(entry.id) ? 'chevron-up' : 'chevron-down'} size={12} />
            </button>
          </div>
          {#if expanded.includes(entry.id)}
            <div class="fp-log-detail">
              <div>{t('logs.engine')}: {entry.engine ?? '-'}</div>
              <div>{t('logs.connection')}: {entry.connectionId ?? '-'}</div>
              {#if entry.detail}<pre>{entry.detail}</pre>{/if}
            </div>
          {/if}
        </div>
      {/each}
    {/if}
  </div>
</Dialog>

<style>
  .fp-panel-toolbar {
    display: flex;
    gap: 10px;
    align-items: flex-end;
  }
  .fp-panel-grow {
    flex: 1;
  }
  .fp-panel-actions {
    display: flex;
    gap: 6px;
    margin-top: 10px;
  }
  .fp-panel-message {
    padding: 6px 0;
  }
  .fp-panel-list {
    max-height: 420px;
    overflow: auto;
    margin-top: 8px;
    border-top: 1px solid var(--gray-a4);
  }
  .fp-panel-empty {
    padding: 16px 4px;
  }
  .fp-log-row {
    border-bottom: 1px solid var(--gray-a3);
    padding: 6px 2px;
  }
  .fp-log-main {
    display: flex;
    align-items: center;
    gap: 7px;
    font-size: 12px;
  }
  .fp-log-message {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .fp-log-detail {
    margin: 6px 0 2px 8px;
    padding: 8px;
    background: var(--gray-2);
    border-radius: 4px;
    font-size: 11.5px;
  }
  .fp-log-detail pre {
    margin: 6px 0 0;
    white-space: pre-wrap;
  }
</style>
