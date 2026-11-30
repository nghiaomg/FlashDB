<script lang="ts">
  import { untrack } from 'svelte';
  import Dialog from './ui/Dialog.svelte';
  import { t } from '@/lib/i18n';
  import type { SqlDialect } from '@/lib/dialect';
  import {
    diffQueryTexts,
    exportSchemaToDbml,
    exportSchemaToMermaid,
    exportSchemaToPlantUml,
    filterSnippets,
    renderSnippetTemplate,
    type ErRelationDef,
    type ErTableDef,
    type QuerySnippet,
  } from '@/lib/snippetErExport';

  interface Props {
    open: boolean;
    dialect?: SqlDialect;
    initialBeforeSql?: string;
    initialAfterSql?: string;
    tables?: ErTableDef[];
    relations?: ErRelationDef[];
    onInsertQuery?: (sql: string) => void;
    onClose: () => void;
  }

  let {
    open,
    dialect,
    initialBeforeSql = '',
    initialAfterSql = '',
    tables = [],
    relations = [],
    onInsertQuery,
    onClose,
  }: Props = $props();

  const samples: QuerySnippet[] = [
    { id: '1', title: 'top rows', dialect: 'postgres', tags: ['report'], body: 'SELECT * FROM {{table}} LIMIT {{limit}};' },
    { id: '2', title: 'count', dialect: 'postgres', tags: ['report'], body: 'SELECT COUNT(*) FROM {{table}};' },
  ];

  type Tab = 'snippets' | 'diff' | 'er';
  type Format = 'mermaid' | 'dbml' | 'plantuml';

  let tab = $state<Tab>('snippets');
  let format = $state<Format>('mermaid');
  let search = $state('');
  let vars = $state<Record<string, string>>({ table: 'users', limit: '10' });
  let beforeSql = $state(untrack(() => initialBeforeSql));
  let afterSql = $state(untrack(() => initialAfterSql));

  let visible = $derived(filterSnippets(samples, search, dialect?.id));
  let rendered = $derived(
    visible.length > 0 ? renderSnippetTemplate(visible[0].body, vars) : ''
  );
  let diff = $derived(diffQueryTexts(beforeSql, afterSql));
  let diagram = $derived.by(() => {
    if (format === 'dbml') return exportSchemaToDbml(tables, relations);
    if (format === 'plantuml') return exportSchemaToPlantUml(tables, relations);
    return exportSchemaToMermaid(tables, relations);
  });

  function copy(text: string): void {
    const clipboard = navigator.clipboard;
    if (clipboard) void clipboard.writeText(text).catch(() => {});
  }

  function insert(text: string): void {
    if (text.trim()) onInsertQuery?.(text);
  }
</script>

<Dialog
  {open}
  {onClose}
  title={t('workspaceTools.title')}
  description={t('workspaceTools.description')}
  width={820}
>
  <div class="m54-tabs">
    {#each ['snippets', 'diff', 'er'] as option (option)}
      <button type="button" class:active={tab === option} onclick={() => (tab = option as Tab)}>
        {option}
      </button>
    {/each}
  </div>

  {#if tab === 'snippets'}
    <div class="m54-field">
      <label for="m54-search">search</label>
      <input id="m54-search" class="fp-input sm" bind:value={search} />
    </div>
    <div class="m54-list">
      {#each visible as snippet (snippet.id)}
        <button type="button" class="m54-item" onclick={() => insert(renderSnippetTemplate(snippet.body, vars))}>
          {snippet.title}
        </button>
      {/each}
    </div>
    <div class="m54-grid">
      {#each Object.keys(vars) as name (name)}
        <div class="m54-field">
          <label for={'m54-var-' + name}>{name}</label>
          <input id={'m54-var-' + name} class="fp-input sm" bind:value={vars[name]} />
        </div>
      {/each}
    </div>
    <pre class="m54-preview">{rendered}</pre>
    <div class="m54-actions">
      <button type="button" onclick={() => copy(rendered)}>{t('query.copyToClipboard')}</button>
      <button type="button" onclick={() => insert(rendered)}>insert</button>
    </div>
  {:else if tab === 'diff'}
    <div class="m54-grid">
      <div class="m54-field">
        <label for="m54-before">before</label>
        <textarea id="m54-before" class="fp-input sm" rows="6" bind:value={beforeSql}></textarea>
      </div>
      <div class="m54-field">
        <label for="m54-after">after</label>
        <textarea id="m54-after" class="fp-input sm" rows="6" bind:value={afterSql}></textarea>
      </div>
    </div>
    <div class="m54-summary">
      <span>+{diff.addedCount}</span><span>-{diff.removedCount}</span>
    </div>
    <div class="m54-diff">
      {#each diff.lines as line, index (index)}
        <div class="m54-line" data-kind={line.kind}>
          <span>{line.oldLineNo ?? ''}</span><span>{line.newLineNo ?? ''}</span><code>{line.line}</code>
        </div>
      {/each}
    </div>
  {:else}
    <div class="m54-tabs">
      {#each ['mermaid', 'dbml', 'plantuml'] as option (option)}
        <button type="button" class:active={format === option} onclick={() => (format = option as Format)}>
          {option}
        </button>
      {/each}
    </div>
    <pre class="m54-preview">{diagram}</pre>
    <div class="m54-actions">
      <button type="button" onclick={() => copy(diagram)}>{t('query.copyToClipboard')}</button>
    </div>
  {/if}
</Dialog>

<style>
  .m54-tabs {
    display: flex;
    gap: 6px;
    margin-bottom: 8px;
  }
  .m54-tabs button.active {
    border-color: var(--accent-9);
    color: var(--accent-11);
  }
  .m54-field {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin-bottom: 8px;
  }
  .m54-field label {
    font-size: 10px;
    color: var(--gray-11);
  }
  .m54-grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 8px;
  }
  .m54-list {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    margin-bottom: 8px;
  }
  .m54-item,
  .m54-actions button,
  .m54-tabs button {
    padding: 2px 8px;
    border: 1px solid var(--gray-7);
    border-radius: 3px;
    background: var(--gray-2);
    color: var(--gray-12);
    cursor: pointer;
  }
  .m54-preview {
    max-height: 200px;
    overflow: auto;
    padding: 8px;
    border: 1px solid var(--gray-7);
    background: var(--gray-1);
    font-size: 11px;
  }
  .m54-summary {
    display: flex;
    gap: 10px;
    font-size: 11px;
    color: var(--gray-11);
  }
  .m54-diff {
    display: flex;
    flex-direction: column;
    gap: 2px;
    max-height: 240px;
    overflow: auto;
  }
  .m54-line {
    display: grid;
    grid-template-columns: 32px 32px 1fr;
    gap: 6px;
    font-size: 11px;
    padding: 1px 4px;
  }
  .m54-line[data-kind='add'] {
    background: var(--green-9);
    color: var(--gray-1);
  }
  .m54-line[data-kind='remove'] {
    background: var(--red-9);
    color: var(--gray-1);
  }
  .m54-actions {
    display: flex;
    justify-content: flex-end;
    gap: 6px;
    margin-top: 8px;
  }
</style>
