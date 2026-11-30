<script lang="ts">
  import Dialog from './ui/Dialog.svelte';
  import { bridge } from '@/lib/bridge';
  import { dialectFor, type SqlDialect } from '@/lib/dialect';
  import { t, tp, te } from '@/lib/i18n';
  import type { BatchResult } from '@/types';
  import {
    analyzeObjectImpact,
    buildCrossEngineMigrationPlan,
    mapColumnTypeAcrossEngines,
    migrationEngineId,
    type ImpactForeignKey,
    type ImpactIndex,
    type ImpactTrigger,
    type ImpactView,
    type MigrationColumn,
    type MigrationEngineId,
  } from '@/lib/migrationPipeline';

  type ImpactTab = 'migrate' | 'impact';

  interface DisplayRow {
    values: unknown[];
  }

  let {
    open = false,
    targetConnectionId = '',
    sourceEngine,
    targetEngine,
    defaultTable = '',
    columns: sourceColumns = [],
    rows: sourceRows = [],
    onClose,
  }: {
    open: boolean;
    targetConnectionId?: string;
    sourceEngine?: SqlDialect;
    targetEngine?: SqlDialect;
    defaultTable?: string;
    columns?: MigrationColumn[];
    rows?: Record<string, unknown>[];
    onClose: () => void;
  } = $props();

  const ENGINE_OPTIONS: MigrationEngineId[] = ['postgresql', 'mysql', 'duckdb', 'mongodb'];
  const IMPACT_LABEL = 'impact'.toUpperCase();
  const ROLLBACK_LABEL = 'rollback'.toUpperCase();
  const EMPTY_JSON = '[]';

  function parseJsonArray<T>(text: string): { items: T[]; error: string } {
    try {
      const value: unknown = JSON.parse(text);
      if (!Array.isArray(value)) return { items: [], error: t('addRow.invalidJson') };
      return { items: value as T[], error: '' };
    } catch {
      return { items: [], error: t('addRow.invalidJson') };
    }
  }

  function labelFor(id: MigrationEngineId): string {
    return dialectFor(id).label;
  }

  let activeTab = $state<ImpactTab>('migrate');
  let sourceEngineId = $state<MigrationEngineId>('postgresql');
  let targetEngineId = $state<MigrationEngineId>('postgresql');
  let targetSchema = $state('public');
  let targetTable = $state('');
  let batchSize = $state(100);
  let columns = $state<MigrationColumn[]>([]);
  let rowsText = $state(EMPTY_JSON);

  let impactTable = $state('');
  let impactColumn = $state('');
  let fkText = $state(EMPTY_JSON);
  let viewText = $state(EMPTY_JSON);
  let triggerText = $state(EMPTY_JSON);
  let indexText = $state(EMPTY_JSON);

  let result = $state<BatchResult | null>(null);
  let busy = $state(false);

  $effect(() => {
    if (!open) return;
    sourceEngineId = migrationEngineId(sourceEngine ?? 'postgresql');
    targetEngineId = migrationEngineId(targetEngine ?? 'postgresql');
    targetTable = defaultTable;
    impactTable = defaultTable;
    columns = sourceColumns.map((column) => ({ ...column }));
    rowsText = JSON.stringify(sourceRows, null, 2);
  });

  let sourceDialect = $derived(dialectFor(sourceEngineId));
  let targetDialect = $derived(dialectFor(targetEngineId));
  let parsedRows = $derived(parseJsonArray<Record<string, unknown>>(rowsText));

  let plan = $derived.by(() => {
    try {
      return buildCrossEngineMigrationPlan({
        sourceEngine: sourceDialect,
        targetEngine: targetDialect,
        targetSchema,
        targetTable,
        columns,
        rows: parsedRows.items,
        batchSize,
      });
    } catch {
      return null;
    }
  });

  let mappedColumns = $derived(
    columns.map((column) => ({
      name: column.name,
      type: mapColumnTypeAcrossEngines(column.sourceType, sourceDialect, targetDialect),
    }))
  );

  let impact = $derived.by(() => {
    const foreignKeys = parseJsonArray<ImpactForeignKey>(fkText).items;
    const views = parseJsonArray<ImpactView>(viewText).items;
    const triggers = parseJsonArray<ImpactTrigger>(triggerText).items;
    const indexes = parseJsonArray<ImpactIndex>(indexText).items;
    try {
      return analyzeObjectImpact({
        targetTable: impactTable,
        targetColumn: impactColumn,
        foreignKeys,
        views,
        triggers,
        indexes,
      });
    } catch {
      return null;
    }
  });

  let migrateSql = $derived(
    plan ? [...plan.ddlStatements, ...plan.dataStatements].join('\n\n') : ''
  );
  async function execute(statements: string[]): Promise<void> {
    if (!targetConnectionId || statements.length === 0 || busy) return;
    busy = true;
    result = null;
    try {
      result = await bridge.query.runBatch(targetConnectionId, statements);
    } catch (error) {
      result = {
        ok: false,
        error: error instanceof Error ? error.message : String(error),
      };
    } finally {
      busy = false;
    }
  }

  function addColumn(): void {
    columns = [...columns, { name: '', sourceType: 'TEXT', nullable: true }];
  }

  function riskLabel(level: string): string {
    return level.toUpperCase();
  }

  function previewRows(rows: unknown[]): DisplayRow[] {
    return rows.map((row) => ({
      values: row !== null && typeof row === 'object' ? Object.keys(row as Record<string, unknown>).map((key) => (row as Record<string, unknown>)[key]) : [row],
    }));
  }
</script>

<Dialog {open} onClose={onClose} title={t('snippets.folders.migration')} width={1020}>
  <div class="m51-wrap">
    <div class="fp-tabnav m51-tabs" role="tablist" aria-label={t('snippets.folders.migration')}>
      <button
        type="button"
        role="tab"
        aria-selected={activeTab === 'migrate'}
        data-active={activeTab === 'migrate' ? 'true' : 'false'}
        onclick={() => (activeTab = 'migrate')}>{t('snippets.folders.migration')}</button
      >
      <button
        type="button"
        role="tab"
        aria-selected={activeTab === 'impact'}
        data-active={activeTab === 'impact' ? 'true' : 'false'}
        onclick={() => (activeTab = 'impact')}>{IMPACT_LABEL}</button
      >
    </div>

    {#if activeTab === 'migrate'}
      <div class="m51-form">
        <div class="fp-field">
          <label for="m51-source">{t('workspaceTools.source')}</label>
          <select id="m51-source" class="fp-select sm" bind:value={sourceEngineId}>
            {#each ENGINE_OPTIONS as engine (engine)}
              <option value={engine}>{labelFor(engine)}</option>
            {/each}
          </select>
        </div>
        <div class="fp-field">
          <label for="m51-target">{t('workspaceTools.target')}</label>
          <select id="m51-target" class="fp-select sm" bind:value={targetEngineId}>
            {#each ENGINE_OPTIONS as engine (engine)}
              <option value={engine}>{labelFor(engine)}</option>
            {/each}
          </select>
        </div>
        <div class="fp-field">
          <label for="m51-schema">{t('snippets.folders.schema')}</label>
          <input id="m51-schema" class="fp-input sm" bind:value={targetSchema} />
        </div>
        <div class="fp-field">
          <label for="m51-table">{t('common.table')}</label>
          <input id="m51-table" class="fp-input sm" bind:value={targetTable} />
        </div>
        <div class="fp-field">
          <label for="m51-batch">{t('csvImport.batchSize')}</label>
          <input id="m51-batch" class="fp-input sm" type="number" min="1" bind:value={batchSize} />
        </div>
      </div>

      <div class="m51-section">{t('table.columns')}</div>
      <div class="m51-columns">
        {#each columns as column, index (index)}
          <div class="m51-column-row">
            <input class="fp-input sm" bind:value={column.name} aria-label={t('common.name')} />
            <input class="fp-input sm" bind:value={column.sourceType} aria-label={t('common.type')} />
            <label class="m51-check"><input type="checkbox" bind:checked={column.nullable} />{t('common.nullable')}</label>
            <label class="m51-check"><input type="checkbox" bind:checked={column.isPrimaryKey} />{t('common.primaryKey')}</label>
            <button
              type="button"
              class="fp-btn xs ghost"
              aria-label={t('common.clear')}
              onclick={() => (columns = columns.filter((_, i) => i !== index))}>×</button
            >
          </div>
        {/each}
      </div>
      <button type="button" class="fp-btn sm" onclick={addColumn}>{t('data.addRow')}</button>

      {#if mappedColumns.length > 0}
        <div class="m51-mapped">
          {#each mappedColumns as mapped (mapped.name)}
            <span class="fp-badge blue">{mapped.name}: {mapped.type}</span>
          {/each}
        </div>
      {/if}

      <div class="fp-field">
        <label for="m51-rows">JSON</label>
        <textarea id="m51-rows" class="fp-input m51-textarea" bind:value={rowsText}></textarea>
      </div>
      {#if parsedRows.error}
        <div class="m51-error">{parsedRows.error}</div>
      {/if}

      <div class="m51-preview">
        <div class="m51-preview-head">
          <span>{t('table.sqlPreview')}</span>
          <span class="m51-actions">
            <button
              type="button"
              class="fp-btn sm ghost"
              disabled={!plan || plan.rollbackStatements.length === 0 || busy}
              onclick={() => execute(plan ? plan.rollbackStatements : [])}>{ROLLBACK_LABEL}</button
            >
            <button
              type="button"
              class="fp-btn sm solid"
              disabled={!migrateSql || busy || !targetConnectionId}
              onclick={() => execute(plan ? [...plan.ddlStatements, ...plan.dataStatements] : [])}>{t('query.run')}</button
            >
          </span>
        </div>
        <pre class="m51-sql">{migrateSql || t('common.noItems')}</pre>
      </div>

      <div class="m51-section">{t('diagnostics.actions')}</div>
      {#if plan && plan.warnings.length > 0}
        <ul class="m51-warnings">
          {#each plan.warnings as warning, index (index)}
            <li>{warning}</li>
          {/each}
        </ul>
      {:else}
        <div class="m51-note">{t('backupRestore.noWarnings')}</div>
      {/if}
    {:else}
      <div class="m51-form">
        <div class="fp-field">
          <label for="m51-impact-table">{t('common.table')}</label>
          <input id="m51-impact-table" class="fp-input sm" bind:value={impactTable} />
        </div>
        <div class="fp-field">
          <label for="m51-impact-column">{t('table.columns')}</label>
          <input id="m51-impact-column" class="fp-input sm" bind:value={impactColumn} />
        </div>
      </div>
      <div class="m51-form">
        <div class="fp-field">
          <label for="m51-fk">FK</label>
          <textarea id="m51-fk" class="fp-input m51-textarea short" bind:value={fkText}></textarea>
        </div>
        <div class="fp-field">
          <label for="m51-view">VIEW</label>
          <textarea id="m51-view" class="fp-input m51-textarea short" bind:value={viewText}></textarea>
        </div>
        <div class="fp-field">
          <label for="m51-trigger">TRIGGER</label>
          <textarea id="m51-trigger" class="fp-input m51-textarea short" bind:value={triggerText}></textarea>
        </div>
        <div class="fp-field">
          <label for="m51-index">INDEX</label>
          <textarea id="m51-index" class="fp-input m51-textarea short" bind:value={indexText}></textarea>
        </div>
      </div>

      {#if impact}
        <div class="m51-risk">
          <span class="fp-badge" data-level={impact.riskLevel}>{riskLabel(impact.riskLevel)}</span>
          <span>{tp('common.statements', impact.dependents.length)}</span>
        </div>
        {#if impact.dependents.length > 0}
          <div class="m51-table-scroll">
            <table class="m51-grid">
              <thead>
                <tr><th>{t('common.type')}</th><th>{t('common.name')}</th><th>{t('common.sql')}</th></tr>
              </thead>
              <tbody>
                {#each impact.dependents as dependent, index (index)}
                  <tr>
                    <td>{dependent.kind}</td>
                    <td>{dependent.name}</td>
                    <td>{dependent.detail}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {/if}
        <div class="m51-preview">
          <div class="m51-preview-head">
            <span>{t('table.sqlPreview')}</span>
            <button
              type="button"
              class="fp-btn sm solid"
              disabled={busy || !targetConnectionId}
              onclick={() => execute(impact.recommendedOrder)}>{t('query.run')}</button
            >
          </div>
          <pre class="m51-sql">{impact.recommendedOrder.join('\n')}</pre>
        </div>
      {:else}
        <div class="m51-error">{t('addRow.invalidJson')}</div>
      {/if}
    {/if}

    {#if result}
      <div class="m51-result">
        {#if result.ok}
          <div class="m51-note">{tp('common.statements', (result.results ?? []).length)}</div>
          {#each previewRows(result.results ?? []) as row, index (index)}
            <div class="m51-row">{row.values.map((value) => String(value)).join(' | ')}</div>
          {/each}
        {:else}
          <div class="m51-error">{te(result.error) || t('query.unknownBatchError')}</div>
        {/if}
      </div>
    {/if}
  </div>
</Dialog>

<style>
  .m51-wrap {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .m51-tabs {
    border-bottom: 1px solid var(--gray-a5);
    gap: 6px;
  }
  .m51-form {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 10px 14px;
  }
  .m51-section {
    font-size: 12px;
    font-weight: 600;
    color: var(--gray-11);
    border-bottom: 1px solid var(--gray-a4);
    padding-bottom: 4px;
  }
  .m51-columns {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .m51-column-row {
    display: grid;
    grid-template-columns: 1fr 1fr auto auto auto;
    gap: 6px;
    align-items: center;
  }
  .m51-check {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: 12px;
    color: var(--gray-12);
    white-space: nowrap;
  }
  .m51-mapped {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .m51-textarea {
    min-height: 110px;
    font-family: monospace;
    resize: vertical;
  }
  .m51-textarea.short {
    min-height: 62px;
  }
  .m51-preview {
    border: 1px solid var(--gray-a5);
    border-radius: 6px;
    background: var(--gray-a2);
    overflow: hidden;
  }
  .m51-preview-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 6px 10px;
    border-bottom: 1px solid var(--gray-a4);
    font-size: 12px;
    color: var(--gray-11);
  }
  .m51-actions {
    display: inline-flex;
    gap: 6px;
  }
  .m51-sql {
    margin: 0;
    padding: 10px;
    font-size: 12px;
    line-height: 1.5;
    white-space: pre-wrap;
    word-break: break-word;
    color: var(--gray-12);
  }
  .m51-risk {
    display: flex;
    align-items: center;
    gap: 10px;
    font-size: 12px;
    color: var(--gray-11);
  }
  .m51-risk [data-level='critical'] {
    background: var(--red-a3);
    color: var(--red-11);
  }
  .m51-risk [data-level='warn'] {
    background: var(--amber-a3);
    color: var(--amber-11);
  }
  .m51-table-scroll {
    max-height: 220px;
    overflow: auto;
    border: 1px solid var(--gray-a5);
    border-radius: 6px;
  }
  .m51-grid {
    width: 100%;
    border-collapse: collapse;
    font-size: 12px;
  }
  .m51-grid th,
  .m51-grid td {
    text-align: left;
    padding: 6px 8px;
    border-bottom: 1px solid var(--gray-a4);
    white-space: nowrap;
  }
  .m51-grid th {
    position: sticky;
    top: 0;
    background: var(--gray-a2);
    color: var(--gray-11);
    font-weight: 600;
  }
  .m51-note,
  .m51-row {
    font-size: 12px;
    color: var(--gray-11);
  }
  .m51-error {
    font-size: 12px;
    color: var(--red-11, var(--gray-11));
  }
  .m51-warnings {
    margin: 0;
    padding-left: 18px;
    font-size: 12px;
    color: var(--amber-11, var(--gray-11));
  }
  .m51-result {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
</style>
