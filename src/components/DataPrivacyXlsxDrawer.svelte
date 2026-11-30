<script lang="ts">
  import { t } from '@/lib/i18n';
  import Icon from './Icon.svelte';
  import type { SqlDialect } from '@/lib/dialect';
  import {
    buildImportStatements,
    inferImportColumns,
    type ColumnMapping,
    type ConflictMode,
  } from '@/lib/dataImport';
  import { detectSensitiveColumns, maskResultRows } from '@/lib/dataMasking';
  import {
    buildXlsxWorkbook,
    parseXlsxWorkbook,
    type XlsxSheet,
  } from '@/lib/xlsxBridge';

  let {
    open = false,
    connectionId = '',
    dialect,
    defaultSchema = '',
    defaultTable = '',
    columns = [],
    rows = [],
    onClose,
  }: {
    open?: boolean;
    connectionId?: string;
    dialect?: SqlDialect;
    defaultSchema?: string;
    defaultTable?: string;
    columns?: string[];
    rows?: Record<string, unknown>[];
    onClose: () => void;
  } = $props();

  type Tab = 'xlsx' | 'pii';

  let tab = $state<Tab>('xlsx');
  let sheets = $state<XlsxSheet[]>([]);
  let activeSheet = $state(0);
  let fileError = $state('');
  let sqlText = $state('');
  let conflictMode = $state<ConflictMode>('insert');
  let unmaskedColumns = $state<Set<string>>(new Set());

  let importDialect = $derived(
    dialect?.id === 'postgres' || dialect?.id === 'mysql' || dialect?.id === 'duckdb'
      ? dialect.id
      : 'duckdb'
  );
  let currentColumns = $derived(
    sheets.length > 0 ? sheets[activeSheet]?.headers ?? [] : columns
  );
  let currentRows = $derived(sheets.length > 0 ? sheets[activeSheet]?.rows ?? [] : rows);
  let stringRows = $derived(
    currentRows.map((row) =>
      Object.fromEntries(
        currentColumns.map((name) => {
          const value = row[name];
          return [name, value === null || value === undefined ? '' : String(value)];
        })
      )
    )
  );
  let inferred = $derived(inferImportColumns(stringRows, currentColumns));
  let detected = $derived(detectSensitiveColumns(currentColumns));
  let maskedRows = $derived(
    maskResultRows(currentColumns, currentRows, {
      unmaskedColumns: [...unmaskedColumns],
    })
  );

  async function handleFile(event: Event): Promise<void> {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    if (!file) return;
    try {
      const book = await parseXlsxWorkbook(await file.arrayBuffer());
      sheets = book.sheets;
      activeSheet = 0;
      fileError = '';
      sqlText = '';
    } catch (error) {
      fileError = error instanceof Error ? error.message : t('common.unknownError');
      sheets = [];
    }
  }

  function makeSql(mode: ConflictMode): void {
    conflictMode = mode;
    const mappings: ColumnMapping[] = inferred.map((item) => ({
      sourceColumn: item.name,
      targetColumn: item.name,
    }));
    const conflictKeys =
      mode === 'insert' ? [] : currentColumns.filter((name) => /id|key/i.test(name)).slice(0, 2);
    if (mode !== 'insert' && conflictKeys.length === 0) {
      sqlText = t('common.unknownError');
      return;
    }
    try {
      sqlText = buildImportStatements(stringRows, {
        dialect: importDialect,
        schema: defaultSchema || undefined,
        table: defaultTable || 'imported',
        mappings,
        conflictMode: mode,
        conflictKeys,
      }).join('\n\n');
    } catch (error) {
      sqlText = error instanceof Error ? error.message : t('common.unknownError');
    }
  }

  async function exportRows(dataRows: Record<string, unknown>[]): Promise<void> {
    if (currentColumns.length === 0) return;
    const name = (defaultTable || sheets[activeSheet]?.name || 'sheet').replace(/[^\w.-]+/g, '_');
    const bytes = await buildXlsxWorkbook([{ name, columns: currentColumns, rows: dataRows }]);
    const url = URL.createObjectURL(
      new Blob([bytes as BlobPart], {
        type: 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
      })
    );
    const anchor = document.createElement('a');
    anchor.href = url;
    anchor.download = `${name}.xlsx`;
    anchor.click();
    URL.revokeObjectURL(url);
  }

  function toggleUnmask(column: string): void {
    const next = new Set(unmaskedColumns);
    if (next.has(column)) next.delete(column);
    else next.add(column);
    unmaskedColumns = next;
  }

  function handleKeydown(event: KeyboardEvent): void {
    if (open && event.key === 'Escape') {
      event.stopPropagation();
      onClose();
    }
  }
</script>

<svelte:window onkeydown={handleKeydown} />

{#if open}
  <div
    class="fp-privacy-overlay"
    role="presentation"
    style="position:fixed;inset:0;z-index:82;display:flex;justify-content:flex-end;background:rgba(0,0,0,0.45)"
    onclick={(event) => {
      if (event.target === event.currentTarget) onClose();
    }}
  >
    <div
      class="fp-privacy-drawer"
      role="dialog"
      aria-modal="true"
      aria-label={t('data.importExport')}
      style="width:min(760px,100vw);height:100%;display:flex;flex-direction:column;background:var(--color-panel-solid,var(--gray-1));border-left:1px solid var(--gray-a5)"
    >
      <div style="display:flex;align-items:center;gap:8px;padding:10px 14px;border-bottom:1px solid var(--gray-a5)">
        <span style="flex:1;font-weight:600">{t('data.importExport')}</span>
        {#if connectionId}
          <span class="fp-sublabel" style="overflow:hidden;text-overflow:ellipsis">{connectionId}</span>
        {/if}
        <button class="fp-icon-btn sm" onclick={onClose} aria-label={t('common.close')}>
          <Icon name="x" size={13} />
        </button>
      </div>

      <div style="display:flex;gap:4px;padding:8px 14px;border-bottom:1px solid var(--gray-a4)">
        {#each ['xlsx', 'pii'] as item (item)}
          <button
            type="button"
            class="fp-btn ghost sm"
            data-active={tab === item}
            aria-pressed={tab === item}
            onclick={() => (tab = item as Tab)}
            style="text-transform:uppercase"
          >
            {item}
          </button>
        {/each}
      </div>

      <div style="flex:1;min-height:0;overflow:auto;padding:14px">
        {#if tab === 'xlsx'}
          <div style="display:flex;align-items:center;gap:8px;flex-wrap:wrap">
            <input
              class="fp-input sm"
              type="file"
              accept=".xlsx"
              onchange={(event) => void handleFile(event)}
              aria-label={t('data.import')}
            />
            {#if sheets.length > 0}
              {#each sheets as sheet, index (sheet.name)}
                <button
                  type="button"
                  class="fp-btn ghost sm"
                  data-active={activeSheet === index}
                  onclick={() => {
                    activeSheet = index;
                    sqlText = '';
                  }}
                >
                  {sheet.name}
                </button>
              {/each}
            {/if}
          </div>
          {#if fileError}
            <div class="fp-error" style="margin-top:8px">{fileError}</div>
          {/if}
          <div class="fp-sublabel" style="margin-top:10px;text-transform:uppercase">sheet</div>
          <div style="display:flex;flex-wrap:wrap;gap:4px;margin-top:4px">
            {#each currentColumns as name (name)}
              <span class="fp-badge">{name}</span>
            {/each}
          </div>
          <div style="display:flex;gap:6px;flex-wrap:wrap;margin-top:12px">
            <button type="button" class="fp-btn soft sm" onclick={() => makeSql('insert')} style="text-transform:uppercase">
              insert
            </button>
            <button type="button" class="fp-btn soft sm" onclick={() => makeSql('upsert')} style="text-transform:uppercase">
              upsert
            </button>
            <button
              type="button"
              class="fp-btn soft sm"
              onclick={() => void exportRows(currentRows)}
              style="text-transform:uppercase"
            >
              {t('data.export')}
            </button>
          </div>
          <textarea
            class="fp-textarea"
            style="width:100%;min-height:180px;margin-top:10px;font-family:var(--font-mono,monospace)"
            value={sqlText}
            readonly
            aria-label={t('common.sql')}
          ></textarea>
        {:else}
          <div style="display:flex;flex-wrap:wrap;gap:6px">
            {#each currentColumns as name (name)}
              <button
                type="button"
                class="fp-btn ghost sm"
                data-active={name in detected && !unmaskedColumns.has(name)}
                onclick={() => toggleUnmask(name)}
                style="text-transform:uppercase"
              >
                {name}
              </button>
            {/each}
          </div>
          <div style="display:flex;gap:6px;margin-top:12px">
            <button
              type="button"
              class="fp-btn soft sm"
              onclick={() => void exportRows(maskedRows)}
              style="text-transform:uppercase"
            >
              {t('data.export')}
            </button>
          </div>
          <table class="fp-result-table" style="margin-top:10px;width:100%">
            <thead>
              <tr>
                {#each currentColumns as name (name)}
                  <th>{name}</th>
                {/each}
              </tr>
            </thead>
            <tbody>
              {#each maskedRows.slice(0, 20) as row, index (index)}
                <tr>
                  {#each currentColumns as name (name)}
                    <td>{row[name] === null || row[name] === undefined ? '' : String(row[name])}</td>
                  {/each}
                </tr>
              {/each}
            </tbody>
          </table>
        {/if}
      </div>

      <div style="display:flex;justify-content:flex-end;gap:8px;padding:10px 14px;border-top:1px solid var(--gray-a5)">
        <button type="button" class="fp-btn ghost" onclick={onClose}>{t('common.close')}</button>
      </div>
    </div>
  </div>
{/if}
