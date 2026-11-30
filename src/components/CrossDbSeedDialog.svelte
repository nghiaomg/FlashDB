<script lang="ts">
  import { untrack } from 'svelte';
  import Dialog from './ui/Dialog.svelte';
  import { t } from '@/lib/i18n';
  import { dialectFor, type SqlDialect } from '@/lib/dialect';
  import { buildCrossDbDuckDbScript, type CrossDbDataset } from '@/lib/crossDbJoin';
  import {
    buildSeedInsertSql,
    generateSeedRows,
    type SeedColumn,
  } from '@/lib/seedGenerator';

  interface Props {
    open?: boolean;
    connectionId?: string;
    dialect?: SqlDialect;
    defaultSchema?: string;
    defaultTable?: string;
    datasets?: CrossDbDataset[];
    onInsertSql?: (sql: string) => void;
    onClose: () => void;
  }

  let {
    open = false,
    connectionId = '',
    dialect,
    defaultSchema = 'public',
    defaultTable = '',
    datasets = [],
    onInsertSql,
    onClose,
  }: Props = $props();

  const activeDialect = $derived(dialect ?? dialectFor('duckdb'));

  let mode = $state<'duckdb' | 'seed'>('duckdb');
  let datasetsText = $state(
    untrack(() =>
      JSON.stringify(
        datasets.length > 0
          ? datasets
          : [{ alias: 'a', columns: ['id', 'name'], rows: [{ id: 1, name: 'r1' }] }],
        null,
        2
      )
    )
  );
  let joinSql = $state('SELECT * FROM "a" a');
  let columns = $state<SeedColumn[]>(
    untrack(() => [
      { name: 'id', dataType: 'bigint', nullable: false },
      { name: 'name', dataType: 'varchar', nullable: true },
    ])
  );
  let rowCount = $state(10);
  let seed = $state(42);
  let schema = $state(untrack(() => defaultSchema));
  let table = $state(untrack(() => defaultTable || 'seed_table'));

  let parsedDatasets = $derived.by((): CrossDbDataset[] => {
    try {
      const parsed: unknown = JSON.parse(datasetsText);
      if (!Array.isArray(parsed)) return [];
      return parsed.filter((item): item is CrossDbDataset => {
        if (!item || typeof item !== 'object') return false;
        const candidate = item as Partial<CrossDbDataset>;
        return typeof candidate.alias === 'string' && Array.isArray(candidate.columns);
      });
    } catch {
      return [];
    }
  });

  let script = $derived(buildCrossDbDuckDbScript(parsedDatasets, joinSql));

  let safeCount = $derived(Math.max(1, Math.min(5000, Math.trunc(Number(rowCount) || 1))));
  let preview = $derived(generateSeedRows(columns, safeCount, seed).slice(0, 10));
  let insertSql = $derived(
    buildSeedInsertSql(columns, safeCount, seed, schema, table, activeDialect)
  );

  function updateColumn(index: number, patch: Partial<SeedColumn>): void {
    columns = columns.map((column, position) => (position === index ? { ...column, ...patch } : column));
  }

  function addColumn(): void {
    columns = [...columns, { name: '', dataType: 'varchar', nullable: true }];
  }

  function removeColumn(index: number): void {
    columns = columns.filter((_, position) => position !== index);
  }

  function copy(sql: string): void {
    const clipboard = navigator.clipboard;
    if (clipboard) void clipboard.writeText(sql).catch(() => {});
  }

  function emit(sql: string): void {
    if (!sql.trim()) return;
    onInsertSql?.(sql);
  }
</script>

<Dialog
  {open}
  {onClose}
  title={t('workspaceTools.title')}
  description={t('workspaceTools.description')}
  width={820}
>
  <div class="m45-mode">
    <button type="button" class:active={mode === 'duckdb'} onclick={() => (mode = 'duckdb')}>duckdb</button>
    <button type="button" class:active={mode === 'seed'} onclick={() => (mode = 'seed')}>seed</button>
  </div>

  {#if mode === 'duckdb'}
    <div class="m45-field">
      <label for="m45-datasets">datasets</label>
      <textarea id="m45-datasets" class="fp-input sm" rows="9" bind:value={datasetsText}></textarea>
    </div>
    <div class="m45-field">
      <label for="m45-join">join</label>
      <textarea id="m45-join" class="fp-input sm" rows="3" bind:value={joinSql}></textarea>
    </div>
    <div class="m45-field">
      <label for="m45-script">script</label>
      <pre id="m45-script" class="m45-preview">{script}</pre>
    </div>
    <div class="m45-actions">
      <button type="button" onclick={() => copy(script)}>{t('query.copyToClipboard')}</button>
      <button type="button" onclick={() => emit(script)}>{t('workspaceTools.run')}</button>
    </div>
  {:else}
    <div class="m45-grid">
      <div class="m45-field">
        <label for="m45-schema">schema</label>
        <input id="m45-schema" class="fp-input sm" bind:value={schema} />
      </div>
      <div class="m45-field">
        <label for="m45-table">table</label>
        <input id="m45-table" class="fp-input sm" bind:value={table} />
      </div>
      <div class="m45-field">
        <label for="m45-count">rows</label>
        <input id="m45-count" class="fp-input sm" type="number" bind:value={rowCount} />
      </div>
      <div class="m45-field">
        <label for="m45-seed">seed</label>
        <input id="m45-seed" class="fp-input sm" type="number" bind:value={seed} />
      </div>
    </div>
    <div class="m45-columns">
      {#each columns as column, index (index)}
        <div class="m45-column">
          <input
            class="fp-input sm"
            aria-label={t('common.name')}
            placeholder={t('common.name')}
            value={column.name}
            oninput={(event) => updateColumn(index, { name: event.currentTarget.value })}
          />
          <input
            class="fp-input sm"
            aria-label={t('common.type')}
            placeholder={t('common.type')}
            value={column.dataType}
            oninput={(event) => updateColumn(index, { dataType: event.currentTarget.value })}
          />
          <label class="m45-nullable">
            <input
              type="checkbox"
              checked={column.nullable === true}
              onchange={(event) => updateColumn(index, { nullable: event.currentTarget.checked })}
            />
            <span>null</span>
          </label>
          <button type="button" title="-" aria-label="-" onclick={() => removeColumn(index)}>-</button>
        </div>
      {/each}
      <button type="button" onclick={addColumn}>+</button>
    </div>
    <div class="m45-field">
      <label for="m45-preview">preview</label>
      <pre id="m45-preview" class="m45-preview">{JSON.stringify(preview, null, 2)}</pre>
    </div>
    <div class="m45-field">
      <label for="m45-insert">insert</label>
      <pre id="m45-insert" class="m45-preview">{insertSql}</pre>
    </div>
    <div class="m45-actions">
      <button type="button" onclick={() => copy(insertSql)}>{t('query.copyToClipboard')}</button>
      <button type="button" onclick={() => emit(insertSql)}>{t('workspaceTools.run')}</button>
    </div>
  {/if}
</Dialog>

<style>
  .m45-mode {
    display: flex;
    gap: 6px;
    margin-bottom: 10px;
  }
  .m45-mode button.active {
    border-color: var(--accent-9);
    color: var(--accent-11);
  }
  .m45-field {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin-bottom: 8px;
  }
  .m45-field label {
    font-size: 11px;
    color: var(--gray-11);
  }
  .m45-grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 8px;
  }
  .m45-columns {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin-bottom: 8px;
  }
  .m45-column {
    display: grid;
    grid-template-columns: 1fr 1fr auto auto;
    gap: 6px;
    align-items: center;
  }
  .m45-nullable {
    display: flex;
    align-items: center;
    gap: 4px;
    font-size: 11px;
    color: var(--gray-11);
  }
  .m45-column button,
  .m45-actions button,
  .m45-mode button {
    border: 1px solid var(--gray-7);
    border-radius: 4px;
    background: var(--gray-2);
    color: var(--gray-12);
    cursor: pointer;
  }
  .m45-preview {
    max-height: 180px;
    overflow: auto;
    padding: 8px;
    border: 1px solid var(--gray-7);
    background: var(--gray-1);
    font-size: 11px;
  }
  .m45-actions {
    display: flex;
    justify-content: flex-end;
    gap: 6px;
  }
</style>
