<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { bridge } from '@/lib/bridge';
  import {
    buildPgMaintenanceSql,
    buildPgTableHealthQuery,
    parsePgTableHealth,
    type PgMaintenanceOperation,
    type PgTableHealth,
  } from '@/lib/pgAdminSuite';

  interface Props {
    connectionId: string;
    schema?: string;
  }

  let { connectionId, schema }: Props = $props();

  let rows = $state<PgTableHealth[]>([]);
  let loading = $state(false);
  let message = $state('');

  async function load(): Promise<void> {
    loading = true;
    message = '';
    try {
      const result = await bridge.query.run(
        untrack(() => connectionId),
        buildPgTableHealthQuery(untrack(() => schema))
      );
      if (result.ok) rows = parsePgTableHealth(result.rows);
      else message = result.error ?? '';
    } catch (error) {
      message = error instanceof Error ? error.message : String(error);
    } finally {
      loading = false;
    }
  }

  onMount(() => {
    void load();
  });

  async function maintain(row: PgTableHealth, operation: PgMaintenanceOperation): Promise<void> {
    message = '';
    try {
      const sql = buildPgMaintenanceSql(row.schema, row.table, operation);
      const result = await bridge.query.run(connectionId, sql);
      message = result.ok ? '0' : result.error ?? '';
      if (result.ok) await load();
    } catch (error) {
      message = error instanceof Error ? error.message : String(error);
    }
  }

  function bytesLabel(bytes: number): string {
    return `${Math.round(bytes / 1024)} KB`;
  }
</script>

<div class="m48-health">
  <div class="m48-toolbar">
    <button type="button" disabled={loading} onclick={() => void load()}>refresh</button>
    {#if loading}<span>…</span>{/if}
  </div>
  {#if message}<div class="m48-error">{message}</div>{/if}

  {#each rows as row (`${row.schema}.${row.table}`)}
    <div class="m48-row" data-bloat={row.needsVacuum ? 'warn' : 'ok'}>
      <div class="m48-head">
        <span class="m48-name">{row.schema}.{row.table}</span>
        <span class="m48-bloat">{row.bloatPct.toFixed(1)}%</span>
        <span class="m48-size">{row.totalMb.toFixed(2)}</span><span class="m48-size">mb</span><span class="m48-size">{bytesLabel(row.totalBytes)}</span>
      </div>
      <div class="m48-split" title={`table ${row.tableMb.toFixed(2)} MB · index ${row.indexMb.toFixed(2)} MB`}>
        <span class="m48-table" style={`width:${Math.max(0, 100 - row.indexPct)}%`}></span><span
          class="m48-index"
          style={`width:${Math.max(0, Math.min(100, row.indexPct))}%`}
        ></span>
      </div>
      <div class="m48-actions">
        <button type="button" onclick={() => void maintain(row, 'vacuum')}>vacuum</button>
        <button type="button" onclick={() => void maintain(row, 'vacuum_analyze')}>vacuum analyze</button>
        <button type="button" onclick={() => void maintain(row, 'reindex')}>reindex</button>
      </div>
    </div>
  {/each}
</div>

<style>
  .m48-health {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px;
    background: var(--color-panel);
  }
  .m48-toolbar {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .m48-row {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 6px;
    border: 1px solid var(--gray-7);
  }
  .m48-row[data-bloat='warn'] {
    border-color: var(--amber-9);
  }
  .m48-head {
    display: flex;
    gap: 8px;
    align-items: center;
    font-size: 11px;
    color: var(--gray-12);
  }
  .m48-name {
    flex: 1;
    overflow-wrap: anywhere;
  }
  .m48-bloat {
    color: var(--amber-11);
    font-variant-numeric: tabular-nums;
  }
  .m48-size {
    color: var(--gray-11);
    font-variant-numeric: tabular-nums;
  }
  .m48-split {
    display: flex;
    height: 6px;
    background: var(--gray-2);
  }
  .m48-table {
    background: var(--accent-9);
  }
  .m48-index {
    background: var(--blue-8);
  }
  .m48-actions {
    display: flex;
    gap: 6px;
  }
  .m48-health button {
    padding: 2px 8px;
    border: 1px solid var(--gray-7);
    border-radius: 3px;
    background: var(--gray-2);
    color: var(--gray-12);
    cursor: pointer;
  }
  .m48-error {
    font-size: 10px;
    color: var(--red-11);
  }
</style>
