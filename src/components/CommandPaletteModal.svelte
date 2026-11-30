<script lang="ts">
  import { untrack } from 'svelte';
  import Icon from './Icon.svelte';
  import { t } from '@/lib/i18n';
  import { searchPaletteItems, type PaletteAction } from '@/lib/workspaceState';

  let {
    open = false,
    items = [],
    onClose,
    onRun,
  }: {
    open?: boolean;
    items?: PaletteAction[];
    onClose: () => void;
    onRun?: (action: PaletteAction) => void;
  } = $props();

  let query = $state(untrack(() => ''));
  let selected = $state(0);
  let inputRef = $state<HTMLInputElement | null>(null);

  let results = $derived(searchPaletteItems(query, items, 20));

  function show(): void {
    open = true;
    query = '';
    selected = 0;
    queueMicrotask(() => inputRef?.focus());
  }

  function dismiss(): void {
    open = false;
    onClose();
  }

  function accept(action: PaletteAction | undefined): void {
    if (!action) return;
    onRun?.(action);
    open = false;
    onClose();
  }

  function onWindowKeydown(event: KeyboardEvent): void {
    const mod = event.metaKey || event.ctrlKey;
    if (mod && event.key.toLowerCase() === 'k') {
      event.preventDefault();
      if (open) dismiss();
      else show();
      return;
    }
    if (!open) return;
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      selected = results.length === 0 ? 0 : (selected + 1) % results.length;
    } else if (event.key === 'ArrowUp') {
      event.preventDefault();
      selected = results.length === 0 ? 0 : (selected - 1 + results.length) % results.length;
    } else if (event.key === 'Enter') {
      event.preventDefault();
      accept(results[selected]);
    } else if (event.key === 'Escape') {
      event.preventDefault();
      dismiss();
    }
  }
</script>

<svelte:window onkeydown={onWindowKeydown} />

{#if open}
  <div class="fp-dialog-overlay" role="presentation" onclick={(event) => event.target === event.currentTarget && dismiss()}>
    <div class="fp-dialog" style="max-width:640px;align-self:flex-start;margin-top:12vh" role="dialog" aria-modal="true" aria-label={t('common.searchPlaceholder')}>
      <div style="display:flex;align-items:center;gap:8px;padding:8px 10px;border-bottom:1px solid var(--gray-a5)">
        <Icon name="search" size={14} />
        <input
          class="fp-input"
          style="flex:1;border:0;background:transparent;outline:none"
          placeholder={t('common.searchPlaceholder')}
          bind:this={inputRef}
          bind:value={query}
          oninput={() => (selected = 0)}
        />
        <span class="fp-result-meta">esc</span>
      </div>
      <div style="max-height:360px;overflow:auto;padding:4px">
        {#each results as item, index (item.id)}
          <button
            type="button"
            style="display:flex;align-items:center;gap:8px;width:100%;text-align:left;border:0;border-radius:4px;background:{index ===
            selected
              ? 'var(--accent-a3)'
              : 'transparent'};color:var(--gray-12);padding:7px 8px;font:inherit;cursor:pointer"
            onmousedown={(event) => event.preventDefault()}
            onclick={() => accept(item)}
          >
            <span class="fp-badge">{item.kind}</span>
            <span style="flex:1">{item.label}</span>
            {#if item.shortcut}<span class="fp-result-meta">{item.shortcut}</span>{/if}
          </button>
        {/each}
        {#if results.length === 0}
          <div class="fp-result-meta" style="padding:10px">{t('common.noItems')}</div>
        {/if}
      </div>
    </div>
  </div>
{/if}
