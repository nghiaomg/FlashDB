<script lang="ts">
  import { untrack } from 'svelte';
  import Dialog from './ui/Dialog.svelte';
  import Icon from './Icon.svelte';
  import { bridge } from '@/lib/bridge';
  import { t } from '@/lib/i18n';
  import {
    buildMongoAggregation,
    classifyRedisTtl,
    buildRedisScanCommand,
    buildRedisInspectCommand,
    buildRedisTtlCommand,
    type MongoStage,
    type RedisKeyType,
  } from '@/lib/nosqlBuilders';

  interface Props {
    open?: boolean;
    connectionId: string;
    kind: 'mongodb' | 'redis';
    onClose: () => void;
  }

  let { open = false, connectionId, kind, onClose }: Props = $props();

  const STAGE_OPS = ['$match', '$project', '$group', '$sort', '$limit', '$skip', '$unwind'] as const;
  type StageOp = (typeof STAGE_OPS)[number];
  const KEY_TYPES: RedisKeyType[] = ['string', 'hash', 'list', 'set', 'zset', 'stream', 'none', 'unknown'];

  interface StageRow {
    op: StageOp;
    json: string;
  }

  function defaultJson(op: StageOp): string {
    if (op === '$limit') return '10';
    if (op === '$skip') return '0';
    if (op === '$unwind') return '"$items"';
    return '{}';
  }

  function errorMessage(error: unknown): string {
    return error instanceof Error ? error.message : String(error);
  }

  let mode = $state<'mongodb' | 'redis'>(untrack(() => kind));
  let collection = $state('users');
  let rows = $state<StageRow[]>([{ op: '$match', json: '{}' }]);
  let pattern = $state('*');
  let key = $state('');
  let keyType = $state<RedisKeyType>('string');
  let ttl = $state(3600);
  let limit = $state(100);
  let output = $state('');
  let busy = $state(false);
  let message = $state('');

  function stagesFromRows(): MongoStage[] {
    return rows.map((row) => {
      const parsed: unknown = JSON.parse(row.json.trim() || '{}');
      return { [row.op]: parsed } as MongoStage;
    });
  }

  let mongo = $derived.by(() => {
    try {
      const built = buildMongoAggregation(collection, stagesFromRows());
      const command = JSON.stringify(
        { aggregate: collection, pipeline: JSON.parse(built.pipelineJson), cursor: {} },
        null,
        2
      );
      return { command, preview: built.commandPreview, error: '' };
    } catch (error) {
      return { command: '', preview: '', error: errorMessage(error) };
    }
  });

  let scanCommand = $derived.by(() => {
    try {
      return buildRedisScanCommand(pattern, '0', limit);
    } catch {
      return '';
    }
  });

  let inspectCommand = $derived.by(() => {
    try {
      return buildRedisInspectCommand(key, keyType, limit);
    } catch {
      return '';
    }
  });

  let ttlCommand = $derived.by(() => {
    try {
      return buildRedisTtlCommand(key, Number.isFinite(ttl) ? ttl : null);
    } catch {
      return '';
    }
  });

  let ttlInfo = $derived.by(() => {
    try {
      return classifyRedisTtl(ttl).status;
    } catch {
      return '';
    }
  });

  async function run(command: string): Promise<void> {
    if (!command.trim() || busy) return;
    busy = true;
    message = '';
    output = '';
    try {
      const result = await bridge.query.run(connectionId, command);
      output = JSON.stringify(result, null, 2);
    } catch (error) {
      message = errorMessage(error);
    } finally {
      busy = false;
    }
  }

  function copy(command: string): void {
    const clipboard = navigator.clipboard;
    if (clipboard) void clipboard.writeText(command).catch(() => {});
  }

  function addStage(): void {
    rows = [...rows, { op: '$match', json: '{}' }];
  }

  function removeStage(index: number): void {
    rows = rows.filter((_, position) => position !== index);
  }

  function updateStage(index: number, patch: Partial<StageRow>): void {
    rows = rows.map((row, position) => (position === index ? { ...row, ...patch } : row));
  }
</script>

<Dialog
  {open}
  {onClose}
  title={t('workspaceTools.noSql')}
  description={t('workspaceTools.description')}
  width={760}
>
  <div class="m37-mode">
    <button type="button" class:active={mode === 'mongodb'} onclick={() => (mode = 'mongodb')}>
      mongodb
    </button>
    <button type="button" class:active={mode === 'redis'} onclick={() => (mode = 'redis')}>
      redis
    </button>
  </div>

  {#if mode === 'mongodb'}
    <div class="m37-field">
      <label for="m37-collection">{t('common.collection')}</label>
      <input id="m37-collection" class="fp-input sm" bind:value={collection} />
    </div>
    <div class="m37-stages">
      {#each rows as row, index (index)}
        <div class="m37-stage">
          <select
            class="fp-input sm"
            value={row.op}
            onchange={(event) => {
              const op = event.currentTarget.value as StageOp;
              updateStage(index, { op, json: defaultJson(op) });
            }}
          >
            {#each STAGE_OPS as op (op)}
              <option value={op}>{op}</option>
            {/each}
          </select>
          <textarea class="fp-input sm" rows="3" bind:value={rows[index].json}></textarea>
          <button type="button" title="-" aria-label="-" onclick={() => removeStage(index)}>
            <Icon name="x" size={12} />
          </button>
        </div>
      {/each}
      <button type="button" onclick={addStage}>+</button>
    </div>
    <div class="m37-field">
      <label for="m37-pipeline">{t('workspaceTools.pipeline')}</label>
      <textarea id="m37-pipeline" class="fp-input sm" rows="5" readonly value={mongo.preview}></textarea>
    </div>
    {#if mongo.error}<div class="fp-error">{mongo.error}</div>{/if}
    <div class="m37-actions">
      <button type="button" onclick={() => copy(mongo.command)}>{t('query.copyToClipboard')}</button>
      <button type="button" disabled={!mongo.command || busy} onclick={() => void run(mongo.command)}>
        {t('workspaceTools.run')}
      </button>
    </div>
  {:else}
    <div class="m37-grid">
      <div class="m37-field">
        <label for="m37-pattern">{t('workspaceTools.pattern')}</label>
        <input id="m37-pattern" class="fp-input sm" bind:value={pattern} />
      </div>
      <div class="m37-field">
        <label for="m37-key">{t('common.key')}</label>
        <input id="m37-key" class="fp-input sm" bind:value={key} />
      </div>
      <div class="m37-field">
        <label for="m37-type">{t('common.type')}</label>
        <select id="m37-type" class="fp-input sm" bind:value={keyType}>
          {#each KEY_TYPES as option (option)}
            <option value={option}>{option}</option>
          {/each}
        </select>
      </div>
      <div class="m37-field">
        <label for="m37-ttl">ttl</label>
        <input id="m37-ttl" class="fp-input sm" type="number" bind:value={ttl} />
        <span>{ttlInfo}</span>
      </div>
      <div class="m37-field">
        <label for="m37-limit">limit</label>
        <input id="m37-limit" class="fp-input sm" type="number" bind:value={limit} />
      </div>
    </div>
    <div class="m37-commands">
      <div><code>{scanCommand}</code><button type="button" onclick={() => void run(scanCommand)}>{t('workspaceTools.run')}</button></div>
      <div><code>{inspectCommand}</code><button type="button" onclick={() => void run(inspectCommand)}>{t('workspaceTools.run')}</button></div>
      <div><code>{ttlCommand}</code><button type="button" onclick={() => void run(ttlCommand)}>{t('workspaceTools.run')}</button></div>
    </div>
  {/if}

  {#if busy}<span class="fp-muted">…</span>{/if}
  {#if message}<div class="fp-error">{message}</div>{/if}
  {#if output}<pre class="m37-output">{output}</pre>{/if}

  {#snippet footer()}
    <button type="button" onclick={onClose}>{t('common.close')}</button>
  {/snippet}
</Dialog>

<style>
  .m37-mode {
    display: flex;
    gap: 6px;
    margin-bottom: 10px;
  }
  .m37-mode button.active {
    border-color: var(--accent-9);
    color: var(--accent-11);
  }
  .m37-field {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin-bottom: 8px;
  }
  .m37-field label {
    font-size: 11px;
    color: var(--gray-11);
  }
  .m37-grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 8px;
  }
  .m37-stages {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin-bottom: 10px;
  }
  .m37-stage {
    display: grid;
    grid-template-columns: 120px 1fr 24px;
    gap: 6px;
    align-items: start;
  }
  .m37-stage button,
  .m37-commands button,
  .m37-actions button,
  .m37-mode button {
    border: 1px solid var(--gray-7);
    border-radius: 4px;
    background: var(--gray-2);
    color: var(--gray-12);
    cursor: pointer;
  }
  .m37-commands {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .m37-commands > div {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .m37-commands code {
    flex: 1;
    font-size: 11px;
    overflow-wrap: anywhere;
  }
  .m37-actions {
    display: flex;
    justify-content: flex-end;
    gap: 6px;
  }
  .m37-output {
    max-height: 180px;
    overflow: auto;
    padding: 8px;
    border: 1px solid var(--gray-7);
    background: var(--gray-1);
    font-size: 11px;
  }
</style>
