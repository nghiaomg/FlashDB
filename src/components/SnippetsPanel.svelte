<script lang="ts">
  import Icon from './Icon.svelte';
  import Tip from './ui/Tip.svelte';
  import { folderLabel, localizeSnippet, t } from '@/lib/i18n';
  import type { Snippet } from '@/types';

  let {
    snippets,
    onInsert,
    onSaveCurrent,
    onEdit,
    onDelete,
    currentSql,
  }: {
    snippets: Snippet[];
    onInsert: (sql: string) => void;
    onSaveCurrent?: (sql: string) => void;
    onEdit?: (snippet: Snippet) => void;
    onDelete: (id: string) => void;
    currentSql?: string;
  } = $props();

  let filter = $state('');
  let collapsed = $state<Record<string, boolean>>({});

  let localized = $derived(snippets.map(localizeSnippet));

  let grouped = $derived.by(() => {
    const query = filter.trim().toLowerCase();
    const matches = (snippet: Snippet) =>
      !query ||
      snippet.name.toLowerCase().includes(query) ||
      snippet.sql.toLowerCase().includes(query) ||
      (snippet.description?.toLowerCase().includes(query) ?? false) ||
      (snippet.tags?.some((tag) => tag.toLowerCase().includes(query)) ?? false);
    const out: Record<string, Snippet[]> = {};
    for (const snippet of localized.filter(matches)) {
      const folder = snippet.folder || 'general';
      (out[folder] ??= []).push(snippet);
    }
    return out;
  });

  let folders = $derived(Object.keys(grouped));
</script>

<div style="display:flex;flex-direction:column;height:100%;min-height:0">
  <div class="fp-snippets-head" style="border-bottom:1px solid var(--gray-a4)">
    <span style="display:flex;align-items:center;gap:7px;flex:1;min-width:0">
      <Icon name="bookmark" size={13} color="var(--gray-10)" />
      <span class="fp-sidebar-heading" style="text-transform:none;font-size:12.5px">
        {t('snippets.title')}
      </span>
    </span>
    {#if onSaveCurrent && currentSql?.trim()}
      <Tip text={t('snippets.saveCurrent')}>
        <button
          class="fp-icon-btn sm"
          onclick={() => {
            if (currentSql) onSaveCurrent(currentSql);
          }}
          aria-label={t('snippets.saveCurrent')}
        >
          <Icon name="plus" size={13} />
        </button>
      </Tip>
    {/if}
  </div>

  <div style="padding:8px 10px 6px">
    <div class="fp-explorer-search" style="flex:none">
      <span class="fp-search-icon"><Icon name="search" size={13} /></span>
      <input class="fp-input sm" placeholder={t('snippets.searchPlaceholder')} bind:value={filter} />
    </div>
  </div>

  <div class="fp-snippets-list">
    {#if folders.length === 0}
      <div class="fp-sublabel" style="padding:10px 8px;line-height:1.5">
        {filter.trim() ? t('snippets.noMatches') : t('snippets.empty')}
      </div>
    {/if}

    {#each folders as folder (folder)}
      <div>
        <div
          class="fp-conn-group-head"
          role="button"
          tabindex="0"
          onclick={() => (collapsed[folder] = !collapsed[folder])}
          onkeydown={(event) => {
            if (event.key === 'Enter' || event.key === ' ') collapsed[folder] = !collapsed[folder];
          }}
        >
          <Icon name={collapsed[folder] ? 'chevron-right' : 'chevron-down'} size={12} />
          <span>{folderLabel(folder)}</span>
          <span class="fp-badge" style="margin-left:auto">{(grouped[folder] ?? []).length}</span>
        </div>

        {#if !collapsed[folder]}
          {#each grouped[folder] ?? [] as snippet (snippet.id)}
            <div class="fp-snippet-row">
              <Icon name="code" size={13} color="var(--gray-9)" />
              <div
                class="fp-snippet-main"
                role="button"
                tabindex="0"
                onclick={() => onInsert(snippet.sql)}
                onkeydown={(event) => {
                  if (event.key === 'Enter') onInsert(snippet.sql);
                }}
                title={snippet.description || snippet.name}
              >
                <span class="fp-snippet-name">{snippet.name}</span>
                {#if snippet.description}
                  <span class="fp-snippet-desc">{snippet.description}</span>
                {/if}
              </div>
              <div class="fp-snippet-actions">
                {#if onEdit}
                  <Tip text={t('snippets.editTooltip')}>
                    <button class="fp-icon-btn sm" onclick={() => onEdit(snippet)}>
                      <Icon name="edit" size={12} />
                    </button>
                  </Tip>
                {/if}
                <Tip text={t('snippets.deleteTooltip')}>
                  <button class="fp-icon-btn sm danger" onclick={() => onDelete(snippet.id)}>
                    <Icon name="trash" size={12} />
                  </button>
                </Tip>
              </div>
            </div>
          {/each}
        {/if}
      </div>
    {/each}
  </div>
</div>
