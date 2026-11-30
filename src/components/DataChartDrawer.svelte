<script lang="ts">
  import { t } from '@/lib/i18n';
  import Icon from './Icon.svelte';
  import {
    aggregateChartSeries,
    computeCartesianPoints,
    computePieSlices,
    escapeChartXml,
    inferChartAxes,
    renderStandaloneChartSvg,
    type Aggregation,
    type ChartKind,
  } from '@/lib/chartBuilder';

  let {
    open = false,
    columns = [],
    rows = [],
    title = '',
    onClose,
  }: {
    open?: boolean;
    columns?: string[];
    rows?: Record<string, unknown>[];
    title?: string;
    onClose: () => void;
  } = $props();

  const KINDS: ChartKind[] = ['bar', 'line', 'area', 'pie', 'scatter', 'kpi'];
  const AGGS: Aggregation[] = ['sum', 'avg', 'count', 'min', 'max'];
  const WIDTH = 620;
  const HEIGHT = 320;

  let kind = $state<ChartKind>('bar');
  let xColumn = $state('');
  let yColumn = $state('');
  let agg = $state<Aggregation>('sum');
  let initialized = $state(false);

  $effect(() => {
    if (!open || initialized) return;
    const axes = inferChartAxes(columns, rows);
    kind = axes.recommendedType;
    xColumn = axes.xColumn ?? columns[0] ?? '';
    yColumn = axes.yColumns[0] ?? columns.find((name) => name !== xColumn) ?? '';
    initialized = true;
  });

  $effect(() => {
    if (!open) initialized = false;
  });

  let series = $derived(
    xColumn && yColumn
      ? aggregateChartSeries(rows, { xColumn, yColumn, agg, limit: 12 })
      : { labels: [], values: [], min: 0, max: 0, total: 0 }
  );
  let points = $derived(computeCartesianPoints(series.values, WIDTH, HEIGHT));
  let slices = $derived(computePieSlices(series.labels, series.values, WIDTH / 2, HEIGHT / 2, 120));

  function svg(): string {
    return renderStandaloneChartSvg({
      kind,
      labels: series.labels,
      values: series.values,
      width: WIDTH,
      height: HEIGHT,
      title: title || t('data.importExport'),
    });
  }

  function downloadSvg(): void {
    const blob = new Blob([svg()], { type: 'image/svg+xml;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const anchor = document.createElement('a');
    anchor.href = url;
    anchor.download = `${title || 'chart'}.svg`;
    anchor.click();
    URL.revokeObjectURL(url);
  }

  function downloadCsv(): void {
    const lines = [
      `${xColumn || 'x'},${yColumn || 'y'}`,
      ...series.labels.map((label, index) => `${escapeChartXml(label)},${series.values[index]}`),
    ];
    const blob = new Blob([lines.join('\n')], { type: 'text/csv;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const anchor = document.createElement('a');
    anchor.href = url;
    anchor.download = `${title || 'chart'}.csv`;
    anchor.click();
    URL.revokeObjectURL(url);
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
    class="fp-chart-overlay"
    role="presentation"
    style="position:fixed;inset:0;z-index:84;display:flex;justify-content:flex-end;background:rgba(0,0,0,0.45)"
    onclick={(event) => {
      if (event.target === event.currentTarget) onClose();
    }}
  >
    <div
      class="fp-chart-drawer"
      role="dialog"
      aria-modal="true"
      aria-label={title || t('data.importExport')}
      style="width:min(820px,100vw);height:100%;display:flex;flex-direction:column;background:var(--color-panel-solid,var(--gray-1));border-left:1px solid var(--gray-a5)"
    >
      <div style="display:flex;align-items:center;gap:8px;padding:10px 14px;border-bottom:1px solid var(--gray-a5)">
        <span style="flex:1;font-weight:600">{title || t('data.importExport')}</span>
        <button class="fp-icon-btn sm" onclick={onClose} aria-label={t('common.close')}>
          <Icon name="x" size={13} />
        </button>
      </div>

      <div style="display:flex;flex-wrap:wrap;gap:6px;padding:10px 14px;border-bottom:1px solid var(--gray-a4)">
        {#each KINDS as item (item)}
          <button
            type="button"
            class="fp-btn ghost sm"
            data-active={kind === item}
            aria-pressed={kind === item}
            onclick={() => (kind = item)}
            style="text-transform:uppercase"
          >
            {item}
          </button>
        {/each}
      </div>

      <div style="display:flex;flex-wrap:wrap;gap:8px;padding:10px 14px;border-bottom:1px solid var(--gray-a4)">
        <select class="fp-select sm" bind:value={xColumn} aria-label={t('common.name')}>
          {#each columns as name (name)}
            <option value={name}>{name}</option>
          {/each}
        </select>
        <select class="fp-select sm" bind:value={yColumn} aria-label={t('common.sql')}>
          {#each columns as name (name)}
            <option value={name}>{name}</option>
          {/each}
        </select>
        <select class="fp-select sm" bind:value={agg} aria-label={t('data.importExport')}>
          {#each AGGS as item (item)}
            <option value={item}>{item.toUpperCase()}</option>
          {/each}
        </select>
        <button type="button" class="fp-btn soft sm" onclick={downloadSvg} style="text-transform:uppercase">svg</button>
        <button type="button" class="fp-btn soft sm" onclick={downloadCsv} style="text-transform:uppercase">csv</button>
      </div>

      <div style="flex:1;min-height:0;overflow:auto;padding:14px">
        <div style="width:100%;max-width:{WIDTH}px;margin:0 auto;border:1px solid var(--gray-a5);border-radius:6px;background:var(--color-panel-solid,var(--gray-1))">
          {#if kind === 'kpi'}
            <div style="display:flex;flex-wrap:wrap;gap:10px;padding:16px">
              {#each series.values as value, index (index)}
                <div style="flex:1;min-width:110px;padding:14px;border:1px solid var(--accent-a8);border-radius:5px">
                  <div style="font-size:22px;font-weight:600">{value}</div>
                  <div class="fp-sublabel">{series.labels[index] ?? ''}</div>
                </div>
              {/each}
            </div>
          {:else if kind === 'pie'}
            <svg viewBox={`0 0 ${WIDTH} ${HEIGHT}`} width="100%" role="img" aria-label={title || 'pie'}>
              {#each slices as slice, index (index)}
                <path
                  d={slice.pathData}
                  fill="var(--accent-9)"
                  fill-opacity={0.45 + (index % 5) * 0.1}
                  stroke="var(--gray-1)"
                >
                  <title>{slice.label} {slice.pct.toFixed(1)}%</title>
                </path>
              {/each}
            </svg>
          {:else}
            <svg viewBox={`0 0 ${WIDTH} ${HEIGHT}`} width="100%" role="img" aria-label={title || kind}>
              {#if kind === 'line' || kind === 'area'}
                {#if kind === 'area' && points.length > 0}
                  <polygon
                    points={`${points[0].x + points[0].width / 2},${HEIGHT - 24} ${points
                      .map((point) => `${point.x + point.width / 2},${point.y + point.height / 2}`)
                      .join(' ')} ${points[points.length - 1].x + points[points.length - 1].width / 2},${HEIGHT - 24}`}
                    fill="var(--accent-9)"
                    fill-opacity="0.18"
                  />
                {/if}
                <polyline
                  points={points.map((point) => `${point.x + point.width / 2},${point.y + point.height / 2}`).join(' ')}
                  fill="none"
                  stroke="var(--accent-9)"
                  stroke-width="2"
                />
              {/if}
              {#each points as point, index (index)}
                {#if kind === 'bar'}
                  <rect
                    x={point.x}
                    y={point.y}
                    width={point.width}
                    height={point.height}
                    fill="var(--accent-9)"
                    fill-opacity="0.8"
                  >
                    <title>{series.labels[index] ?? ''} {point.value}</title>
                  </rect>
                {:else}
                  <circle
                    cx={point.x + point.width / 2}
                    cy={point.y + point.height / 2}
                    r={kind === 'scatter' ? 4 : 3}
                    fill="var(--accent-9)"
                  >
                    <title>{series.labels[index] ?? ''} {point.value}</title>
                  </circle>
                {/if}
              {/each}
            </svg>
          {/if}
        </div>
      </div>
    </div>
  </div>
{/if}
