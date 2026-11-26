<script lang="ts">
  import Icon from './Icon.svelte';
  import Tip from './ui/Tip.svelte';
  import { t } from '@/lib/i18n';
  import type { Tab } from '@/types';

  let {
    tabs,
    activeId,
    onSelect,
    onClose,
    onAddQuery,
    onRename,
  }: {
    tabs: Tab[];
    activeId: string | null;
    onSelect: (id: string) => void;
    onClose: (id: string) => void;
    onAddQuery: () => void;
    onRename: (id: string, title: string) => void;
  } = $props();

  let editingId = $state<string | null>(null);
  let draft = $state('');

  function beginRename(tab: Tab) {
    editingId = tab.id;
    draft = tab.title;
  }

  function commitRename(tab: Tab) {
    const trimmed = draft.trim();
    if (trimmed) onRename(tab.id, trimmed);
    editingId = null;
  }
</script>

<div class="fp-tabs">
  {#each tabs as tab (tab.id)}
    <div
      class="fp-tab"
      data-active={tab.id === activeId}
      role="tab"
      tabindex="0"
      aria-selected={tab.id === activeId}
      onclick={() => onSelect(tab.id)}
      onkeydown={(event) => {
        if (event.key === 'Enter' || event.key === ' ') onSelect(tab.id);
      }}
    >
      {#if editingId === tab.id}
        <input
          class="fp-input"
          style="width:120px;height:22px;font-size:12px;padding:0 4px"
          autofocus
          bind:value={draft}
          onblur={() => commitRename(tab)}
          onkeydown={(event) => {
            if (event.key === 'Enter') commitRename(tab);
            if (event.key === 'Escape') editingId = null;
          }}
          onclick={(event) => event.stopPropagation()}
        />
      {:else}
        <span
          class="fp-tab-title"
          title={t('tabs.renameHint')}
          ondblclick={(event) => {
            event.stopPropagation();
            beginRename(tab);
          }}
        >
          {tab.title}
        </span>
      {/if}
      <button
        class="fp-tab-close"
        aria-label={t('tabs.closeTab')}
        onclick={(event) => {
          event.stopPropagation();
          onClose(tab.id);
        }}
      >
        <Icon name="x" size={11} />
      </button>
    </div>
  {/each}
  <Tip text={t('tabs.newQuery')}>
    <button class="fp-icon-btn sm fp-tab-add" onclick={onAddQuery} aria-label={t('tabs.newQuery')}>
      <Icon name="plus" size={13} />
    </button>
  </Tip>
</div>
