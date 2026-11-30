<script lang="ts">
  import { untrack } from 'svelte';
  import Dialog from './ui/Dialog.svelte';
  import Icon from './Icon.svelte';
  import Tip from './ui/Tip.svelte';
  import { bridge } from '@/lib/bridge';
  import { t } from '@/lib/i18n';
  import { profileDataset, type DatasetProfile } from '@/lib/dataProfiler';
  import {
    compareBenchmarks,
    summarizeLatencySamples,
    type BenchmarkSummary,
  } from '@/lib/queryBenchmark';

  let {
    open = false,
    connectionId = '',
    columns = [],
    rows = [],
    initialSql = 'SELECT 1',
    onClose,
  }: {
    open?: boolean;
    connectionId?: string;
    columns?: string[];
    rows?: Record<string, unknown>[];
    initialSql?: string;
    onClose: () => void;
  } = $props();

  type Tab = 'profile' | 'benchmark';
  const TABS: Tab[] = ['profile', 'benchmark'];

  let activeTab = $state<Tab>('profile');
  let profile = $state<DatasetProfile>({ rowCount: 0, columnCount: 0, columns: [] });
  let sql = $state(untrack(() => initialSql));
  let warmup = $state(3);
  let iterations = $state(10);
  let baseline = $state<BenchmarkSummary | null>(null);
  let candidate = $state<BenchmarkSummary | null>(null);
  let comparison = $state<ReturnType<typeof compareBenchmarks> | null>(null);
  let error = $state('');
  let running = $state(false);

  $effect(() => {
    if (!open) return;
    profile = profileDataset(columns.length > 0 ? columns : Object.keys(rows[0] ?? {}), rows);
  });

  async function measure(): Promise<BenchmarkSummary> {
    const samples: number[] = [];
    for (let i = 0; i < warmup + iterations; i++) {
      const started = performance.now();
      const res = await bridge.query.run(connectionId, sql);
      const elapsed = performance.now() - started;
      if (!res.ok) throw new Error(res.error || 'query failed');
      if (i >= warmup) samples.push(elapsed);
    }
    return summarizeLatencySamples(samples);
  }

  async function runBaseline(): Promise<void> {
    running = true;
    error = '';
    try {
      baseline = await measure();
      comparison = null;
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    } finally {
      running = false;
    }
  }

  async function runCandidate(): Promise<void> {
    running = true;
    error = '';
    try {
      candidate = await measure();
      comparison = baseline ? compareBenchmarks(baseline, candidate) : null;
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    } finally {
      running = false;
    }
  }
</script>

<Dialog {open} {onClose} title={t('common.name')} width={880}>
  <div style="display:flex;flex-direction:column;gap:10px">
    <div style="display:flex;gap:4px;border-bottom:1px solid var(--gray-a5);padding-bottom:6px">
      {#each TABS as tab (tab)}
        <button
          class="fp-btn sm"
          class:soft={activeTab !== tab}
          class:solid={activeTab === tab}
          onclick={() => (activeTab = tab)}
        >
          <span style="text-transform:uppercase">{tab}</span>
        </button>
      {/each}
    </div>
    {#if error}<div class="fp-error">{error}</div>{/if}

    {#if activeTab === 'profile'}
      <div class="fp-result-meta">rows {profile.rowCount} | columns {profile.columnCount}</div>
      {#each profile.columns as column (column.column)}
        <div style="border-bottom:1px solid var(--gray-a4);padding:6px 0;display:flex;flex-direction:column;gap:4px">
          <div style="display:flex;gap:8px;align-items:center">
            <span style="font-weight:600">{column.column}</span>
            <span class="fp-badge">{column.inferredType}</span>
            {#each column.anomalies as anomaly (anomaly)}
              <span class="fp-badge blue">{anomaly}</span>
            {/each}
          </div>
          <div class="fp-result-meta">
            null {column.nullPct}% | distinct {column.cardinalityPct}% | min {column.min ?? 'null'} |
            avg {column.mean ?? 'null'} | p95 {column.p95 ?? 'null'} | max {column.max ?? 'null'}
          </div>
          <div class="fp-result-meta">
            {#each column.topValues as item (item.value)}
              <span>{item.value} {item.count} ({item.pct}%) | </span>
            {/each}
          </div>
        </div>
      {/each}
    {:else}
      <div style="display:flex;gap:6px;flex-wrap:wrap;align-items:center">
        <input class="fp-input sm" style="flex:1" bind:value={sql} />
        <input class="fp-input sm" type="number" min="0" max="50" bind:value={warmup} />
        <input class="fp-input sm" type="number" min="1" max="50" bind:value={iterations} />
        <button class="fp-btn sm soft" onclick={runBaseline} disabled={running || !connectionId}>baseline</button>
        <button class="fp-btn sm solid" onclick={runCandidate} disabled={running || !connectionId}>candidate</button>
        {#if running}<span class="fp-spinner"></span>{/if}
      </div>
      <div style="display:flex;gap:10px;flex-wrap:wrap">
        <div class="fp-result-meta">baseline p50 {baseline?.p50Ms ?? 0} ms | p95 {baseline?.p95Ms ?? 0} ms | qps {baseline?.qps ?? 0}</div>
        <div class="fp-result-meta">candidate p50 {candidate?.p50Ms ?? 0} ms | p95 {candidate?.p95Ms ?? 0} ms | qps {candidate?.qps ?? 0}</div>
      </div>
      {#if comparison}
        <div class="fp-result-meta">
          p50 {comparison.p50DeltaPct}% | p95 {comparison.p95DeltaPct}% | x {comparison.speedupFactor} | {comparison.verdict}
        </div>
      {/if}
      <Tip text={t('common.refresh')}>
        <button class="fp-icon-btn sm" onclick={runBaseline} aria-label={t('common.refresh')}>
          <Icon name="refresh" size={12} />
        </button>
      </Tip>
    {/if}
  </div>
</Dialog>
