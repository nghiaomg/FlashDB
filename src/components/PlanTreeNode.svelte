<script lang="ts">
  import { t } from '@/lib/i18n';
  import { formatNumber } from '@/lib/format';
  import { analyzePlan } from '@/lib/planAnalyzer';
  import Icon from './Icon.svelte';
  import PlanTreeNode from './PlanTreeNode.svelte';
  import type { AnalyzedNode } from '@/types';

  let {
    node,
    selected,
    onselect,
  }: {
    node: AnalyzedNode;
    selected: AnalyzedNode | null;
    onselect: (node: AnalyzedNode) => void;
  } = $props();

  let isSelected = $derived(selected === node);
  let analysis = $derived(analyzePlan(node));
  let metrics = $derived(analysis.metrics[0] ?? null);

  function copyStatement(statement: string): void {
    const clipboard = navigator.clipboard;
    if (clipboard) void clipboard.writeText(statement).catch(() => {});
  }

  function barColor(severity: string): string {
    if (severity === 'critical') return 'var(--red-9)';
    if (severity === 'warn') return 'var(--amber-9)';
    return 'var(--accent-9)';
  }
</script>

<div class="fp-plan-node-wrap">
  <div
    class="fp-plan-node"
    data-severity={node.severity}
    data-selected={isSelected}
    role="button"
    tabindex="0"
    onclick={() => onselect(node)}
    onkeydown={(event) => {
      if (event.key === 'Enter') onselect(node);
    }}
  >
    <div class="fp-plan-node-head">
      <span class="fp-plan-node-type">{node['Node Type']}</span>
      {#if metrics && metrics.severity !== 'normal'}
        <span class="m37-tag" data-severity={metrics.severity}>{metrics.severity}</span>
      {/if}
      {#if metrics && metrics.rowSkewFactor >= 3}
        <span class="m37-tag skew">{metrics.rowSkewFactor.toFixed(1)}×</span>
      {/if}
      {#if node.isBottleneck}
        <span class="fp-plan-badge" style="margin-left:auto">{t('plan.bottleneck')}</span>
      {/if}
    </div>
    {#if node['Relation Name']}
      <span class="fp-plan-node-rel">{t('plan.onRelation', { relation: node['Relation Name'] })}</span>
    {/if}
    <div class="fp-plan-cost">
      <div class="fp-plan-cost-row">
        <span>{t('plan.selfCost')}</span>
        <b>{node.selfCost.toFixed(2)} ({node.percent.toFixed(1)}%)</b>
      </div>
      <div class="fp-plan-bar">
        <span
          style={`width:${Math.max(0, Math.min(100, node.percent))}%;background:${
            node.severity === 'danger'
              ? 'var(--red-9)'
              : node.severity === 'warning'
                ? 'var(--amber-9)'
                : 'var(--accent-9)'
          }`}
        ></span>
      </div>
      {#if metrics}
        <div class="fp-plan-cost-row">
          <span>{t('common.milliseconds', { count: Math.round(metrics.exclusiveTimeMs) })}</span>
          <b>{metrics.timeSharePct.toFixed(1)}%</b>
        </div>
        <div class="m37-waterfall">
          <span
            style={`width:${metrics.timeSharePct.toFixed(1)}%;background:${barColor(metrics.severity)}`}
          ></span>
        </div>
      {/if}
      <div class="fp-plan-cost-row">
        <span>{t('plan.totalCost')}</span>
        <b>{(node['Total Cost'] ?? 0).toFixed(2)}</b>
      </div>
      <div class="fp-plan-cost-row">
        <span>{t('plan.planRows')}</span>
        <b>{formatNumber(node['Plan Rows'] ?? 0)}{metrics ? ` / ${formatNumber(metrics.actualRows)}` : ''}</b>
      </div>
    </div>
  </div>

  {#if analysis.indexes.length > 0}
    <div class="m37-indexes">
      {#each analysis.indexes as suggestion (suggestion.statement)}
        <div class="m37-index-row">
          <code>{suggestion.statement}</code>
          <button
            type="button"
            title={suggestion.statement}
            aria-label={suggestion.statement}
            onclick={() => copyStatement(suggestion.statement)}
          >
            <Icon name="copy" size={12} />
          </button>
        </div>
      {/each}
    </div>
  {/if}

  {#if node.Plans && node.Plans.length > 0}
    <div class="fp-plan-children">
      {#each node.Plans as child (child)}
        <PlanTreeNode node={child} {selected} {onselect} />
      {/each}
    </div>
  {/if}
</div>

<style>
  .m37-tag {
    margin-left: 6px;
    padding: 1px 5px;
    border: 1px solid var(--amber-9);
    border-radius: 3px;
    color: var(--amber-11);
    font-size: 9px;
    text-transform: uppercase;
  }
  .m37-tag[data-severity='critical'] {
    border-color: var(--red-9);
    color: var(--red-11);
  }
  .m37-tag.skew {
    border-color: var(--accent-9);
    color: var(--accent-11);
  }
  .m37-waterfall {
    height: 4px;
    margin: 2px 0 6px;
    background: var(--gray-2);
    border-radius: 2px;
    overflow: hidden;
  }
  .m37-waterfall > span {
    display: block;
    height: 100%;
  }
  .m37-indexes {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 4px 0 6px 12px;
  }
  .m37-index-row {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .m37-index-row code {
    flex: 1;
    font-size: 10px;
    color: var(--gray-11);
    overflow-wrap: anywhere;
  }
  .m37-index-row button {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 20px;
    height: 20px;
    padding: 0;
    border: 1px solid var(--gray-7);
    border-radius: 3px;
    background: var(--gray-2);
    color: var(--gray-11);
    cursor: pointer;
  }
</style>
