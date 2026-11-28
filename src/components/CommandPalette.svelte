<script lang="ts" module>
  export interface PaletteCommand {
    id: string;
    label: string;
    hint?: string;
    icon?: string;
    run: () => void;
  }
</script>

<script lang="ts">
  import Icon from './Icon.svelte';
  import { t } from '@/lib/i18n';

  let {
    open,
    commands,
    onClose,
  }: {
    open: boolean;
    commands: PaletteCommand[];
    onClose: () => void;
  } = $props();

  let query = $state('');
  let selected = $state(0);
  let inputRef = $state<HTMLInputElement | null>(null);
  let previousFocus: HTMLElement | null = null;

  let filtered = $derived.by(() => {
    const needle = query.trim().toLowerCase();
    if (!needle) return commands;
    return commands.filter(
      (command) =>
        command.label.toLowerCase().includes(needle) ||
        (command.hint ?? '').toLowerCase().includes(needle)
    );
  });
  let activeIndex = $derived(
    filtered.length === 0 ? -1 : Math.min(selected, filtered.length - 1)
  );

  $effect(() => {
    if (!open) return;
    previousFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const frame = requestAnimationFrame(() => inputRef?.focus());
    return () => {
      cancelAnimationFrame(frame);
      query = '';
      selected = 0;
      previousFocus?.focus();
    };
  });

  function handleWindowKeydown(event: KeyboardEvent) {
    if (open && event.key === 'Escape') {
      event.preventDefault();
      onClose();
    }
  }

  function handleInputKeydown(event: KeyboardEvent) {
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      if (filtered.length > 0) selected = (activeIndex + 1) % filtered.length;
    } else if (event.key === 'ArrowUp') {
      event.preventDefault();
      if (filtered.length > 0) selected = (activeIndex - 1 + filtered.length) % filtered.length;
    } else if (event.key === 'Enter') {
      event.preventDefault();
      const command = filtered[activeIndex];
      if (command) {
        command.run();
        onClose();
      }
    }
  }

  function runCommand(command: PaletteCommand) {
    command.run();
    onClose();
  }
</script>

<svelte:window onkeydown={handleWindowKeydown} />

{#if open}
  <div
    class="fp-dialog-overlay"
    role="presentation"
    onclick={(event) => {
      if (event.target === event.currentTarget) onClose();
    }}
  >
    <div class="fp-palette" role="dialog" aria-modal="true" aria-label={t('commandPalette.title')}>
      <div class="fp-palette-search">
        <Icon name="search" size={14} />
        <input
          bind:this={inputRef}
          bind:value={query}
          class="fp-palette-input"
          type="text"
          role="combobox"
          aria-expanded="true"
          aria-controls="command-palette-list"
          aria-activedescendant={activeIndex >= 0 ? `command-option-${activeIndex}` : undefined}
          aria-label={t('commandPalette.title')}
          placeholder={t('commandPalette.placeholder')}
          spellcheck="false"
          oninput={() => (selected = 0)}
          onkeydown={handleInputKeydown}
        />
      </div>

      <div class="fp-palette-list" id="command-palette-list" role="listbox">
        {#if filtered.length === 0}
          <div class="fp-sublabel fp-palette-empty">{t('commandPalette.empty')}</div>
        {:else}
          {#each filtered as command, index (command.id)}
            <button
              type="button"
              role="option"
              id={`command-option-${index}`}
              class="fp-menu-item"
              aria-selected={index === activeIndex}
              data-highlighted={index === activeIndex ? 'true' : 'false'}
              onclick={() => runCommand(command)}
              onmousemove={() => (selected = index)}
            >
              {#if command.icon}<Icon name={command.icon} size={13} />{/if}
              <span style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis">
                {command.label}
              </span>
              {#if command.hint}<span class="fp-sublabel">{command.hint}</span>{/if}
            </button>
          {/each}
        {/if}
      </div>

      <div class="fp-sublabel fp-palette-footer">{t('commandPalette.footerHint')}</div>
    </div>
  </div>
{/if}

<style>
  .fp-palette {
    width: 100%;
    max-width: 560px;
    max-height: calc(100vh - 48px);
    display: flex;
    flex-direction: column;
    background: var(--color-panel-solid);
    border: 1px solid var(--gray-a5);
    border-radius: 10px;
    color: var(--gray-12);
    overflow: hidden;
  }

  .fp-palette-search {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 12px;
    border-bottom: 1px solid var(--gray-a4);
  }

  .fp-palette-input {
    flex: 1;
    min-width: 0;
    border: none;
    outline: none;
    background: transparent;
    color: inherit;
    font: inherit;
    font-size: 14px;
  }

  .fp-palette-list {
    max-height: 320px;
    overflow: auto;
    padding: 6px;
  }

  .fp-palette-empty {
    padding: 14px 10px;
  }

  .fp-palette-footer {
    padding: 8px 12px;
    border-top: 1px solid var(--gray-a4);
  }
</style>
