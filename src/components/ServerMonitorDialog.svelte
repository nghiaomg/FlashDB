<script lang="ts">
  import { onDestroy } from 'svelte';
  import Dialog from './ui/Dialog.svelte';
  import Icon from './Icon.svelte';
  import { bridge } from '@/lib/bridge';
  import { te, t } from '@/lib/i18n';
  import {
    buildActivityQuery,
    buildKillSessionCommand,
    parseActivityRows,
    type KillMode,
    type MonitorSnapshot,
    type ServerSession,
  } from '@/lib/serverMonitor';
  import type { ConnectionConfig } from '@/types';

  let {
    open,
    onClose,
    connectionId,
    connection,
  }: {
    open: boolean;
    onClose: () => void;
    connectionId: string;
    connection: ConnectionConfig | null;
  } = $props();

  let snapshot = $state<MonitorSnapshot>({ sessions: [], blockedChains: [], blockedCount: 0 });
  let live = $state(false);
  let loading = $state(false);
  let message = $state('');
  let pendingKill = $state<ServerSession | null>(null);
  let timer: ReturnType<typeof setInterval> | null = null;

  const engine = $derived(connection?.driver ?? null);
  const activitySql = $derived(buildActivityQuery(engine));

  function errorText(error: unknown): string {
    return error instanceof Error ? error.message : String(error);
  }

  async function refresh() {
    if (!activitySql) {
      message = t('diagnostics.postgresOnly');
      return;
    }
    loading = true;
    try {
      const result = await bridge.query.run(connectionId, activitySql);
      if (!result.ok) {
        message = te(result.error) || result.error;
        return;
      }
      snapshot = parseActivityRows(engine, result.fields, result.rows);
      message = '';
    } catch (error) {
      message = errorText(error);
    } finally {
      loading = false;
    }
  }

  function toggleLive() {
    live = !live;
    if (timer) {
      clearInterval(timer);
      timer = null;
    }
    if (live) {
      void refresh();
      timer = setInterval(() => void refresh(), 2000);
    }
  }

  async function killSession(mode: KillMode) {
    if (!pendingKill) return;
    try {
      const command = buildKillSessionCommand(engine, pendingKill.id, mode);
      if (!command) {
        message = t('diagnostics.postgresOnly');
        return;
      }
      const result = await bridge.query.run(connectionId, command);
      message = result.ok ? '' : te(result.error) || result.error;
      if (result.ok) {
        pendingKill = null;
        await refresh();
      }
    } catch (error) {
      message = errorText(error);
    }
  }

  onDestroy(() => {
    if (timer) clearInterval(timer);
  });
</script>

<Dialog
  {open}
  onClose={() => onClose()}
  title={t('diagnostics.activeQueriesTitle')}
  description={t('diagnostics.liveMonitoring')}
  width={860}
>
  <div class="fp-monitor-toolbar">
    <button class="fp-btn sm" onclick={toggleLive}>
      <Icon name="activity" size={12} />
      {live ? t('common.loading') : t('diagnostics.startLiveMonitor')}
    </button>
    <button class="fp-btn sm" onclick={() => void refresh()} disabled={loading}>
      <Icon name="refresh" size={12} /> {t('common.refresh')}
    </button>
    <span class="fp-sublabel">{t('diagnostics.activeQueries')}</span>
    <span class="fp-sublabel">{snapshot.blockedCount}</span>
  </div>

  {#if pendingKill}
    <div class="fp-monitor-confirm">
      <span>{t('diagnostics.actions')} · {pendingKill.id}</span>
      <button class="fp-btn sm" onclick={() => void killSession('cancel')}>{t('diagnostics.cancel')}</button>
      <button class="fp-btn sm danger" onclick={() => void killSession('terminate')}>{t('diagnostics.kill')}</button>
      <button class="fp-btn sm ghost" onclick={() => (pendingKill = null)}>{t('common.cancel')}</button>
    </div>
  {/if}

  {#if message}
    <div class="fp-sublabel fp-monitor-message">{message}</div>
  {/if}

  <div class="fp-monitor-list">
    {#if snapshot.sessions.length === 0}
      <div class="fp-sublabel fp-monitor-empty">{t('diagnostics.noData')}</div>
    {:else}
      {#each snapshot.sessions as session (session.id)}
        <div class="fp-monitor-row" data-blocked={session.blockedBy.length > 0}>
          <span class="fp-badge">{session.id}</span>
          <span class="fp-sublabel">{session.user ?? ''}</span>
          <span class="fp-sublabel">{session.database ?? ''}</span>
          <span>{session.command ?? ''}</span>
          <span class="fp-sublabel">{t('common.milliseconds', { count: session.durationSec ?? 0 })}</span>
          {#each session.blockedBy as blocker (blocker)}
            <span class="fp-badge">{t('diagnostics.blocking', { pid: blocker })}</span>
          {/each}
          <button class="fp-icon-btn sm danger" title={t('diagnostics.kill')} onclick={() => (pendingKill = session)}>
            <Icon name="x" size={12} />
          </button>
        </div>
      {/each}
    {/if}
  </div>

  {#snippet footer()}
    <button class="fp-btn ghost" onclick={() => onClose()}>{t('common.close')}</button>
  {/snippet}
</Dialog>

<style>
  .fp-monitor-toolbar { display: flex; gap: 8px; align-items: center; margin-bottom: 10px; }
  .fp-monitor-confirm { display: flex; gap: 8px; align-items: center; padding: 8px; background: var(--amber-a2); border: 1px solid var(--amber-a5); border-radius: 4px; font-size: 12px; margin-bottom: 8px; }
  .fp-monitor-message { padding: 6px 0; }
  .fp-monitor-list { max-height: 420px; overflow: auto; border-top: 1px solid var(--gray-a4); }
  .fp-monitor-empty { padding: 16px 4px; }
  .fp-monitor-row { display: flex; gap: 7px; align-items: center; padding: 6px 2px; border-bottom: 1px solid var(--gray-a3); font-size: 12px; }
  .fp-monitor-row[data-blocked='true'] { background: var(--red-a2); }
  .fp-monitor-row > span:nth-child(4) { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
</style>
