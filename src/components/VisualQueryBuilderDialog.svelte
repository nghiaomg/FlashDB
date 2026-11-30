<script lang="ts">
  import { untrack } from 'svelte';
  import Dialog from './ui/Dialog.svelte';
  import { t } from '@/lib/i18n';
  import type { SqlDialect } from '@/lib/dialect';
  import {
    compileVisualQuery,
    type VqbColumn,
    type VqbJoin,
    type VqbJoinType,
    type VqbOrder,
    type VqbPredicate,
    type VqbSpec,
    type VqbTable,
  } from '@/lib/visualQueryBuilder';

  interface Props {
    open: boolean;
    dialect?: SqlDialect;
    tables?: VqbTable[];
    onInsertQuery?: (sql: string) => void;
    onClose: () => void;
  }

  let { open, dialect, tables = [], onInsertQuery, onClose }: Props = $props();

  const initialTables = untrack(() =>
    tables.length > 0
      ? tables
      : [
          { id: 't1', name: 'users', alias: 'u' },
          { id: 't2', name: 'orders', alias: 'o' },
        ]
  );

  let nodes = $state<VqbTable[]>(initialTables);
  let joins = $state<VqbJoin[]>([
    { type: 'LEFT', leftTableId: initialTables[0]?.id ?? '', leftColumn: 'id', rightTableId: initialTables[1]?.id ?? '', rightColumn: 'user_id' },
  ]);
  let selected = $state<VqbColumn[]>([
    { tableId: initialTables[0]?.id ?? '', column: 'id' },
  ]);
  let predicates = $state<VqbPredicate[]>([]);
  let orderBy = $state<VqbOrder[]>([]);
  let limit = $state(100);

  let spec = $derived<VqbSpec>({
    tables: nodes,
    joins,
    selected,
    predicates,
    groupBy: [],
    orderBy,
    limit,
  });

  let sql = $derived(
    compileVisualQuery(spec, {
      id: dialect?.id ?? 'postgres',
      quoteIdent: dialect?.quoteIdent,
      stringLiteral: dialect?.stringLiteral,
    })
  );

  function addPredicate(): void {
    predicates = [...predicates, { tableId: nodes[0]?.id ?? '', column: '', operator: '=', value: '' }];
  }

  function addOrder(): void {
    orderBy = [...orderBy, { tableId: nodes[0]?.id ?? '', column: '', direction: 'ASC' }];
  }

  function copy(): void {
    const clipboard = navigator.clipboard;
    if (clipboard) void clipboard.writeText(sql).catch(() => {});
  }

  function insert(): void {
    if (sql) onInsertQuery?.(sql);
  }
</script>

<Dialog
  {open}
  {onClose}
  title={t('workspaceTools.title')}
  description={t('workspaceTools.description')}
  width={860}
>
  <div class="m57-grid">
    <div class="m57-pane">
      <span class="m57-label">tables</span>
      {#each nodes as node, index (node.id)}
        <div class="m57-row">
          <input class="fp-input sm" aria-label="name" bind:value={node.name} />
          <input class="fp-input sm" aria-label="alias" bind:value={node.alias} />
          <button type="button" title="-" aria-label="-" onclick={() => (nodes = nodes.filter((_, i) => i !== index))}>-</button>
        </div>
      {/each}
      <span class="m57-label">joins</span>
      {#each joins as join, index (index)}
        <div class="m57-row">
          <select class="fp-input sm" bind:value={join.type}>
            {#each ['INNER', 'LEFT', 'RIGHT', 'FULL'] as option (option)}
              <option value={option}>{option}</option>
            {/each}
          </select>
          <input class="fp-input sm" aria-label="left" bind:value={join.leftColumn} />
          <input class="fp-input sm" aria-label="right" bind:value={join.rightColumn} />
          <button type="button" title="-" aria-label="-" onclick={() => (joins = joins.filter((_, i) => i !== index))}>-</button>
        </div>
      {/each}
      <button type="button" onclick={() => (joins = [...joins, { type: 'INNER' as VqbJoinType, leftTableId: nodes[0]?.id ?? '', leftColumn: '', rightTableId: nodes[1]?.id ?? '', rightColumn: '' }])}>+</button>
      <span class="m57-label">where</span>
      {#each predicates as predicate, index (index)}
        <div class="m57-row">
          <input class="fp-input sm" aria-label="column" bind:value={predicate.column} />
          <select class="fp-input sm" bind:value={predicate.operator}>
            {#each ['=', '!=', '>', '<', '>=', '<=', 'LIKE', 'IN'] as option (option)}
              <option value={option}>{option}</option>
            {/each}
          </select>
          <input class="fp-input sm" aria-label="value" bind:value={predicate.value} />
          <button type="button" title="-" aria-label="-" onclick={() => (predicates = predicates.filter((_, i) => i !== index))}>-</button>
        </div>
      {/each}
      <button type="button" onclick={addPredicate}>+</button>
      <span class="m57-label">order by</span>
      {#each orderBy as order, index (index)}
        <div class="m57-row">
          <input class="fp-input sm" aria-label="column" bind:value={order.column} />
          <select class="fp-input sm" bind:value={order.direction}>
            <option value="ASC">ASC</option>
            <option value="DESC">DESC</option>
          </select>
          <button type="button" title="-" aria-label="-" onclick={() => (orderBy = orderBy.filter((_, i) => i !== index))}>-</button>
        </div>
      {/each}
      <button type="button" onclick={addOrder}>+</button>
      <div class="m57-row">
        <label for="m57-limit">limit</label>
        <input id="m57-limit" class="fp-input sm" type="number" bind:value={limit} />
      </div>
    </div>
    <div class="m57-pane">
      <label for="m57-preview">sql</label>
      <pre id="m57-preview" class="m57-preview">{sql}</pre>
      <div class="m57-actions">
        <button type="button" onclick={copy}>{t('query.copyToClipboard')}</button>
        <button type="button" onclick={insert}>insert</button>
      </div>
    </div>
  </div>
</Dialog>

<style>
  .m57-grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 10px;
  }
  .m57-pane {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }
  .m57-pane .m57-label {
    font-size: 10px;
    color: var(--gray-11);
    margin-top: 6px;
  }
  .m57-row {
    display: flex;
    align-items: center;
    gap: 4px;
  }
  .m57-row > * {
    min-width: 0;
  }
  .m57-preview {
    max-height: 420px;
    overflow: auto;
    padding: 8px;
    border: 1px solid var(--gray-7);
    background: var(--gray-1);
    font-size: 11px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .m57-actions {
    display: flex;
    justify-content: flex-end;
    gap: 6px;
    margin-top: 8px;
  }
  .m57-pane button {
    padding: 2px 8px;
    border: 1px solid var(--gray-7);
    border-radius: 3px;
    background: var(--gray-2);
    color: var(--gray-12);
    cursor: pointer;
  }
</style>
