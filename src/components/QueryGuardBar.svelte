<script lang="ts">
  import { t } from '@/lib/i18n';
  import type { SqlDialect } from '@/lib/dialect';
  import {
    bindQueryParams,
    extractQueryParams,
    formatSql,
    inspectQuerySafety,
  } from '@/lib/queryGuard';

  interface Props {
    sql: string;
    dialect?: SqlDialect;
    isProduction?: boolean;
    onFormat?: (formattedSql: string) => void;
    onExecute?: (boundSql: string) => void;
  }

  let {
    sql,
    dialect,
    isProduction = false,
    onFormat,
    onExecute,
  }: Props = $props();

  let values = $state<Record<string, string>>({});
  let confirmed = $state(false);

  let params = $derived(extractQueryParams(sql));

  $effect(() => {
    for (const name of params) {
      if (!(name in values)) values[name] = '';
    }
  });

  let bound = $derived.by(() => {
    try {
      return bindQueryParams(sql, values, dialect);
    } catch {
      return '';
    }
  });

  let report = $derived(inspectQuerySafety(bound, Boolean(isProduction)));

  function format(): void {
    const formatted = formatSql(sql, dialect);
    if (formatted) onFormat?.(formatted);
  }

  function execute(): void {
    if (!bound || report.requiresConfirmation && !confirmed) return;
    onExecute?.(bound);
    confirmed = false;
  }
</script>

<div class="m45-guard">
  {#if params.length > 0}
    <div class="m45-params">
      {#each params as name (name)}
        <label class="m45-param">
          <span>{name}</span>
          <input class="fp-input sm" bind:value={values[name]} />
        </label>
      {/each}
    </div>
  {/if}

  <div class="m45-actions">
    {#if report.requiresConfirmation}
      <span class="m45-risk" data-risk={report.riskLevel}>{report.riskLevel}</span>
      {#if !confirmed}
        <button type="button" onclick={() => (confirmed = true)}>confirm</button>
      {/if}
      {#each report.reasons as reason (reason)}
        <span class="m45-reason">{reason}</span>
      {/each}
    {/if}
    <button type="button" onclick={format}>{t('query.format')}</button>
    <button
      type="button"
      disabled={!bound || (report.requiresConfirmation && !confirmed)}
      onclick={execute}
    >{t('query.run')}</button>
  </div>
</div>

<style>
  .m45-guard {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 6px 8px;
    border: 1px solid var(--gray-7);
    border-radius: 4px;
    background: var(--gray-1);
  }
  .m45-params {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .m45-param {
    display: flex;
    align-items: center;
    gap: 4px;
    font-size: 11px;
    color: var(--gray-11);
  }
  .m45-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }
  .m45-actions button {
    padding: 2px 8px;
    border: 1px solid var(--gray-7);
    border-radius: 4px;
    background: var(--gray-2);
    color: var(--gray-12);
    cursor: pointer;
  }
  .m45-risk {
    padding: 1px 5px;
    border: 1px solid var(--amber-9);
    border-radius: 3px;
    color: var(--amber-11);
    font-size: 10px;
  }
  .m45-risk[data-risk='critical'] {
    border-color: var(--red-9);
    color: var(--red-11);
  }
  .m45-reason {
    font-size: 10px;
    color: var(--gray-11);
  }
</style>
