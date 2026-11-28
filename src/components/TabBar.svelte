<script lang="ts">
  import Icon from './Icon.svelte';
  import Tip from './ui/Tip.svelte';
  import { t } from '@/lib/i18n';
  import type { Tab } from '@/types';
  import {
    duplicateTab,
    isPinned,
    reopenLastClosedTab,
    reorderTabs,
    togglePinTab,
  } from '@/stores/tabs.svelte';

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
  let renameInput = $state<HTMLInputElement | undefined>();
  let draggingId = $state<string | null>(null);
  let dropTargetId = $state<string | null>(null);
  let tabBarEl = $state<HTMLDivElement | null>(null);

  $effect(() => {
    if (editingId !== null) renameInput?.focus();
  });

  $effect(() => {
    void activeId;
    void tabs.length;
    if (!activeId || !tabBarEl) return;
    const target = Array.from(tabBarEl.children).find(
      (child) => (child as HTMLElement).dataset.tabId === activeId
    );
    target?.scrollIntoView({ behavior: 'smooth', block: 'nearest', inline: 'nearest' });
  });

  function handleShortcut(event: KeyboardEvent) {
    if (!(event.ctrlKey || event.metaKey) || event.altKey) return;
    const node = event.target as HTMLElement | null;
    if (
      node &&
      (node.tagName === 'INPUT' || node.tagName === 'TEXTAREA' || node.isContentEditable)
    ) {
      return;
    }
    const key = event.key.toLowerCase();
    if (event.shiftKey && key === 't') {
      event.preventDefault();
      reopenLastClosedTab();
      return;
    }
    if (event.shiftKey) return;
    if (key === 't') {
      event.preventDefault();
      onAddQuery();
      return;
    }
    if (key === 'w' && activeId && !isPinned(activeId)) {
      event.preventDefault();
      onClose(activeId);
    }
  }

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

<svelte:window onkeydown={handleShortcut} />

<div class="fp-tabs" bind:this={tabBarEl} style="scroll-behavior:smooth">
  {#each tabs as tab (tab.id)}
    <div
      class="fp-tab"
      data-tab-id={tab.id}
      data-active={tab.id === activeId}
      data-pinned={isPinned(tab.id)}
      data-drop-target={dropTargetId === tab.id}
      data-dragging={draggingId === tab.id}
      style={dropTargetId === tab.id
        ? 'box-shadow:none;border-left:2px solid var(--accent-9);'
        : 'box-shadow:none'}
      draggable="true"
      role="tab"
      tabindex="0"
      aria-selected={tab.id === activeId}
      onclick={() => onSelect(tab.id)}
      onkeydown={(event) => {
        if (event.key === 'Enter' || event.key === ' ') onSelect(tab.id);
      }}
      onauxclick={(event) => {
        if (event.button === 1 && !isPinned(tab.id)) {
          event.preventDefault();
          onClose(tab.id);
        }
      }}
      ondragstart={(event) => {
        draggingId = tab.id;
        event.dataTransfer?.setData('text/plain', tab.id);
      }}
      ondragover={(event) => {
        event.preventDefault();
        if (draggingId && draggingId !== tab.id) dropTargetId = tab.id;
      }}
      ondragleave={() => {
        if (dropTargetId === tab.id) dropTargetId = null;
      }}
      ondrop={(event) => {
        event.preventDefault();
        const from = event.dataTransfer?.getData('text/plain') || draggingId;
        if (from) reorderTabs(from, tab.id);
        draggingId = null;
        dropTargetId = null;
      }}
      ondragend={() => {
        draggingId = null;
        dropTargetId = null;
      }}
    >
      {#if editingId === tab.id}
        <input
          class="fp-input"
          style="width:120px;height:22px;font-size:12px;padding:0 4px"
          bind:this={renameInput}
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
          role="button"
          tabindex="0"
          ondblclick={(event) => {
            event.stopPropagation();
            beginRename(tab);
          }}
          onkeydown={(event) => {
            if (event.key === 'Enter' || event.key === 'F2') {
              event.stopPropagation();
              event.preventDefault();
              beginRename(tab);
            }
          }}
        >
          {tab.title}
        </span>
      {/if}
      {#if !isPinned(tab.id)}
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
      {/if}
      <button
        class="fp-tab-action"
        aria-label={tab.title}
        title={tab.title}
        onclick={(event) => {
          event.stopPropagation();
          togglePinTab(tab.id);
        }}
      >
        <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M9 3h6l-1 6 4 4v2H6v-2l4-4-1-6ZM12 15v6" />
        </svg>
      </button>
      <button
        class="fp-tab-action"
        aria-label={t('table.copy')}
        title={t('table.copy')}
        onclick={(event) => {
          event.stopPropagation();
          duplicateTab(tab.id);
        }}
      >
        <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M9 9h11v11H9zM5 15H4V4h11v1" />
        </svg>
      </button>
    </div>
  {/each}
  <Tip text={t('titlebar.restore')}>
    <button
      class="fp-icon-btn sm fp-tab-add"
      onclick={() => reopenLastClosedTab()}
      aria-label={t('titlebar.restore')}
    >
      <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="M3 12a9 9 0 1 0 3-6.7M3 4v5h5M12 8v4l3 2" />
      </svg>
    </button>
  </Tip>
  <Tip text={t('tabs.newQuery')}>
    <button class="fp-icon-btn sm fp-tab-add" onclick={onAddQuery} aria-label={t('tabs.newQuery')}>
      <Icon name="plus" size={13} />
    </button>
  </Tip>
</div>
