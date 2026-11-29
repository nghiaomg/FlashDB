<script lang="ts">
  import Dialog from './ui/Dialog.svelte';
  import Icon from './Icon.svelte';
  import { bridge } from '@/lib/bridge';
  import { te, t, tp } from '@/lib/i18n';
  import { dialectFor } from '@/lib/dialect';
  import {
    buildImportStatements,
    inferImportColumns,
    parseImportPayload,
    type ColumnMapping,
    type ConflictMode,
    type ImportColumnInfo,
    type ImportFormat,
    type ParsedImport,
  } from '@/lib/dataImport';
  import type { ConnectionConfig } from '@/types';

  let {
    open,
    onClose,
    connectionId,
    connection,
    schema = '',
    table = '',
  }: {
    open: boolean;
    onClose: () => void;
    connectionId: string;
    connection: ConnectionConfig | null;
    schema?: string;
    table?: string;
  } = $props();

  let format = $state<ImportFormat>('csv');
  let payload = $state('');
  let parsed = $state<ParsedImport>({ columns: [], rows: [] });
  let columns = $state<ImportColumnInfo[]>([]);
  let mappings = $state<ColumnMapping[]>([]);
  let conflictMode = $state<ConflictMode>('insert');
  let conflictKeys = $state('');
  let batchSize = $state(200);
  let statements = $state<string[]>([]);
  let message = $state('');
  let busy = $state(false);

  const dialect = $derived(dialectFor(connection?.driver));
  const dialectId = $derived(
    dialect.id === 'mysql' || dialect.id === 'duckdb' ? dialect.id : 'postgres'
  );

  function errorText(error: unknown): string {
    return error instanceof Error ? error.message : String(error);
  }

  async function readFile(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    if (!file) return;
    payload = await file.text();
    analyze();
  }

  function preview() {
    try {
      statements = buildImportStatements(parsed.rows, {
        dialect: dialectId,
        schema: schema || undefined,
        table,
        mappings,
        conflictMode,
        conflictKeys: conflictKeys.split(',').map((key) => key.trim()).filter(Boolean),
        batchSize,
        columnTypes: Object.fromEntries(columns.map((column) => [column.name, column.inferredType])),
      });
      message = '';
    } catch (error) {
      statements = [];
      message = errorText(error);
    }
  }

  function analyze() {
    try {
      parsed = parseImportPayload(payload, { format });
      columns = inferImportColumns(parsed.rows, parsed.columns);
      mappings = columns.map((column) => ({ sourceColumn: column.name, targetColumn: column.name }));
      preview();
    } catch (error) {
      message = errorText(error);
    }
  }

  async function execute() {
    if (statements.length === 0) return;
    busy = true;
    try {
      const result = await bridge.query.runBatch(connectionId, statements);
      message = result.ok
        ? tp('csvImport.successInserted', parsed.rows.length)
        : te(result.error ?? '') || errorText(result.error ?? '');
    } catch (error) {
      message = errorText(error);
    } finally {
      busy = false;
    }
  }

  async function copySql() {
    try {
      await navigator.clipboard.writeText(statements.join('\n'));
      message = t('common.copied');
    } catch {
      message = t('common.unknownError');
    }
  }
</script>

<Dialog
  {open}
  onClose={() => onClose()}
  title={t('csvImport.title', { table })}
  description={t('csvImport.description')}
  width={760}
>
  <div class="fp-import-toolbar">
    <label class="fp-field">
      <span>{t('common.type')}</span>
      <select class="fp-select" bind:value={format}>
        <option value="csv">CSV</option>
        <option value="tsv">TSV</option>
        <option value="json">JSON</option>
      </select>
    </label>
    <label class="fp-btn soft">
      <Icon name="upload" size={13} /> {t('csvImport.changeFile')}
      <input type="file" accept=".csv,.tsv,.json" hidden onchange={readFile} />
    </label>
    <button class="fp-btn" onclick={analyze}>{t('workspaceTools.run')}</button>
  </div>

  <textarea
    class="fp-textarea"
    rows="5"
    bind:value={payload}
    spellcheck="false"
    aria-label={t('workspaceTools.payload')}
    placeholder={t('csvImport.dropHere')}
  ></textarea>

  {#if columns.length > 0}
    <div class="fp-import-grid">
      <span class="fp-sublabel">{t('csvImport.csvColumn')}</span>
      <span class="fp-sublabel">{t('csvImport.tableColumn')}</span>
      <span class="fp-sublabel">{t('common.type')}</span>
      {#each columns as column, index (column.name)}
        <span>{column.name}</span>
        <input
          class="fp-input sm"
          bind:value={mappings[index].targetColumn}
          aria-label={column.name}
        />
        <span class="fp-sublabel">{column.inferredType}</span>
      {/each}
    </div>
  {/if}

  <div class="fp-import-toolbar">
    <label class="fp-field">
      <span>{t('common.type')}</span>
      <select class="fp-select" bind:value={conflictMode}>
        <option value="insert">insert</option>
        <option value="ignore">ignore</option>
        <option value="upsert">upsert</option>
      </select>
    </label>
    <label class="fp-field">
      <span>{t('workspaceTools.keys')}</span>
      <input class="fp-input" bind:value={conflictKeys} />
    </label>
    <label class="fp-field">
      <span>{t('csvImport.batchSize')}</span>
      <input class="fp-input" type="number" min="1" max="2000" bind:value={batchSize} />
    </label>
  </div>

  <div class="fp-import-summary">
    <span>{tp('csvImport.rowsDetected', parsed.rows.length)}</span>
    <span>{tp('common.statements', statements.length)}</span>
  </div>
  <pre class="fp-import-sql">{statements.join('\n')}</pre>

  {#if message}
    <div class="fp-sublabel fp-import-message">{message}</div>
  {/if}

  {#snippet footer()}
    <button class="fp-btn ghost" onclick={() => onClose()}>{t('common.close')}</button>
    <button class="fp-btn" onclick={() => void copySql()} disabled={statements.length === 0}>
      <Icon name="copy" size={12} /> {t('common.copied')}
    </button>
    <button
      class="fp-btn solid"
      onclick={() => void execute()}
      disabled={busy || statements.length === 0 || !table}
    >
      {busy ? t('csvImport.importing') : tp('csvImport.importButton', parsed.rows.length)}
    </button>
  {/snippet}
</Dialog>

<style>
  .fp-import-toolbar { display: flex; gap: 10px; align-items: flex-end; margin-bottom: 10px; flex-wrap: wrap; }
  .fp-import-grid { display: grid; grid-template-columns: 1fr 1fr 90px; gap: 6px; margin: 10px 0; align-items: center; font-size: 12px; }
  .fp-import-summary { display: flex; gap: 12px; margin-top: 10px; font-size: 12px; }
  .fp-import-sql { max-height: 180px; overflow: auto; background: var(--gray-2); padding: 8px; border-radius: 4px; font-size: 11.5px; }
  .fp-import-message { padding: 6px 0; }
</style>
