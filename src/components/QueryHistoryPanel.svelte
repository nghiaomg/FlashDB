<script lang="ts">
  import { onMount } from 'svelte';
  import Dialog from './ui/Dialog.svelte';
  import Icon from './Icon.svelte';
  import { t, tp } from '@/lib/i18n';
  import {
    createHistoryState,
    type HistoryStatus,
  } from '@/stores/history.svelte';
  import { activeTab, addQueryTab, updateQuerySql } from '@/stores/tabs.svelte';

  let {
    open,
    onClose,
    connectionId,
  }: {
    open: boolean;
    onClose: () => void;
    connectionId: string;
  } = $props();

  const history = createHistoryState();

  let query = $state('');
  let scope = $state<'current' | 'all'>('current');
  let status = $state<HistoryStatus | ''>('');
  let pinnedOnly = $state(false);
  let message = $state('');

  onMount(() => {
    void history.load();
  });

  const entries = $derived(
    history.search({
      query,
      connectionId: scope === 'current' ? connectionId || undefined : undefined,
      status: status || undefined,
      pinnedOnly,
    })
  );

  function openInQueryTab(sql: string) {
    addQueryTab();
    const tab = activeTab();
    if (tab?.kind === 'query') updateQuerySql(tab.id, sql);
    message = t('historyPanel.opened');
    onClose();
  }

  async function copySql(sql: string) {
    try {
      await navigator.clipboard.writeText(sql);
      message = t('historyPanel.copied');
    } catch {
      message = t('historyPanel.copyFailed');
    }
  }

  function statusLabel(value: HistoryStatus): string {
    return value === 'ok' ? t('historyPanel.statusOk') : t('historyPanel.statusError');
  }

  async function clearUnpinned() {
    await history.clearUnpinnedFor(scope === 'current' ? connectionId || undefined : undefined);
    message = t('historyPanel.clearedUnpinned');
  }
</script>

<Dialog
  {open}
  onClose={() => onClose()}
  title={t('historyPanel.title')}
  description={t('historyPanel.description')}
  width={860}
>
  <div class="fp-panel-toolbar">
    <label class="fp-field fp-panel-grow">
      <span>{t('historyPanel.search')}</span>
      <input class="fp-input" type="search" bind:value={query} placeholder={t('historyPanel.searchPlaceholder')} />
    </label>
    <label class="fp-field">
      <span>{t('historyPanel.scope')}</span>
      <select class="fp-select" bind:value={scope}>
        <option value="current">{t('historyPanel.currentConnection')}</option>
        <option value="all">{t('historyPanel.allConnections')}</option>
      </select>
    </label>
    <label class="fp-field">
      <span>{t('historyPanel.status')}</span>
      <select class="fp-select" bind:value={status}>
        <option value="">{t('historyPanel.allStatuses')}</option>
        <option value="ok">{t('historyPanel.statusOk')}</option>
        <option value="error">{t('historyPanel.statusError')}</option>
      </select>
    </label>
    <label class="fp-field fp-panel-check">
      <input type="checkbox" bind:checked={pinnedOnly} />
      <span>{t('historyPanel.pinnedOnly')}</span>
    </label>
  </div>

  <div class="fp-panel-actions">
    <button class="fp-btn sm danger" onclick={() => void clearUnpinned()} disabled={entries.length === 0}>
      <Icon name="trash" size={12} /> {t('historyPanel.clearUnpinned')}
    </button>
  </div>

  {#if message}
    <div class="fp-sublabel fp-panel-message">{message}</div>
  {/if}

  <div class="fp-panel-list">
    {#if entries.length === 0}
      <div class="fp-sublabel fp-panel-empty">{t('historyPanel.empty')}</div>
    {:else}
      {#each entries as entry (entry.id)}
        <div class="fp-history-row">
          <div class="fp-history-head">
            <span class="fp-badge" data-status={entry.status}>{statusLabel(entry.status)}</span>
            <span class="fp-sublabel">{new Date(entry.executedAt).toLocaleString()}</span>
            {#if entry.engine}<span class="fp-badge">{entry.engine}</span>{/if}
            {#if entry.connectionId}<span class="fp-sublabel">{entry.connectionId}</span>{/if}
            {#if entry.durationMs !== undefined}
              <span class="fp-sublabel">{t('historyPanel.duration', { ms: entry.durationMs })}</span>
            {/if}
            {#if entry.rowCount !== undefined}
              <span class="fp-sublabel">{tp('historyPanel.rows', entry.rowCount)}</span>
            {/if}
            <span class="fp-history-actions">
              <button class="fp-icon-btn sm" title={t('historyPanel.pin')} onclick={() => void history.togglePin(entry.id)}>
                <Icon name={entry.pinned ? 'check' : 'bookmark'} size={12} />
              </button>
              <button class="fp-icon-btn sm" title={t('historyPanel.copySql')} onclick={() => void copySql(entry.sql)}>
                <Icon name="copy" size={12} />
              </button>
              <button class="fp-icon-btn sm" title={t('historyPanel.open')} onclick={() => openInQueryTab(entry.sql)}>
                <Icon name="plus" size={12} />
              </button>
              <button class="fp-icon-btn sm danger" title={t('historyPanel.delete')} onclick={() => void history.remove(entry.id)}>
                <Icon name="trash" size={12} />
              </button>
            </span>
          </div>
          <pre class="fp-history-sql">{entry.sql}</pre>
          {#if entry.error}<div class="fp-history-error">{entry.error}</div>{/if}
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
  .fp-panel-check {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    padding-bottom: 7px;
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
  .fp-history-row {
    border-bottom: 1px solid var(--gray-a3);
    padding: 7px 2px;
  }
  .fp-history-head {
    display: flex;
    align-items: center;
    gap: 7px;
    font-size: 11.5px;
  }
  .fp-history-actions {
    margin-left: auto;
    display: flex;
    gap: 3px;
  }
  .fp-history-sql {
    margin: 6px 0 0;
    padding: 6px 8px;
    background: var(--gray-2);
    border-radius: 4px;
    font-size: 11.5px;
    white-space: pre-wrap;
    word-break: break-word;
  }
  .fp-history-error {
    margin-top: 4px;
    color: var(--red-11);
    font-size: 11.5px;
  }
</style>
