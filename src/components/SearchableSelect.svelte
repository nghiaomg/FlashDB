<script lang="ts">
  import Icon from './Icon.svelte';
  import { t } from '@/lib/i18n';

  interface Option {
    value: string;
    label: string;
  }

  let {
    options,
    value,
    placeholder = '',
    onSelect,
    disabled = false,
    small = false,
  }: {
    options: Option[];
    value: string;
    placeholder?: string;
    onSelect: (value: string) => void;
    disabled?: boolean;
    small?: boolean;
  } = $props();

  let open = $state(false);
  let search = $state('');
  let rootEl: HTMLDivElement | undefined;

  let selectedLabel = $derived(options.find((option) => option.value === value)?.label ?? '');
  let filtered = $derived(
    options.filter((option) => option.label.toLowerCase().includes(search.trim().toLowerCase()))
  );

  function toggle() {
    if (disabled) return;
    open = !open;
    if (open) search = '';
  }

  function choose(option: Option) {
    onSelect(option.value);
    open = false;
  }

  $effect(() => {
    if (!open) return;
    const handlePointer = (event: MouseEvent) => {
      if (rootEl && !rootEl.contains(event.target as Node)) open = false;
    };
    window.addEventListener('mousedown', handlePointer);
    return () => window.removeEventListener('mousedown', handlePointer);
  });
</script>

<div class="fp-searchable" bind:this={rootEl}>
  <button
    type="button"
    class="fp-input fp-select fp-searchable-trigger"
    class:sm={small}
    class:empty={!selectedLabel}
    {disabled}
    onclick={toggle}
    aria-haspopup="listbox"
    aria-expanded={open}
  >
    <span>{selectedLabel || placeholder || t('common.selectPlaceholder')}</span>
    <Icon name="chevron-down" size={12} />
  </button>
  {#if open}
    <div class="fp-select-pop">
      <div class="fp-select-search">
        <Icon name="search" size={12} />
        <input
          class="fp-input sm"
          bind:value={search}
          placeholder={t('common.searchPlaceholder')}
          onkeydown={(event) => {
            if (event.key === 'Escape') open = false;
            if (event.key === 'Enter' && filtered[0]) choose(filtered[0]);
          }}
        />
      </div>
      <div class="fp-select-options" role="listbox">
        {#each filtered as option (option.value)}
          <button
            type="button"
            class="fp-select-option"
            class:selected={option.value === value}
            onclick={() => choose(option)}
            role="option"
            aria-selected={option.value === value}
          >
            <span>{option.label}</span>
            {#if option.value === value}<Icon name="check" size={12} />{/if}
          </button>
        {/each}
        {#if filtered.length === 0}
          <div class="fp-select-empty">{t('common.noItems')}</div>
        {/if}
      </div>
    </div>
  {/if}
</div>

<style>
  .fp-searchable {
    position: relative;
    width: 100%;
  }
  .fp-searchable-trigger {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
    text-align: left;
    cursor: pointer;
  }
  .fp-searchable-trigger.empty {
    color: var(--gray-9);
  }
  .fp-searchable-trigger:disabled {
    cursor: not-allowed;
    opacity: 0.6;
  }
  .fp-select-pop {
    position: absolute;
    z-index: 40;
    top: calc(100% + 4px);
    left: 0;
    right: 0;
    min-width: 200px;
    border: 1px solid var(--gray-a5);
    border-radius: 6px;
    background: var(--color-panel-solid);
    box-shadow: var(--shadow-dialog);
    padding: 6px;
    display: flex;
    flex-direction: column;
    gap: 5px;
  }
  .fp-select-search {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--gray-9);
  }
  .fp-select-options {
    max-height: 220px;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 1px;
  }
  .fp-select-option {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    border: none;
    background: transparent;
    color: var(--gray-12);
    font: inherit;
    font-size: 12.5px;
    text-align: left;
    padding: 5px 7px;
    border-radius: 4px;
    cursor: pointer;
  }
  .fp-select-option:hover {
    background: var(--gray-a3);
  }
  .fp-select-option.selected {
    color: var(--accent-11);
  }
  .fp-select-empty {
    padding: 8px;
    font-size: 12px;
    color: var(--gray-9);
    text-align: center;
  }
</style>
