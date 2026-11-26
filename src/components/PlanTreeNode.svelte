<script lang="ts">
  import { t } from '@/lib/i18n';
  import { formatNumber } from '@/lib/format';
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
                ? 'var(--orange-9)'
                : 'var(--accent-9)'
          }`}
        ></span>
      </div>
      <div class="fp-plan-cost-row">
        <span>{t('plan.totalCost')}</span>
        <b>{(node['Total Cost'] ?? 0).toFixed(2)}</b>
      </div>
      <div class="fp-plan-cost-row">
        <span>{t('plan.planRows')}</span>
        <b>{formatNumber(node['Plan Rows'] ?? 0)}</b>
      </div>
    </div>
  </div>

  {#if node.Plans && node.Plans.length > 0}
    <div class="fp-plan-children">
      {#each node.Plans as child (child)}
        <svelte:self node={child} {selected} {onselect} />
      {/each}
    </div>
  {/if}
</div>
