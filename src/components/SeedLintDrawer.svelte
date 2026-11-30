<script lang="ts">
  import Dialog from './ui/Dialog.svelte';
  import { bridge } from '@/lib/bridge';
  import { t, tp } from '@/lib/i18n';
  import type { SqlDialect } from '@/lib/dialect';
  import type { BatchResult } from '@/types';
  import {
    generateRelationalSeedData,
    seedDataToJson,
    topologicalSortTables,
    type SeedTableSpec,
  } from '@/lib/realisticSeeder';
  import {
    lintSchemaAndQueries,
    summarizeLintFindings,
    type LintTableSpec,
  } from '@/lib/schemaLinter';

  type WorkspaceTab = 'seed' | 'lint';

  let {
    open = false,
    connectionId = '',
    tables = [],
    sampleSql = '',
    onClose,
  }: {
    open: boolean;
    connectionId?: string;
    dialect?: SqlDialect;
    tables?: SeedTableSpec[];
    sampleSql?: string;
    onClose: () => void;
  } = $props();

  const SEED_LABEL = 'seed'.toUpperCase();
  const LINT_LABEL = 'lint'.toUpperCase();
  const FIX_LABEL = 'fix'.toUpperCase();
  const FK_LABEL = 'fk'.toUpperCase();

  function asSeedTables(value: SeedTableSpec[]): SeedTableSpec[] {
    return value.map((table) => ({ ...table, columns: table.columns.map((column) => ({ ...column })) }));
  }

  function asLintTables(value: SeedTableSpec[]): LintTableSpec[] {
    return value.map((table) => ({
      name: table.name,
      columns: table.columns.map((column) => ({
        name: column.name,
        dataType: column.kind ?? 'text',
        isPrimaryKey: column.isPrimaryKey,
      })),
      foreignKeys: (table.foreignKeys ?? []).map((fk) => ({
        column: fk.column,
        refTable: fk.refTable,
        refColumn: fk.refColumn,
      })),
      indexes: [],
    }));
  }

  let active = $state<WorkspaceTab>('seed');
  let rowCount = $state(10);
  let seedValue = $state(42);
  let sqlText = $state('');
  let lintSqlText = $state('');
  let result = $state<BatchResult | null>(null);
  let copied = $state('');
  let busy = $state(false);

  $effect(() => {
    if (!open) return;
    sqlText = sampleSql;
    lintSqlText = sampleSql;
  });

  let seedTables = $derived(asSeedTables(tables));
  let order = $derived(topologicalSortTables(seedTables));
  let generated = $derived.by(() => {
    try {
      return generateRelationalSeedData(seedTables, rowCount, seedValue);
    } catch {
      return null;
    }
  });
  let queries = $derived(
    lintSqlText
      .split(';')
      .map((part) => part.trim())
      .filter(Boolean)
  );
  let findings = $derived.by(() => {
    try {
      return lintSchemaAndQueries({ tables: asLintTables(seedTables), queries });
    } catch {
      return [];
    }
  });
  let summary = $derived(summarizeLintFindings(findings));

  async function execute(statements: string[]): Promise<void> {
    if (!connectionId || statements.length === 0 || busy) return;
    busy = true;
    result = null;
    try {
      result = await bridge.query.runBatch(connectionId, statements);
    } catch (error) {
      result = { ok: false, error: error instanceof Error ? error.message : String(error) };
    } finally {
      busy = false;
    }
  }

  function copyFix(sql: string): void {
    copied = sql;
  }
</script>

<Dialog {open} onClose={onClose} title={t('workspaceTools.title')} width={940}>
  <div class="m62-wrap">
    <div class="fp-tabnav m62-tabs" role="tablist" aria-label={t('workspaceTools.title')}>
      <button
        type="button"
        role="tab"
        aria-selected={active === 'seed'}
        data-active={active === 'seed' ? 'true' : 'false'}
        onclick={() => (active = 'seed')}>{SEED_LABEL}</button
      >
      <button
        type="button"
        role="tab"
        aria-selected={active === 'lint'}
        data-active={active === 'lint' ? 'true' : 'false'}
        onclick={() => (active = 'lint')}>{LINT_LABEL}</button
      >
    </div>

    {#if active === 'seed'}
      <div class="m62-form">
        <div class="fp-field">
          <label for="m62-rows">{t('common.name')}</label>
          <input id="m62-rows" class="fp-input sm" type="number" min="0" bind:value={rowCount} />
        </div>
        <div class="fp-field">
          <label for="m62-seed">SEED</label>
          <input id="m62-seed" class="fp-input sm" type="number" bind:value={seedValue} />
        </div>
      </div>
      <div class="m62-meta">
        <span>{FK_LABEL} {order.order.join(' -> ') || t('common.null')}</span>
        {#if order.hasCycle}<span class="m62-error">WARN</span>{/if}
      </div>
      <div class="m62-preview">
        <div class="m62-head">
          <span>SQL</span>
          <span class="m62-actions">
            <button type="button" class="fp-btn sm ghost" disabled={!generated} onclick={() => copyFix(seedDataToJson(generated ? generated.tables : {}))}>
              JSON
            </button>
            <button
              type="button"
              class="fp-btn sm solid"
              disabled={!generated || generated.insertSql.length === 0 || busy || !connectionId}
              onclick={() => execute(generated ? generated.insertSql : [])}>{t('query.run')}</button
            >
          </span>
        </div>
        <pre class="m62-sql">{generated ? generated.insertSql.join('\n\n') : t('common.noItems')}</pre>
      </div>
      {#if copied}
        <div class="m62-preview">
          <div class="m62-head"><span>JSON</span></div>
          <pre class="m62-sql">{copied}</pre>
        </div>
      {/if}
    {:else}
      <div class="m62-meta">
        <span>INFO {summary.info}</span>
        <span>WARN {summary.warn}</span>
        <span>CRITICAL {summary.critical}</span>
      </div>
      <div class="fp-field">
        <label for="m62-sql">SQL</label>
        <textarea id="m62-sql" class="fp-input m62-textarea" bind:value={lintSqlText}></textarea>
      </div>
      {#if findings.length === 0}
        <div class="m62-note">{t('common.noItems')}</div>
      {:else}
        <div class="m62-scroll">
          <table class="m62-grid">
            <thead>
              <tr><th>{t('common.type')}</th><th>{t('common.name')}</th><th>FIX</th></tr>
            </thead>
            <tbody>
              {#each findings as finding, index (index)}
                <tr>
                  <td data-severity={finding.severity}>{finding.severity}</td>
                  <td>{finding.code} · {finding.target}</td>
                  <td>
                    {#if finding.fixSql}
                      <button type="button" class="fp-btn xs ghost" onclick={() => copyFix(finding.fixSql ?? '')}>
                        {FIX_LABEL}
                      </button>
                    {:else}
                      {t('common.null')}
                    {/if}
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
      {#if copied}
        <div class="m62-preview">
          <div class="m62-head"><span>{FIX_LABEL}</span></div>
          <pre class="m62-sql">{copied}</pre>
        </div>
      {/if}
    {/if}

    {#if result}
      <div class="m62-result">
        {#if result.ok}
          <div class="m62-note">{tp('common.statements', (result.results ?? []).length)}</div>
        {:else}
          <div class="m62-error">{result.error}</div>
        {/if}
      </div>
    {/if}
  </div>
</Dialog>

<style>
  .m62-wrap {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .m62-tabs {
    border-bottom: 1px solid var(--gray-a5);
    gap: 6px;
  }
  .m62-form {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 10px 14px;
  }
  .m62-meta {
    display: flex;
    flex-wrap: wrap;
    gap: 10px;
    font-size: 12px;
    color: var(--gray-11);
  }
  .m62-textarea {
    min-height: 120px;
    font-family: monospace;
    resize: vertical;
  }
  .m62-preview {
    border: 1px solid var(--gray-a5);
    border-radius: 6px;
    background: var(--gray-a2);
    overflow: hidden;
  }
  .m62-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 6px 10px;
    border-bottom: 1px solid var(--gray-a4);
    font-size: 12px;
    color: var(--gray-11);
  }
  .m62-actions {
    display: inline-flex;
    gap: 6px;
  }
  .m62-sql {
    margin: 0;
    padding: 10px;
    font-size: 12px;
    line-height: 1.5;
    white-space: pre-wrap;
    word-break: break-word;
    color: var(--gray-12);
    max-height: 240px;
    overflow: auto;
  }
  .m62-scroll {
    max-height: 260px;
    overflow: auto;
    border: 1px solid var(--gray-a5);
    border-radius: 6px;
  }
  .m62-grid {
    width: 100%;
    border-collapse: collapse;
    font-size: 12px;
  }
  .m62-grid th,
  .m62-grid td {
    text-align: left;
    padding: 6px 8px;
    border-bottom: 1px solid var(--gray-a4);
    white-space: nowrap;
  }
  .m62-grid th {
    position: sticky;
    top: 0;
    background: var(--gray-a2);
    color: var(--gray-11);
    font-weight: 600;
  }
  .m62-grid td[data-severity='CRITICAL'] {
    color: var(--red-11);
  }
  .m62-grid td[data-severity='WARN'] {
    color: var(--amber-11);
  }
  .m62-note {
    font-size: 12px;
    color: var(--gray-11);
  }
  .m62-error {
    font-size: 12px;
    color: var(--red-11, var(--gray-11));
  }
  .m62-result {
    font-size: 12px;
  }
</style>
