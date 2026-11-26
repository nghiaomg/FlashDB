<script lang="ts">
  import type { Snippet } from 'svelte';
  import Icon from '../Icon.svelte';
  import { t } from '@/lib/i18n';

  let {
    open = false,
    onClose,
    title,
    description,
    width = 520,
    children,
    footer,
  }: {
    open?: boolean;
    onClose: () => void;
    title: string;
    description?: string;
    width?: number;
    children?: Snippet;
    footer?: Snippet;
  } = $props();

  function handleKeydown(event: KeyboardEvent) {
    if (!open) return;
    if (event.key === 'Escape') {
      event.stopPropagation();
      onClose();
    }
  }
</script>

<svelte:window onkeydown={handleKeydown} />

{#if open}
  <div
    class="fp-dialog-overlay"
    role="presentation"
    onclick={(event) => {
      if (event.target === event.currentTarget) onClose();
    }}
  >
    <div
      class="fp-dialog"
      style={`max-width: ${width}px`}
      role="dialog"
      aria-modal="true"
      aria-label={title}
    >
      <div class="fp-dialog-header">
        <div style="flex:1;min-width:0">
          <h2 class="fp-dialog-title">{title}</h2>
          {#if description}
            <p class="fp-dialog-description">{description}</p>
          {/if}
        </div>
        <button class="fp-icon-btn" onclick={onClose} aria-label={t('common.close')}>
          <Icon name="x" size={14} />
        </button>
      </div>
      <div class="fp-dialog-body">
        {@render children?.()}
      </div>
      {#if footer}
        <div class="fp-dialog-footer">
          {@render footer()}
        </div>
      {/if}
    </div>
  </div>
{/if}
