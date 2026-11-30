<script lang="ts">
  import Dialog from './ui/Dialog.svelte';
  import { bridge } from '@/lib/bridge';
  import { t, tp } from '@/lib/i18n';
  import type { QueryResult } from '@/types';
  import {
    buildChangeStreamSpec,
    buildEventSchedulerQuery,
    buildGridFsBucketQuery,
    buildRedisStreamCommand,
    parseInnodbDeadlockStatus,
    parseReplicaSetStatus,
    parseStreamLag,
    type ChangeOperation,
    type RedisStreamOperation,
  } from '@/lib/multiEngineAdvanced';

  type OpsEngine = 'mongodb' | 'mysql' | 'redis';

  let {
    open = false,
    connectionId = '',
    engine = 'mongodb',
    onClose,
  }: {
    open: boolean;
    connectionId?: string;
    engine?: string;
    onClose: () => void;
  } = $props();

  const ENGINES: OpsEngine[] = ['mongodb', 'mysql', 'redis'];
  const GRIDFS_LABEL = 'gridfs'.toUpperCase();
  const REPLICA_LABEL = 'replicaset'.toUpperCase();
  const CHANGE_LABEL = 'changestreams'.toUpperCase();
  const DEADLOCK_LABEL = 'deadlock'.toUpperCase();
  const EVENTS_LABEL = 'events'.toUpperCase();
  const STREAMS_LABEL = 'streams'.toUpperCase();
  const PUBSUB_LABEL = 'pubsub'.toUpperCase();
  const OK_LABEL = 'ok'.toUpperCase();
  const WARN_LABEL = 'warn'.toUpperCase();
  const CHANGE_OPERATIONS: ChangeOperation[] = ['insert', 'update', 'delete', 'replace'];
  const GRID_OPERATIONS = ['find', 'count', 'aggregate'];
  const REDIS_OPERATIONS: RedisStreamOperation[] = [
    'xinfo_stream',
    'xinfo_groups',
    'xpending',
    'xack',
    'pubsub_channels',
  ];

  function safeEngine(value: string): OpsEngine {
    if (value === 'mysql' || value === 'redis') return value;
    return 'mongodb';
  }

  function parseObject(text: string): Record<string, unknown> {
    try {
      const value: unknown = JSON.parse(text);
      if (value !== null && typeof value === 'object' && !Array.isArray(value)) {
        return value as Record<string, unknown>;
      }
    } catch {
      // fall through to empty object
    }
    return {};
  }

  function cell(value: unknown): string {
    return value === undefined || value === null ? t('common.null') : String(value);
  }

  let active = $state<OpsEngine>('mongodb');
  let bucket = $state('fs');
  let gridOperation = $state('find');
  let gridFilter = $state('{}');
  let replicaJson = $state('');
  let replicaNow = $state('');
  let changeOps = $state<ChangeOperation[]>(['insert', 'update']);
  let changeCollection = $state('');
  let changeDatabase = $state('');
  let deadlockText = $state('');
  let eventSchema = $state('');
  let eventName = $state('');
  let eventEnabledOnly = $state(false);
  let redisOp = $state<RedisStreamOperation>('xinfo_stream');
  let redisKey = $state('events');
  let redisGroup = $state('g1');
  let redisIds = $state('1-0');
  let redisPattern = $state('');
  let xinfoText = $state('{}');
  let pendingText = $state('[]');
  let result = $state<QueryResult | null>(null);
  let busy = $state(false);

  $effect(() => {
    if (!open) return;
    active = safeEngine(engine);
  });

  let gridSql = $derived.by(() => {
    try {
      return buildGridFsBucketQuery({
        bucket,
        operation: gridOperation as 'find' | 'count' | 'aggregate',
        filter: parseObject(gridFilter),
      });
    } catch {
      return '';
    }
  });
  let replica = $derived.by(() => {
    try {
      return parseReplicaSetStatus(replicaJson || '{}', replicaNow || undefined);
    } catch {
      return null;
    }
  });
  let changeSql = $derived.by(() => {
    try {
      return buildChangeStreamSpec({
        operations: changeOps,
        collection: changeCollection,
        database: changeDatabase,
      });
    } catch {
      return '';
    }
  });
  let deadlock = $derived(parseInnodbDeadlockStatus(deadlockText));
  let eventSql = $derived(
    buildEventSchedulerQuery({
      schema: eventSchema,
      name: eventName,
      enabledOnly: eventEnabledOnly,
    })
  );
  let redisCommand = $derived.by(() => {
    try {
      return buildRedisStreamCommand({
        op: redisOp,
        key: redisKey,
        group: redisGroup,
        ids: redisIds.split(',').map((id) => id.trim()).filter(Boolean),
        pattern: redisPattern,
      });
    } catch {
      return '';
    }
  });
  let streamLag = $derived.by(() => {
    try {
      return parseStreamLag(xinfoText, pendingText);
    } catch {
      return null;
    }
  });
  let resultColumns = $derived(
    result && result.ok && result.rows.length > 0 ? Object.keys(result.rows[0]) : []
  );

  async function execute(sql: string): Promise<void> {
    if (!sql.trim() || !connectionId || busy) return;
    busy = true;
    result = null;
    try {
      result = await bridge.query.run(connectionId, sql);
    } catch (error) {
      result = { ok: false, error: error instanceof Error ? error.message : String(error) };
    } finally {
      busy = false;
    }
  }

  function toggleChange(op: ChangeOperation): void {
    changeOps = changeOps.includes(op) ? changeOps.filter((item) => item !== op) : [...changeOps, op];
  }
</script>

<Dialog {open} onClose={onClose} title={t('workspaceTools.title')} width={960}>
  <div class="m60-wrap">
    <div class="fp-tabnav m60-tabs" role="tablist" aria-label={t('workspaceTools.title')}>
      {#each ENGINES as item (item)}
        <button
          type="button"
          role="tab"
          aria-selected={active === item}
          data-active={active === item ? 'true' : 'false'}
          onclick={() => (active = item)}>{item.toUpperCase()}</button
        >
      {/each}
    </div>

    {#if active === 'mongodb'}
      <div class="m60-section">{GRIDFS_LABEL}</div>
      <div class="m60-form">
        <div class="fp-field">
          <label for="m60-bucket">{t('common.name')}</label>
          <input id="m60-bucket" class="fp-input sm" bind:value={bucket} />
        </div>
        <div class="fp-field">
          <label for="m60-gridop">{t('common.type')}</label>
          <select id="m60-gridop" class="fp-select sm" bind:value={gridOperation}>
            {#each GRID_OPERATIONS as operation (operation)}
              <option value={operation}>{operation.toUpperCase()}</option>
            {/each}
          </select>
        </div>
        <div class="fp-field wide">
          <label for="m60-filter">JSON</label>
          <textarea id="m60-filter" class="fp-input m60-textarea" bind:value={gridFilter}></textarea>
        </div>
      </div>
      <div class="m60-preview">
        <div class="m60-head">
          <span>{GRIDFS_LABEL}</span>
          <button type="button" class="fp-btn sm solid" disabled={!gridSql || busy} onclick={() => execute(gridSql)}>
            {t('query.run')}
          </button>
        </div>
        <pre class="m60-sql">{gridSql || t('common.noItems')}</pre>
      </div>

      <div class="m60-section">{REPLICA_LABEL}</div>
      <div class="m60-form">
        <div class="fp-field wide">
          <label for="m60-rs">JSON</label>
          <textarea id="m60-rs" class="fp-input m60-textarea" bind:value={replicaJson}></textarea>
        </div>
        <div class="fp-field">
          <label for="m60-now">ms</label>
          <input id="m60-now" class="fp-input sm" bind:value={replicaNow} placeholder="2026-01-01T00:00:00Z" />
        </div>
      </div>
      {#if replica}
        <div class="m60-meta">
          <span>PRIMARY: {replica.primary || t('common.null')}</span>
          <span>max s: {replica.maxLagSeconds}</span>
          <span>{OK_LABEL} {replica.healthyCount}</span>
          <span>{WARN_LABEL} {replica.degradedCount}</span>
        </div>
        {#if replica.members.length > 0}
          <div class="m60-scroll">
            <table class="m60-grid">
              <thead>
                <tr><th>{t('common.name')}</th><th>{t('common.type')}</th><th>ms</th><th>s</th></tr>
              </thead>
              <tbody>
                {#each replica.members as member, index (index)}
                  <tr>
                    <td>{member.name}</td>
                    <td>{member.state}</td>
                    <td>{member.health}</td>
                    <td data-lag={member.healthy ? 'ok' : 'warn'}>{member.lagSeconds}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {/if}
      {/if}

      <div class="m60-section">{CHANGE_LABEL}</div>
      <div class="m60-form">
        <div class="fp-field">
          <label for="m60-ccollection">{t('table.columns')}</label>
          <input id="m60-ccollection" class="fp-input sm" bind:value={changeCollection} />
        </div>
        <div class="fp-field">
          <label for="m60-cdatabase">{t('snippets.folders.schema')}</label>
          <input id="m60-cdatabase" class="fp-input sm" bind:value={changeDatabase} />
        </div>
      </div>
      <div class="m60-privileges">
        {#each CHANGE_OPERATIONS as operation (operation)}
          <label class="m60-check">
            <input type="checkbox" checked={changeOps.includes(operation)} onchange={() => toggleChange(operation)} />
            {operation.toUpperCase()}
          </label>
        {/each}
      </div>
      <div class="m60-preview">
        <div class="m60-head">
          <span>{CHANGE_LABEL}</span>
          <button type="button" class="fp-btn sm solid" disabled={!changeSql || busy} onclick={() => execute(changeSql)}>
            {t('query.run')}
          </button>
        </div>
        <pre class="m60-sql">{changeSql || t('common.noItems')}</pre>
      </div>
    {:else if active === 'mysql'}
      <div class="m60-section">{DEADLOCK_LABEL}</div>
      <div class="fp-field">
        <label for="m60-deadlock">SQL</label>
        <textarea id="m60-deadlock" class="fp-input m60-textarea tall" bind:value={deadlockText}></textarea>
      </div>
      {#if deadlock.found}
        <div class="m60-meta">
          <span>{deadlock.timestamp || t('common.null')}</span>
          <span>victim: {deadlock.victim === null ? t('common.null') : deadlock.victim}</span>
          <span>INDEX: {deadlock.lockedIndex || t('common.null')}</span>
          <span>TABLE: {deadlock.lockedTable || t('common.null')}</span>
        </div>
        <div class="m60-scroll">
          <table class="m60-grid">
            <thead>
              <tr><th>txn</th><th>id</th><th>victim</th><th>INDEX</th><th>TABLE</th><th>SQL</th></tr>
            </thead>
            <tbody>
              {#each deadlock.transactions as txn, index (index)}
                <tr>
                  <td>{txn.number}</td>
                  <td>{txn.id}</td>
                  <td>{txn.victim ? 'CRITICAL' : 'OK'}</td>
                  <td>{txn.waitingIndex || t('common.null')}</td>
                  <td>{txn.waitingTable || t('common.null')}</td>
                  <td>{txn.sql}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {:else}
        <div class="m60-note">{t('common.noItems')}</div>
      {/if}

      <div class="m60-section">{EVENTS_LABEL}</div>
      <div class="m60-form">
        <div class="fp-field">
          <label for="m60-eschema">{t('snippets.folders.schema')}</label>
          <input id="m60-eschema" class="fp-input sm" bind:value={eventSchema} />
        </div>
        <div class="fp-field">
          <label for="m60-ename">{t('common.name')}</label>
          <input id="m60-ename" class="fp-input sm" bind:value={eventName} />
        </div>
        <div class="fp-field">
          <label class="m60-check"><input type="checkbox" bind:checked={eventEnabledOnly} />OK</label>
        </div>
      </div>
      <div class="m60-preview">
        <div class="m60-head">
          <span>{EVENTS_LABEL}</span>
          <button type="button" class="fp-btn sm solid" disabled={busy} onclick={() => execute(eventSql)}>
            {t('query.run')}
          </button>
        </div>
        <pre class="m60-sql">{eventSql}</pre>
      </div>
    {:else}
      <div class="m60-section">{STREAMS_LABEL} / {PUBSUB_LABEL}</div>
      <div class="m60-form">
        <div class="fp-field">
          <label for="m60-rop">{t('common.type')}</label>
          <select id="m60-rop" class="fp-select sm" bind:value={redisOp}>
            {#each REDIS_OPERATIONS as operation (operation)}
              <option value={operation}>{operation.toUpperCase()}</option>
            {/each}
          </select>
        </div>
        <div class="fp-field">
          <label for="m60-rkey">{t('common.name')}</label>
          <input id="m60-rkey" class="fp-input sm" bind:value={redisKey} />
        </div>
        <div class="fp-field">
          <label for="m60-rgroup">POOL</label>
          <input id="m60-rgroup" class="fp-input sm" bind:value={redisGroup} />
        </div>
        <div class="fp-field">
          <label for="m60-rids">id</label>
          <input id="m60-rids" class="fp-input sm" bind:value={redisIds} />
        </div>
        <div class="fp-field">
          <label for="m60-rpattern">%</label>
          <input id="m60-rpattern" class="fp-input sm" bind:value={redisPattern} />
        </div>
      </div>
      <div class="m60-preview">
        <div class="m60-head">
          <span>{STREAMS_LABEL}</span>
          <button type="button" class="fp-btn sm solid" disabled={!redisCommand || busy} onclick={() => execute(redisCommand)}>
            {t('query.run')}
          </button>
        </div>
        <pre class="m60-sql">{redisCommand || t('common.noItems')}</pre>
      </div>

      <div class="m60-section">XPENDING</div>
      <div class="m60-form">
        <div class="fp-field">
          <label for="m60-xinfo">JSON</label>
          <textarea id="m60-xinfo" class="fp-input m60-textarea" bind:value={xinfoText}></textarea>
        </div>
        <div class="fp-field">
          <label for="m60-pending">JSON</label>
          <textarea id="m60-pending" class="fp-input m60-textarea" bind:value={pendingText}></textarea>
        </div>
      </div>
      {#if streamLag}
        <div class="m60-meta">
          <span>{streamLag.stream || t('common.null')}</span>
          <span>length: {streamLag.length}</span>
          <span>groups: {streamLag.groups}</span>
          <span>pending: {streamLag.pendingCount}</span>
          <span>ms: {streamLag.maxIdleMs}</span>
          <span>s: {streamLag.lagSeconds}</span>
        </div>
      {/if}
    {/if}

    {#if result}
      <div class="m60-result">
        {#if result.ok}
          <div class="m60-note">{tp('common.rows', result.rowCount)}</div>
          {#if resultColumns.length > 0}
            <div class="m60-scroll">
              <table class="m60-grid">
                <thead>
                  <tr>
                    {#each resultColumns as column (column)}<th>{column}</th>{/each}
                  </tr>
                </thead>
                <tbody>
                  {#each result.rows as row, index (index)}
                    <tr>
                      {#each resultColumns as column (column)}<td>{cell(row[column])}</td>{/each}
                    </tr>
                  {/each}
                </tbody>
              </table>
            </div>
          {/if}
        {:else}
          <div class="m60-error">{result.error}</div>
        {/if}
      </div>
    {/if}
  </div>
</Dialog>

<style>
  .m60-wrap {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .m60-tabs {
    border-bottom: 1px solid var(--gray-a5);
    gap: 6px;
  }
  .m60-section {
    font-size: 12px;
    font-weight: 600;
    color: var(--gray-11);
    border-bottom: 1px solid var(--gray-a4);
    padding-bottom: 4px;
  }
  .m60-form {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 10px 14px;
  }
  .m60-form .wide {
    grid-column: span 2;
  }
  .m60-textarea {
    min-height: 90px;
    font-family: monospace;
    resize: vertical;
  }
  .m60-textarea.tall {
    min-height: 160px;
  }
  .m60-check {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: 12px;
    color: var(--gray-12);
  }
  .m60-privileges {
    display: flex;
    flex-wrap: wrap;
    gap: 12px;
  }
  .m60-meta {
    display: flex;
    flex-wrap: wrap;
    gap: 10px;
    font-size: 12px;
    color: var(--gray-11);
  }
  .m60-preview {
    border: 1px solid var(--gray-a5);
    border-radius: 6px;
    background: var(--gray-a2);
    overflow: hidden;
  }
  .m60-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 6px 10px;
    border-bottom: 1px solid var(--gray-a4);
    font-size: 12px;
    color: var(--gray-11);
  }
  .m60-sql {
    margin: 0;
    padding: 10px;
    font-size: 12px;
    line-height: 1.5;
    white-space: pre-wrap;
    word-break: break-word;
    color: var(--gray-12);
    max-height: 200px;
    overflow: auto;
  }
  .m60-scroll {
    max-height: 220px;
    overflow: auto;
    border: 1px solid var(--gray-a5);
    border-radius: 6px;
  }
  .m60-grid {
    width: 100%;
    border-collapse: collapse;
    font-size: 12px;
  }
  .m60-grid th,
  .m60-grid td {
    text-align: left;
    padding: 6px 8px;
    border-bottom: 1px solid var(--gray-a4);
    white-space: nowrap;
  }
  .m60-grid th {
    position: sticky;
    top: 0;
    background: var(--gray-a2);
    color: var(--gray-11);
    font-weight: 600;
  }
  .m60-grid td[data-lag='warn'] {
    color: var(--amber-11);
  }
  .m60-note {
    font-size: 12px;
    color: var(--gray-11);
  }
  .m60-error {
    font-size: 12px;
    color: var(--red-11, var(--gray-11));
  }
  .m60-result {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
</style>
