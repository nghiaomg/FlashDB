<script lang="ts">
  import Dialog from './ui/Dialog.svelte';
  import { untrack } from 'svelte';
  import Icon from './Icon.svelte';
  import { bridge } from '@/lib/bridge';
  import { te, t, tp } from '@/lib/i18n';
  import { dialectFor } from '@/lib/dialect';
  import { diffSchemas, type DiffTable } from '@/lib/schemaDiff';
  import { diffTableData } from '@/lib/dataDiff';
  import type { ConnectionConfig } from '@/types';

  let {
    open,
    onClose,
    connectionId,
    connection,
    primaryKeys = 'id',
  }: {
    open: boolean;
    onClose: () => void;
    connectionId: string;
    connection: ConnectionConfig | null;
    primaryKeys?: string;
  } = $props();

  let mode = $state<'schema' | 'rows'>('schema');
  let source = $state('[]');
  let target = $state('[]');
  let keys = $state(untrack(() => primaryKeys));
  let includeDrops = $state(false);
  let includeDeletes = $state(false);
  let sql = $state('');
  let message = $state('');
  let busy = $state(false);

  const dialect = $derived(dialectFor(connection?.driver));

  function errorText(error: unknown): string {
    return error instanceof Error ? error.message : String(error);
  }

  function parseJson(value: string): unknown[] {
    const parsed: unknown = JSON.parse(value);
    if (!Array.isArray(parsed)) throw new Error(t('common.unknownError'));
    return parsed;
  }

  function compare() {
    message = '';
    sql = '';
    try {
      if (mode === 'schema') {
        const result = diffSchemas(parseJson(source) as DiffTable[], parseJson(target) as DiffTable[], {
          dialect,
          includeDrops,
        });
        sql = result.steps.map((step) => step.sql).join('\n');
        if (result.warnings.length > 0) message = result.warnings.join(' · ');
      } else {
        const pkList = keys.split(',').map((key) => key.trim()).filter(Boolean);
        const result = diffTableData(
          parseJson(source) as Record<string, unknown>[],
          parseJson(target) as Record<string, unknown>[],
          { dialect, table: 'workspace', primaryKeys: pkList, includeDeletes }
        );
        sql = result.statements.map((statement) => statement.sql).join('\n');
        if (result.warnings.length > 0) message = result.warnings.join(' · ');
      }
    } catch (error) {
      message = errorText(error);
    }
  }

  async function copySql() {
    try {
      await navigator.clipboard.writeText(sql);
      message = t('common.copied');
    } catch {
      message = t('common.unknownError');
    }
  }

  async function execute() {
    if (!sql.trim()) return;
    busy = true;
    try {
      const result = await bridge.query.runBatch(connectionId, sql.split('\n').filter(Boolean));
      message = result.ok ? t('common.copied') : te(result.error ?? '') || errorText(result.error ?? '');
    } catch (error) {
      message = errorText(error);
    } finally {
      busy = false;
    }
  }
</script>

<Dialog
  {open}
  onClose={() => onClose()}
  title={mode === 'schema' ? t('workspaceTools.schemaDiff') : t('workspaceTools.dataDiff')}
  description={t('workspaceTools.description')}
  width={800}
>
  <div class="fp-diff-tabs" role="tablist" aria-label={t('workspaceTools.title')}>
    <button
      type="button"
      role="tab"
      aria-selected={mode === 'schema'}
      class="fp-btn sm"
      class:soft={mode === 'schema'}
      onclick={() => (mode = 'schema')}
    >
      {t('workspaceTools.schemaDiff')}
    </button>
    <button
      type="button"
      role="tab"
      aria-selected={mode === 'rows'}
      class="fp-btn sm"
      class:soft={mode === 'rows'}
      onclick={() => (mode = 'rows')}
    >
      {t('workspaceTools.dataDiff')}
    </button>
  </div>

  <div class="fp-diff-grid">
    <label class="fp-field">
      <span>{t('workspaceTools.source')}</span>
      <textarea class="fp-textarea" rows="9" bind:value={source} spellcheck="false"></textarea>
    </label>
    <label class="fp-field">
      <span>{t('workspaceTools.target')}</span>
      <textarea class="fp-textarea" rows="9" bind:value={target} spellcheck="false"></textarea>
    </label>
  </div>

  <div class="fp-diff-toolbar">
    {#if mode === 'rows'}
      <label class="fp-field">
        <span>{t('workspaceTools.keys')}</span>
        <input class="fp-input" bind:value={keys} />
      </label>
      <label class="fp-field fp-diff-check">
        <input type="checkbox" bind:checked={includeDeletes} />
        <span>{t('data.deleteRow')}</span>
      </label>
    {:else}
      <label class="fp-field fp-diff-check">
        <input type="checkbox" bind:checked={includeDrops} />
        <span>{t('explorer.dropTable')}</span>
      </label>
    {/if}
    <button class="fp-btn solid" onclick={compare}>{t('workspaceTools.run')}</button>
  </div>

  <pre class="fp-diff-sql">{sql}</pre>
  {#if message}
    <div class="fp-sublabel fp-diff-message">{message}</div>
  {/if}

  {#snippet footer()}
    <span class="fp-sublabel">{tp('common.statements', sql.split('\n').filter(Boolean).length)}</span>
    <button class="fp-btn ghost" onclick={() => onClose()}>{t('common.close')}</button>
    <button class="fp-btn" onclick={() => void copySql()} disabled={!sql}>
      <Icon name="copy" size={12} /> {t('common.copied')}
    </button>
    <button class="fp-btn solid" onclick={() => void execute()} disabled={busy || !sql}>
      {t('workspaceTools.run')}
    </button>
  {/snippet}
</Dialog>

<style>
  .fp-diff-tabs { display: flex; gap: 6px; margin-bottom: 10px; }
  .fp-diff-grid { display: grid; grid-template-columns: 1fr 1fr; gap: 10px; }
  .fp-diff-toolbar { display: flex; gap: 10px; align-items: flex-end; margin-top: 10px; }
  .fp-diff-check { display: flex; align-items: center; gap: 6px; font-size: 12px; padding-bottom: 7px; }
  .fp-diff-sql { max-height: 220px; overflow: auto; background: var(--gray-2); padding: 8px; border-radius: 4px; font-size: 11.5px; }
  .fp-diff-message { padding: 6px 0; }
</style>
