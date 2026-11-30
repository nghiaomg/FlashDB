<script lang="ts">
  import { analyzeMongoExplain, buildCreateMongoIndexCommand } from '@/lib/mongoCompass';

  interface Props {
    rawExplain: unknown;
    collection?: string;
  }

  let { rawExplain, collection = '' }: Props = $props();

  let analysis = $derived.by(() => {
    try {
      return analyzeMongoExplain(rawExplain);
    } catch {
      return null;
    }
  });

  let indexCommand = $derived.by(() => {
    try {
      return buildCreateMongoIndexCommand(collection || 'collection', {}, { wildcard: true });
    } catch {
      return '';
    }
  });

  function copy(text: string): void {
    const clipboard = navigator.clipboard;
    if (clipboard) void clipboard.writeText(text).catch(() => {});
  }

  function stageWidth(index: number, total: number): number {
    if (total <= 1) return 100;
    return Math.max(8, Math.round(100 - (index / Math.max(1, total - 1)) * 70));
  }
</script>

<div class="m48-explain">
  {#if !analysis}
    <div class="m48-empty">null</div>
  {:else}
    <div class="m48-metrics">
      <span>ms {analysis.executionTimeMillis}</span>
      <span>nReturned {analysis.nReturned}</span>
      <span>totalDocsExamined {analysis.totalDocsExamined}</span>
      <span>totalKeysExamined {analysis.totalKeysExamined}</span>
      <span>scanRatio</span><span>{analysis.scanRatio.toFixed(2)}×</span>
    </div>
    {#if analysis.isCollectionScan || analysis.scanRatio > 10}
      <div class="m48-alert">COLLSCAN</div>
    {/if}
    <div class="m48-stages">
      {#each analysis.stages as stage, index (stage + index)}
        <div class="m48-stage">
          <span class="m48-stage-name">{stage}</span>
          <div class="m48-bar"><span style={`width:${stageWidth(index, analysis.stages.length)}%`}></span></div>
        </div>
      {/each}
    </div>
    {#if indexCommand}
      <div class="m48-index">
        <code>{indexCommand}</code>
        <button type="button" onclick={() => copy(indexCommand)}>copy</button>
      </div>
    {/if}
  {/if}
</div>

<style>
  .m48-explain {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px;
    border: 1px solid var(--gray-7);
    background: var(--color-panel);
  }
  .m48-metrics {
    display: flex;
    flex-wrap: wrap;
    gap: 10px;
    font-size: 11px;
    color: var(--gray-11);
  }
  .m48-alert {
    padding: 2px 6px;
    border: 1px solid var(--amber-9);
    border-radius: 3px;
    color: var(--amber-11);
    font-size: 10px;
  }
  .m48-stages {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .m48-stage {
    display: grid;
    grid-template-columns: 110px 1fr;
    align-items: center;
    gap: 8px;
    font-size: 11px;
    color: var(--gray-12);
  }
  .m48-bar {
    height: 6px;
    background: var(--gray-2);
  }
  .m48-bar > span {
    display: block;
    height: 100%;
    background: var(--accent-9);
  }
  .m48-index {
    display: flex;
    align-items: flex-start;
    gap: 6px;
  }
  .m48-index code {
    flex: 1;
    font-size: 10px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    color: var(--gray-11);
  }
  .m48-index button {
    border: 1px solid var(--gray-7);
    border-radius: 3px;
    background: var(--gray-2);
    color: var(--gray-12);
    cursor: pointer;
  }
  .m48-empty {
    font-size: 11px;
    color: var(--gray-11);
  }
</style>
