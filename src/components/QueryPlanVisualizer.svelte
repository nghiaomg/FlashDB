<script lang="ts">
  import PlanTreeNode from './PlanTreeNode.svelte';
  import { t } from '@/lib/i18n';
  import type { AnalyzedNode, PlanNode } from '@/types';

  let { plan }: { plan: unknown } = $props();

  function analyze(
    node: PlanNode,
    totalCost: number,
    tracker: { max: number; node: AnalyzedNode | null }
  ): AnalyzedNode {
    const children = node.Plans ?? [];
    const childrenTotal = children.reduce((sum, child) => sum + (child['Total Cost'] ?? 0), 0);
    let selfCost = (node['Total Cost'] ?? 0) - childrenTotal;
    if (selfCost < 0 || Number.isNaN(selfCost)) selfCost = 0;
    const percent = totalCost > 0 ? (selfCost / totalCost) * 100 : 0;

    const nodeType = String(node['Node Type'] ?? '').toLowerCase();
    let severity: AnalyzedNode['severity'] = 'normal';
    if (percent >= 30) severity = 'danger';
    else if (percent >= 10 || nodeType.includes('seq scan') || nodeType.includes('nested loop')) {
      severity = 'warning';
    }

    const analyzed: AnalyzedNode = {
      ...node,
      selfCost,
      percent,
      isBottleneck: false,
      severity,
      Plans: undefined,
    };

    if (node.Plans) {
      analyzed.Plans = node.Plans.map((child) => analyze(child, totalCost, tracker));
    }

    if (selfCost > tracker.max) {
      tracker.max = selfCost;
      tracker.node = analyzed;
    }
    return analyzed;
  }

  let rootNode = $derived.by<PlanNode | null>(() => {
    if (!plan) return null;
    const planObject = Array.isArray(plan) ? plan[0] : plan;
    if (!planObject || typeof planObject !== 'object') return null;
    const candidate = (planObject as Record<string, unknown>).Plan ?? planObject;
    return candidate && typeof candidate === 'object' ? (candidate as PlanNode) : null;
  });

  let analyzedRoot = $derived.by<AnalyzedNode | null>(() => {
    if (!rootNode) return null;
    const tracker: { max: number; node: AnalyzedNode | null } = { max: -1, node: null };
    const analyzed = analyze(rootNode, rootNode['Total Cost'] ?? 0, tracker);
    if (tracker.node) {
      tracker.node.isBottleneck = true;
      tracker.node.severity = 'danger';
    }
    return analyzed;
  });

  let selected = $state<AnalyzedNode | null>(null);

  $effect(() => {
    selected = analyzedRoot;
  });

  let details = $derived.by(() => {
    if (!selected) return [] as [string, unknown][];
    return Object.entries(selected).filter(
      ([key]) =>
        key !== 'Plans' &&
        key !== 'selfCost' &&
        key !== 'percent' &&
        key !== 'isBottleneck' &&
        key !== 'severity'
    );
  });

  function renderValue(value: unknown): string {
    if (Array.isArray(value)) return value.join(', ');
    if (value !== null && typeof value === 'object') return JSON.stringify(value);
    return String(value);
  }
</script>

{#if !analyzedRoot}
  <div style="padding:12px">
    <span class="fp-muted">{t('plan.noData')}</span>
  </div>
{:else}
  <div class="fp-plan">
    <div class="fp-plan-canvas">
      <div class="fp-plan-tree">
        <PlanTreeNode node={analyzedRoot} {selected} onselect={(node) => (selected = node)} />
      </div>
    </div>

    <div class="fp-plan-details">
      <div class="fp-plan-details-head">{t('plan.nodeDetails')}</div>
      <div class="fp-plan-details-body">
        {#if selected}
          <div style="margin-bottom:10px">
            <div style="font-size:13px;font-weight:600;color:var(--gray-12)">
              {selected['Node Type']}
            </div>
            {#if selected['Relation Name']}
              <div class="fp-sublabel" style="margin-top:2px">
                {t('plan.table')} <code>{selected['Relation Name']}</code>
              </div>
            {/if}
          </div>
          <table class="fp-plan-props">
            <tbody>
              <tr>
                <td style="font-weight:600;color:var(--gray-12)">{t('plan.selfCost')}</td>
                <td>
                  <b>{selected.selfCost.toFixed(2)}</b>
                  <span class="fp-sublabel" style="margin-left:6px">
                    {t('plan.percentOfTotal', { percent: selected.percent.toFixed(1) })}
                  </span>
                </td>
              </tr>
              {#each details as [key, value] (key)}
                <tr>
                  <td>{key}</td>
                  <td>
                    {#if key.includes('Cond') || key.includes('Filter') || key === 'Index Cond'}
                      <code style="color:var(--accent-11)">{renderValue(value)}</code>
                    {:else}
                      {renderValue(value)}
                    {/if}
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        {:else}
          <span class="fp-muted">{t('plan.selectNode')}</span>
        {/if}
      </div>
    </div>
  </div>
{/if}
