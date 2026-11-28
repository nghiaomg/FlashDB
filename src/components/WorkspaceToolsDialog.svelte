<script lang="ts">
  import Dialog from './ui/Dialog.svelte';
  import { t } from '@/lib/i18n';
  import { dialectFor } from '@/lib/dialect';
  import { parseImportPayload } from '@/lib/dataImport';
  import { diffTableData } from '@/lib/dataDiff';
  import { diffSchemas, type DiffTable } from '@/lib/schemaDiff';
  import { buildRedisScanCommand, parseMongoPipelineJson } from '@/lib/nosqlBuilders';
  import type { ConnectionConfig } from '@/types';

  let {
    open,
    onClose,
    connection,
  }: {
    open: boolean;
    onClose: () => void;
    connection: ConnectionConfig | null;
  } = $props();

  type Tool = 'import' | 'data-diff' | 'schema-diff' | 'nosql';
  let tool = $state<Tool>('import');
  let payload = $state('');
  let source = $state('');
  let target = $state('');
  let keys = $state('id');
  let output = $state('');

  const dialect = $derived(dialectFor(connection?.driver ?? 'postgres'));

  function errorText(error: unknown): string {
    return error instanceof Error ? error.message : String(error);
  }

  function runImport() {
    try {
      const parsed = parseImportPayload(payload);
      output = `${parsed.columns.length}\n${parsed.rows.length}`;
    } catch (error) {
      output = errorText(error);
    }
  }

  function runDataDiff() {
    try {
      const sourceRows = JSON.parse(source) as Record<string, unknown>[];
      const targetRows = JSON.parse(target) as Record<string, unknown>[];
      const primaryKeys = keys.split(',').map((key) => key.trim()).filter(Boolean);
      const result = diffTableData(sourceRows, targetRows, {
        dialect,
        table: 'workspace',
        primaryKeys,
      });
      output = result.statements.map((statement) => statement.sql).join('\n');
    } catch (error) {
      output = errorText(error);
    }
  }

  function runSchemaDiff() {
    try {
      const sourceTables = JSON.parse(source) as DiffTable[];
      const targetTables = JSON.parse(target) as DiffTable[];
      const result = diffSchemas(sourceTables, targetTables, { dialect });
      output = result.steps.map((step) => step.sql).join('\n');
    } catch (error) {
      output = errorText(error);
    }
  }

  function runNoSql() {
    try {
      const pipeline = parseMongoPipelineJson(source || '[]');
      output = [buildRedisScanCommand(payload || '*'), JSON.stringify(pipeline)].join('\n');
    } catch (error) {
      output = errorText(error);
    }
  }
</script>

<Dialog
  {open}
  onClose={() => onClose()}
  title={t('workspaceTools.title')}
  description={t('workspaceTools.description')}
  width={720}
>
  <div class="fp-tools-tabs" role="tablist" aria-label={t('workspaceTools.title')}>
    <button type="button" role="tab" aria-selected={tool === 'import'} class="fp-btn sm" class:soft={tool === 'import'} onclick={() => (tool = 'import')}>{t('workspaceTools.import')}</button>
    <button type="button" role="tab" aria-selected={tool === 'data-diff'} class="fp-btn sm" class:soft={tool === 'data-diff'} onclick={() => (tool = 'data-diff')}>{t('workspaceTools.dataDiff')}</button>
    <button type="button" role="tab" aria-selected={tool === 'schema-diff'} class="fp-btn sm" class:soft={tool === 'schema-diff'} onclick={() => (tool = 'schema-diff')}>{t('workspaceTools.schemaDiff')}</button>
    <button type="button" role="tab" aria-selected={tool === 'nosql'} class="fp-btn sm" class:soft={tool === 'nosql'} onclick={() => (tool = 'nosql')}>{t('workspaceTools.noSql')}</button>
  </div>

  <div class="fp-tools-grid">
    {#if tool === 'import'}
      <label class="fp-field">
        <span>{t('workspaceTools.payload')}</span>
        <textarea class="fp-textarea" rows="8" bind:value={payload} spellcheck="false"></textarea>
      </label>
      <button class="fp-btn solid" onclick={runImport}>{t('workspaceTools.run')}</button>
    {:else if tool === 'data-diff'}
      <label class="fp-field">
        <span>{t('workspaceTools.source')}</span>
        <textarea class="fp-textarea" rows="5" bind:value={source} spellcheck="false"></textarea>
      </label>
      <label class="fp-field">
        <span>{t('workspaceTools.target')}</span>
        <textarea class="fp-textarea" rows="5" bind:value={target} spellcheck="false"></textarea>
      </label>
      <label class="fp-field">
        <span>{t('workspaceTools.keys')}</span>
        <input class="fp-input" bind:value={keys} />
      </label>
      <button class="fp-btn solid" onclick={runDataDiff}>{t('workspaceTools.run')}</button>
    {:else if tool === 'schema-diff'}
      <label class="fp-field">
        <span>{t('workspaceTools.source')}</span>
        <textarea class="fp-textarea" rows="5" bind:value={source} spellcheck="false"></textarea>
      </label>
      <label class="fp-field">
        <span>{t('workspaceTools.target')}</span>
        <textarea class="fp-textarea" rows="5" bind:value={target} spellcheck="false"></textarea>
      </label>
      <button class="fp-btn solid" onclick={runSchemaDiff}>{t('workspaceTools.run')}</button>
    {:else}
      <label class="fp-field">
        <span>{t('workspaceTools.pattern')}</span>
        <input class="fp-input" bind:value={payload} />
      </label>
      <label class="fp-field">
        <span>{t('workspaceTools.pipeline')}</span>
        <textarea class="fp-textarea" rows="6" bind:value={source} spellcheck="false"></textarea>
      </label>
      <button class="fp-btn solid" onclick={runNoSql}>{t('workspaceTools.run')}</button>
    {/if}
  </div>

  {#if output}
    <pre class="fp-tools-output">{output}</pre>
  {/if}
</Dialog>

<style>
  .fp-tools-tabs { display: flex; gap: 6px; margin-bottom: 10px; flex-wrap: wrap; }
  .fp-tools-grid { display: flex; flex-direction: column; gap: 10px; }
  .fp-tools-output { max-height: 220px; overflow: auto; background: var(--gray-2); padding: 8px; border-radius: 4px; font-size: 12px; white-space: pre-wrap; }
</style>
