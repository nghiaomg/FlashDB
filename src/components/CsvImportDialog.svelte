<script lang="ts">
  import Dialog from './ui/Dialog.svelte';
  import Icon from './Icon.svelte';
  import { bridge } from '@/lib/bridge';
  import { dialectFor } from '@/lib/dialect';
  import { formatColumnValue, isAutoUuidColumn } from '@/lib/sqlBuilders';
  import { kindOf } from '@/stores/connections.svelte';
  import { t, tp, te } from '@/lib/i18n';
  import type { ColumnInfo } from '@/types';

  let {
    open,
    onOpenChange,
    connectionId,
    schema,
    table,
    columns,
    onImported,
  }: {
    open: boolean;
    onOpenChange: (open: boolean) => void;
    connectionId: string;
    schema: string;
    table: string;
    columns: ColumnInfo[];
    onImported: () => void;
  } = $props();

  type Step = 'upload' | 'map' | 'importing' | 'done';

  interface ColumnMapping {
    csvCol: string;
    tableCol: string | null;
  }

  interface ImportResult {
    ok: boolean;
    inserted: number;
    errors: string[];
  }

  let step = $state<Step>('upload');
  let fileName = $state('');
  let csvHeaders = $state<string[]>([]);
  let csvRows = $state<string[][]>([]);
  let mapping = $state<ColumnMapping[]>([]);
  let batchSize = $state(100);
  let loading = $state(false);
  let error = $state<string | null>(null);
  let progress = $state(0);
  let result = $state<ImportResult | null>(null);
  let dragging = $state(false);
  let fileInput = $state<HTMLInputElement | null>(null);

  let dialect = $derived(dialectFor(kindOf(connectionId)));

  $effect(() => {
    if (!open) return;
    step = 'upload';
    fileName = '';
    csvHeaders = [];
    csvRows = [];
    mapping = [];
    error = null;
    result = null;
    progress = 0;
    loading = false;
    dragging = false;
  });

  function parseCsv(text: string): { headers: string[]; rows: string[][] } {
    const lines = text.split(/\r?\n/).filter((line) => line.trim().length > 0);
    if (lines.length === 0) return { headers: [], rows: [] };

    const parseRow = (line: string): string[] => {
      const cells: string[] = [];
      let current = '';
      let inQuotes = false;
      for (let i = 0; i < line.length; i++) {
        const char = line[i];
        if (char === '"') {
          if (inQuotes && line[i + 1] === '"') {
            current += '"';
            i++;
          } else {
            inQuotes = !inQuotes;
          }
        } else if (char === ',' && !inQuotes) {
          cells.push(current.trim());
          current = '';
        } else {
          current += char;
        }
      }
      cells.push(current.trim());
      return cells;
    };

    return { headers: parseRow(lines[0]), rows: lines.slice(1).map(parseRow) };
  }

  function applyFile(text: string, name: string) {
    const parsed = parseCsv(text);
    if (parsed.headers.length === 0) {
      error = t('csvImport.emptyCsv');
      return;
    }
    fileName = name;
    csvHeaders = parsed.headers;
    csvRows = parsed.rows;
    mapping = parsed.headers.map((header) => {
      const match = columns.find(
        (column) => column.column_name.toLowerCase() === header.toLowerCase()
      );
      return { csvCol: header, tableCol: match ? match.column_name : null };
    });
    error = null;
    step = 'map';
  }

  async function handleFiles(files: FileList | null) {
    const file = files?.[0];
    if (!file) return;
    if (!file.name.toLowerCase().endsWith('.csv') && file.type !== 'text/csv') {
      error = t('csvImport.dropCsv');
      return;
    }
    const text = await file.text();
    applyFile(text, file.name);
  }

  function handleFileInput(event: Event & { currentTarget: HTMLInputElement }) {
    void handleFiles(event.currentTarget.files);
    event.currentTarget.value = '';
  }

  function handleDrop(event: DragEvent) {
    event.preventDefault();
    dragging = false;
    void handleFiles(event.dataTransfer?.files ?? null);
  }

  let selectedCount = $derived(mapping.filter((item) => item.tableCol !== null).length);

  let generateInserts = $derived.by(() => {
    const selected = mapping.filter((item) => item.tableCol !== null);
    if (selected.length === 0) return [];

    const autoId = columns.find((column) => isAutoUuidColumn(column));
    const hasAutoId = !!autoId;
    const isIdMapped = selected.some((item) => item.tableCol === autoId?.column_name);

    const tableColumns = selected.map((item) => item.tableCol as string);
    if (autoId && !isIdMapped) tableColumns.push(autoId.column_name);
    const meta = columns.filter((column) => tableColumns.includes(column.column_name));

    return csvRows.map((row) => {
      const values = tableColumns.map((tableColumn) => {
        if (autoId && !isIdMapped && tableColumn === autoId.column_name) {
          return dialect.uuidExpr();
        }
        const csvColumn = mapping.find((item) => item.tableCol === tableColumn)?.csvCol ?? '';
        const index = csvHeaders.indexOf(csvColumn);
        const raw = index >= 0 ? (row[index] ?? '') : '';
        const column = meta.find((item) => item.column_name === tableColumn);
        return column ? formatColumnValue(raw, column, dialect) : 'NULL';
      });
      const names = tableColumns.map((name) => dialect.quoteIdent(name)).join(', ');
      return `INSERT INTO ${dialect.quoteQualified(schema, table)} (${names}) VALUES (${values.join(', ')});`;
    });
  });

  let previewRows = $derived(csvRows.slice(0, 5));

  async function handleImport() {
    loading = true;
    progress = 0;
    error = null;
    const statements = generateInserts;
    const total = statements.length;
    let inserted = 0;
    const errors: string[] = [];
    result = { ok: true, inserted: 0, errors };

    for (let i = 0; i < total; i += batchSize) {
      const batch = statements.slice(i, i + batchSize);
      try {
        const response = await bridge.query.transaction(connectionId, batch);
        if (response.ok) {
          inserted += response.affectedCounts?.reduce((sum, count) => sum + count, 0) ?? batch.length;
        } else {
          errors.push(
            t('csvImport.batchError', {
              batch: Math.floor(i / batchSize) + 1,
              error: te(response.error) || t('common.unknownError'),
            })
          );
        }
      } catch (err) {
        errors.push(
          t('csvImport.batchError', {
            batch: Math.floor(i / batchSize) + 1,
            error: err instanceof Error ? err.message : String(err),
          })
        );
      }
      progress = Math.round(((i + batch.length) / total) * 100);
    }

    result = { ok: errors.length === 0, inserted, errors };
    step = 'done';
    loading = false;
    if (inserted > 0) onImported();
  }

  function startImport() {
    if (selectedCount === 0) {
      error = t('csvImport.mapAtLeastOne');
      return;
    }
    step = 'importing';
    void handleImport();
  }

  function setMapping(csvCol: string, value: string) {
    mapping = mapping.map((item) =>
      item.csvCol === csvCol
        ? { ...item, tableCol: value === '__skip__' ? null : value }
        : item
    );
  }

  function typeOf(tableCol: string | null): string {
    if (!tableCol) return '—';
    return columns.find((column) => column.column_name === tableCol)?.data_type ?? '—';
  }
</script>

<Dialog
  {open}
  onClose={() => onOpenChange(false)}
  title={t('csvImport.title', { table: `${schema}.${table}` })}
  description={t('csvImport.description')}
  width={720}
>
  {#if error}
    <div class="fp-callout red" style="margin-bottom:12px">
      <Icon name="alert" size={14} />
      <span>{error}</span>
    </div>
  {/if}

  {#if step === 'upload'}
    <button
      type="button"
      class="fp-dropzone"
      style="width:100%"
      data-dragging={dragging}
      onclick={() => fileInput?.click()}
      ondragover={(event) => {
        event.preventDefault();
        dragging = true;
      }}
      ondragleave={() => (dragging = false)}
      ondrop={handleDrop}
    >
      <Icon name="upload" size={30} color="var(--gray-8)" />
      <span class="fp-drop-title">{t('csvImport.dropHere')}</span>
    </button>
    <input
      bind:this={fileInput}
      type="file"
      accept=".csv,text/csv"
      style="display:none"
      onchange={handleFileInput}
    />
  {:else if step === 'map'}
    <div style="display:flex;flex-direction:column;gap:12px">
      <div class="fp-row">
        <span class="fp-badge blue">{fileName}</span>
        <span class="fp-sublabel">{tp('csvImport.rowsDetected', csvRows.length)}</span>
        <button class="fp-btn ghost xs" style="margin-left:auto" onclick={() => (step = 'upload')}>
          {t('csvImport.changeFile')}
        </button>
      </div>

      <div class="fp-codeblock" style="max-height:280px;overflow:auto;margin:0">
        <div
          class="fp-mapping-row"
          style="font-size:11px;color:var(--gray-9);position:sticky;top:0;background:var(--color-panel-solid)"
        >
          <span>{t('csvImport.csvColumn')}</span>
          <span></span>
          <span>{t('csvImport.tableColumn')}</span>
        </div>
        {#each mapping as item (item.csvCol)}
          <div class="fp-mapping-row">
            <span
              style="font-family:'JetBrains Mono',Consolas,monospace;font-size:12px;overflow:hidden;text-overflow:ellipsis"
              title={item.csvCol}>{item.csvCol}</span
            >
            <span class="fp-mapping-arrow"><Icon name="arrow-right" size={12} /></span>
            <span style="display:flex;align-items:center;gap:8px;min-width:0">
              <select
                class="fp-select sm"
                value={item.tableCol ?? '__skip__'}
                onchange={(event) => setMapping(item.csvCol, event.currentTarget.value)}
              >
                <option value="__skip__">{t('common.skip')}</option>
                {#each columns as column (column.column_name)}
                  <option value={column.column_name}>{column.column_name}</option>
                {/each}
              </select>
              <span class="fp-sublabel" style="white-space:nowrap">{typeOf(item.tableCol)}</span>
            </span>
          </div>
        {/each}
      </div>

      {#if previewRows.length > 0}
        <div class="fp-field">
          <span class="fp-label">{tp('csvImport.previewTitle', previewRows.length)}</span>
          <div class="fp-codeblock" style="max-height:160px;overflow:auto;margin:0">
            <table style="width:100%;border-collapse:collapse;font-size:11px">
              <thead>
                <tr style="border-bottom:1px solid var(--gray-a4)">
                  {#each csvHeaders as header (header)}
                    <th
                      style="padding:3px 6px;text-align:left;color:var(--gray-9);font-weight:500;white-space:nowrap"
                    >
                      {header}
                    </th>
                  {/each}
                </tr>
              </thead>
              <tbody>
                {#each previewRows as row, rowIndex (rowIndex)}
                  <tr style="border-bottom:1px solid var(--gray-a2)">
                    {#each row as cell, cellIndex (cellIndex)}
                      <td
                        style="padding:3px 6px;max-width:120px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap"
                      >
                        {cell}
                      </td>
                    {/each}
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        </div>
      {/if}

      <div class="fp-row" style="flex-wrap:wrap;gap:10px">
        <span class="fp-sublabel">{t('csvImport.batchSize')}</span>
        <select
          class="fp-select sm"
          style="width:auto"
          value={String(batchSize)}
          onchange={(event) => (batchSize = parseInt(event.currentTarget.value, 10))}
        >
          {#each [10, 50, 100, 250, 500] as size (size)}
            <option value={String(size)}>{t('csvImport.rowsPerTransaction', { count: size })}</option>
          {/each}
        </select>
        <span class="fp-sublabel" style="margin-left:auto">
          {tp('csvImport.statementsWillRun', generateInserts.length)}
        </span>
      </div>
    </div>
  {:else if step === 'importing'}
    <div
      style="display:flex;flex-direction:column;align-items:center;gap:12px;padding:36px 0;color:var(--gray-11)"
    >
      <span class="fp-spinner" style="width:20px;height:20px"></span>
      <span>{t('csvImport.importing')}</span>
      <div
        style="width:60%;height:6px;border-radius:999px;background:var(--gray-a3);overflow:hidden"
        role="progressbar"
        aria-valuenow={progress}
        aria-valuemin="0"
        aria-valuemax="100"
      >
        <div
          style={`height:100%;width:${progress}%;background:var(--accent-9);transition:width 0.15s`}
        ></div>
      </div>
      <span class="fp-sublabel">{progress}%</span>
    </div>
  {:else if result}
    <div style="display:flex;flex-direction:column;gap:12px;padding:4px 0">
      <div class="fp-callout" class:green={result.ok} class:amber={!result.ok}>
        <Icon name={result.ok ? 'check' : 'alert'} size={14} />
        <span>
          {result.ok
            ? tp('csvImport.successInserted', result.inserted)
            : t('csvImport.partialInserted', {
                rows: tp('common.rows', result.inserted),
                failed: result.errors.length,
              })}
        </span>
      </div>
      {#if result.errors.length > 0}
        <div class="fp-codeblock" style="max-height:200px;overflow:auto;margin:0">
          <div class="fp-label" style="margin-bottom:6px;color:var(--red-11)">
            {t('csvImport.errors')}
          </div>
          {#each result.errors as message, index (index)}
            <div style="font-size:12px;color:var(--red-11)">{message}</div>
          {/each}
        </div>
      {/if}
    </div>
  {/if}

  {#snippet footer()}
    <button class="fp-btn ghost" disabled={loading} onclick={() => onOpenChange(false)}>
      {step === 'done' ? t('common.close') : t('common.cancel')}
    </button>
    {#if step === 'map'}
      <button class="fp-btn solid" disabled={loading} onclick={startImport}>
        {tp('csvImport.importButton', generateInserts.length)}
      </button>
    {/if}
  {/snippet}
</Dialog>
