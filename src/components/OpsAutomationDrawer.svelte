<script lang="ts">
  import Dialog from './ui/Dialog.svelte';
  import Icon from './Icon.svelte';
  import Tip from './ui/Tip.svelte';
  import { bridge } from '@/lib/bridge';
  import { t } from '@/lib/i18n';
  import {
    buildScheduledBackupQuery,
    computeNextRunAt,
    evaluateAlertRule,
    isTaskDue,
    type AlertOperator,
    type ScheduledTask,
  } from '@/lib/scheduledTasks';
  import {
    buildNativePgDumpCommand,
    buildNativePgRestoreCommand,
    translateMongoshCommand,
    translatePsqlMetaCommand,
  } from '@/lib/shellEmulator';

  let {
    open = false,
    connectionId,
    onClose,
  }: {
    open?: boolean;
    connectionId: string;
    onClose: () => void;
  } = $props();

  type Tab = 'scheduler' | 'alerts' | 'shell';
  const TABS: Tab[] = ['scheduler', 'alerts', 'shell'];
  const OPERATORS: AlertOperator[] = ['gt', 'gte', 'lt', 'lte', 'eq', 'non_empty', 'contains'];

  let activeTab = $state<Tab>('scheduler');
  let tasks = $state<ScheduledTask[]>([]);
  let events = $state<{ id: string; taskId: string; reasonCode: string }[]>([]);
  let shellInput = $state('\\dt');
  let shellOutput = $state('');
  let shellError = $state('');
  let taskName = $state('');
  let taskSql = $state('SELECT 1');
  let taskInterval = $state(60);
  let operator = $state<AlertOperator>('gt');
  let alertColumn = $state('count');
  let alertValue = $state('0');
  let dumpPath = $state('backup.dump');
  let dumpHost = $state('localhost');
  let dumpPort = $state(5432);
  let dumpUser = $state('postgres');
  let dumpDatabase = $state('postgres');

  let dumpCommand = $derived(
    buildNativePgDumpCommand({
      host: dumpHost,
      port: dumpPort,
      user: dumpUser,
      database: dumpDatabase,
      format: 'custom',
      outputPath: dumpPath,
    })
  );
  let restoreCommand = $derived(
    buildNativePgRestoreCommand({
      host: dumpHost,
      port: dumpPort,
      user: dumpUser,
      database: dumpDatabase,
      format: 'custom',
      outputPath: dumpPath,
    })
  );

  function addTask(): void {
    if (!taskName.trim() || !taskSql.trim()) return;
    const now = Date.now();
    const task: ScheduledTask = {
      id: `task-${now.toString(36)}`,
      name: taskName,
      connectionId,
      sql: taskSql,
      intervalSeconds: taskInterval,
      enabled: true,
      nextRunAt: computeNextRunAt(null, taskInterval, now),
    };
    tasks = [...tasks, task];
    taskName = '';
  }

  function toggleTask(id: string): void {
    tasks = tasks.map((task) =>
      task.id === id
        ? {
            ...task,
            enabled: !task.enabled,
            nextRunAt: task.enabled
              ? undefined
              : computeNextRunAt(task.lastRunAt ?? null, task.intervalSeconds),
          }
        : task
    );
  }

  async function runTask(task: ScheduledTask): Promise<void> {
    if (!connectionId) return;
    const result = await bridge.query.run(connectionId, task.sql);
    const now = new Date().toISOString();
    tasks = tasks.map((item) =>
      item.id === task.id
        ? { ...item, lastRunAt: now, nextRunAt: computeNextRunAt(now, item.intervalSeconds), lastStatus: result.ok ? 'ok' : 'err' }
        : item
    );
    if (task.alertRule) {
      const verdict = evaluateAlertRule(task.alertRule, result.ok ? result.rows : [], result.ok ? result.fields.map((f) => f.name) : []);
      if (verdict.triggered) {
        events = [
          {
            id: `event-${Date.now().toString(36)}`,
            taskId: task.id,
            reasonCode: verdict.reasonCode,
          },
          ...events,
        ];
      }
    }
  }

  function translateShell(): void {
    shellError = '';
    const psql = translatePsqlMetaCommand(shellInput);
    if (psql.matched) {
      shellOutput = psql.sql ?? psql.metaAction ?? '';
      return;
    }
    const mongo = translateMongoshCommand(shellInput);
    if (mongo.matched) {
      shellOutput = JSON.stringify(
        { collection: mongo.collection, operation: mongo.operation, payload: mongo.payloadJson },
        null,
        2
      );
      return;
    }
    shellOutput = '';
    shellError = psql.errorCode ?? mongo.errorCode ?? 'unsupported command';
  }

  function snapshotQuery(): string {
    return buildScheduledBackupQuery(
      { quoteIdent: (name: string) => `"${name.replace(/"/g, '""')}"` },
      'public',
      taskName || 'table'
    );
  }
</script>

<Dialog {open} {onClose} title={t('common.name')} width={860}>
  <div style="display:flex;flex-direction:column;gap:10px">
    <div style="display:flex;gap:4px;border-bottom:1px solid var(--gray-a5);padding-bottom:6px">
      {#each TABS as tab (tab)}
        <button
          class="fp-btn sm"
          class:soft={activeTab !== tab}
          class:solid={activeTab === tab}
          onclick={() => (activeTab = tab)}
        >
          <span style="text-transform:uppercase">{tab}</span>
        </button>
      {/each}
    </div>

    {#if activeTab === 'scheduler'}
      <div style="display:flex;gap:6px;flex-wrap:wrap;align-items:center">
        <input class="fp-input sm" placeholder={t('common.name')} bind:value={taskName} />
        <input class="fp-input sm" bind:value={taskSql} />
        <input class="fp-input sm" type="number" min="5" bind:value={taskInterval} />
        <select class="fp-input sm" bind:value={operator}>
          {#each OPERATORS as item (item)}<option value={item}>{item}</option>{/each}
        </select>
        <input class="fp-input sm" bind:value={alertColumn} />
        <input class="fp-input sm" bind:value={alertValue} />
        <button class="fp-btn sm solid" onclick={addTask}>{t('common.saveChanges')}</button>
        <span class="fp-result-meta">Cron {snapshotQuery()}</span>
      </div>
      {#each tasks as task (task.id)}
        <div style="display:flex;gap:6px;align-items:center;border-bottom:1px solid var(--gray-a4);padding:4px 0">
          <span style="flex:1">{task.name} | {task.intervalSeconds}</span>
          <span class="fp-result-meta">{task.lastStatus ?? ''}</span>
          <button class="fp-btn sm soft" onclick={() => toggleTask(task.id)}>{task.enabled ? 'no' : 'yes'}</button>
          <Tip text={t('common.refresh')}>
            <button class="fp-icon-btn sm" onclick={() => runTask(task)} aria-label={t('common.refresh')}>
              <Icon name="play" size={12} />
            </button>
          </Tip>
        </div>
      {/each}
    {:else if activeTab === 'alerts'}
      <div style="display:flex;gap:6px">
        <button class="fp-btn sm soft" onclick={() => (events = [])}>{t('common.clear')}</button>
        <span class="fp-result-meta">UTC</span>
      </div>
      {#each events as event (event.id)}
        <div style="display:flex;gap:8px;border-bottom:1px solid var(--gray-a4);padding:4px 0">
          <span>{event.taskId}</span>
          <span class="fp-result-meta">{event.reasonCode}</span>
        </div>
      {/each}
    {:else}
      <div style="display:flex;gap:6px;flex-wrap:wrap">
        <input class="fp-input sm" style="flex:1" bind:value={shellInput} />
        <button class="fp-btn sm soft" onclick={translateShell}>{t('query.run')}</button>
      </div>
      {#if shellError}<div class="fp-error">{shellError}</div>{/if}
      <pre class="fp-result-meta" style="white-space:pre-wrap">{shellOutput}</pre>
      <div style="display:flex;gap:6px;flex-wrap:wrap">
        <input class="fp-input sm" bind:value={dumpHost} />
        <input class="fp-input sm" type="number" bind:value={dumpPort} />
        <input class="fp-input sm" bind:value={dumpUser} />
        <input class="fp-input sm" bind:value={dumpDatabase} />
        <input class="fp-input sm" bind:value={dumpPath} />
        <span class="fp-result-meta">pg_dump</span>
      </div>
      <pre class="fp-result-meta" style="white-space:pre-wrap">{dumpCommand}</pre>
      <pre class="fp-result-meta" style="white-space:pre-wrap">{restoreCommand}</pre>
    {/if}
  </div>
</Dialog>
