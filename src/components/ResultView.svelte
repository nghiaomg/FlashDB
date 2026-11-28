<script lang="ts">
  import Icon from './Icon.svelte';
  import CellText from './CellText.svelte';
  import Menu from './ui/Menu.svelte';
  import Tip from './ui/Tip.svelte';
  import { exportCsv, exportJson, rowsToCsv } from '@/lib/exporters';
  import { computeColumnStats, formatResultsAsMarkdown } from '@/lib/resultStats';
  import { t, tp } from '@/lib/i18n';
  import type { QueryResult } from '@/types';

  let {
    result,
    filenamePrefix,
  }: { result: QueryResult; filenamePrefix?: string } = $props();

  let copied = $state(false);
  let copiedMd = $state(false);
  let selectedColumn = $state<string | null>(null);
  let exportOpen = $state(false);
  let exportX = $state(0);
  let exportY = $state(0);

  let prefix = $derived(filenamePrefix || t('result.defaultFilename'));
  let stats = $derived(
    result.ok && selectedColumn ? computeColumnStats(result.rows, selectedColumn) : null
  );

  function selectColumn(name: string) {
    selectedColumn = selectedColumn === name ? null : name;
  }

  async function copyMarkdown() {
    if (!result.ok) return;
    try {
      await navigator.clipboard.writeText(formatResultsAsMarkdown(result.fields, result.rows));
      copiedMd = true;
      setTimeout(() => (copiedMd = false), 1500);
    } catch {
      copiedMd = false;
      // Clipboard access can be denied; nothing else to do.
    }
  }

  async function copyTsv() {
    if (!result.ok) return;
    try {
      await navigator.clipboard.writeText(rowsToCsv(result.rows, result.fields));
      copied = true;
      setTimeout(() => (copied = false), 1500);
    } catch {
      // Clipboard access can be denied; nothing else to do.
    }
  }

  function openExport(event: MouseEvent) {
    const rect = (event.currentTarget as HTMLElement).getBoundingClientRect();
    exportX = rect.left;
    exportY = rect.bottom + 4;
    exportOpen = true;
  }
</script>

{#if !result.ok}
  <div style="padding:12px">
    <div class="fp-error">{result.error}</div>
  </div>
{:else}
  <div class="fp-result">
    <div class="fp-result-toolbar">
      <span class="fp-result-meta">
        {#if result.command}{result.command.toUpperCase()} · {/if}
        {tp('common.rows', result.rowCount)}
      </span>
      <span class="fp-result-meta">· {t('common.milliseconds', { count: result.elapsedMs })}</span>
      {#if result.fields.length > 0}
        <span class="fp-result-meta">· {tp('common.columns', result.fields.length)}</span>
      {/if}

      <div style="margin-left:auto;display:flex;gap:4px;align-items:center">
        <Tip text={copied ? t('result.copied') : t('result.copyTsv')}>
          <button class="fp-icon-btn sm" onclick={copyTsv} aria-label={t('result.copyTsv')}>
            <Icon name={copied ? 'check' : 'copy'} size={13} />
          </button>
        </Tip>
        <Tip text={copiedMd ? t('result.copied') : t('query.copyToClipboard')}>
          <button
            class="fp-icon-btn sm"
            onclick={copyMarkdown}
            aria-label={t('query.copyToClipboard')}
          >
            <Icon name={copiedMd ? 'check' : 'code'} size={13} />
            <span style="text-transform:uppercase">md</span>
          </button>
        </Tip>
        <button
          class="fp-btn sm soft"
          disabled={result.rows.length === 0}
          onclick={openExport}
          aria-haspopup="menu"
          aria-expanded={exportOpen}
        >
          <Icon name="download" size={12} /> {t('result.export')}
          <Icon name="chevron-down" size={11} />
        </button>
      </div>
    </div>

    {#if result.ok && stats}
      <div class="fp-result-toolbar" style="gap:10px;flex-wrap:wrap">
        <span class="fp-result-meta" style="font-weight:600">{selectedColumn}</span>
        <span class="fp-result-meta">n {stats.total}</span>
        <span class="fp-result-meta">nonNull {stats.nonNull}</span>
        <span class="fp-result-meta">nulls {stats.nulls}</span>
        <span class="fp-result-meta">min {stats.min ?? 'NULL'}</span>
        <span class="fp-result-meta">max {stats.max ?? 'NULL'}</span>
        <span class="fp-result-meta">avg {stats.avg ?? 'NULL'}</span>
        <span class="fp-result-meta">sum {stats.sum ?? 'NULL'}</span>
      </div>
    {/if}

    {#if result.rows.length === 0}
      <div class="fp-result-empty">{t('result.noRows')}</div>
    {:else}
      <div class="fp-result-scroll">
        <table class="fp-result-table">
          <thead>
            <tr>
              {#each result.fields as field (field.name)}
                <th title={field.name}>
                  <button
                    type="button"
                    style="border:0;background:transparent;color:inherit;font:inherit;padding:0;cursor:pointer;text-align:left;width:100%;font-weight:{selectedColumn ===
                    field.name
                      ? '600'
                      : 'inherit'}"
                    onclick={() => selectColumn(field.name)}
                  >
                    {field.name}
                  </button>
                </th>
              {/each}
            </tr>
          </thead>
          <tbody>
            {#each result.rows as row, index (index)}
              <tr>
                {#each result.fields as field (field.name)}
                  <td title={typeof row[field.name] === 'string' ? String(row[field.name]) : undefined}>
                    <CellText value={row[field.name]} />
                  </td>
                {/each}
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}
  </div>
{/if}

<Menu open={exportOpen} x={exportX} y={exportY} onClose={() => (exportOpen = false)}>
  {#if result.ok}
    <button
      class="fp-menu-item"
      onclick={() => {
        exportOpen = false;
        exportCsv(`${prefix}.csv`, result.rows, result.fields);
      }}
    >
      <Icon name="download" size={13} /> {t('result.exportCsv')}
    </button>
    <button
      class="fp-menu-item"
      onclick={() => {
        exportOpen = false;
        exportJson(`${prefix}.json`, result.rows);
      }}
    >
      <Icon name="download" size={13} /> {t('result.exportJson')}
    </button>
  {/if}
</Menu>
