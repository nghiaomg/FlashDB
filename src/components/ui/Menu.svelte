<script lang="ts">
  import type { Snippet } from 'svelte';

  let {
    open,
    x,
    y,
    onClose,
    children,
  }: {
    open: boolean;
    x: number;
    y: number;
    onClose: () => void;
    children?: Snippet;
  } = $props();

  let menuEl = $state<HTMLDivElement | undefined>();

  $effect(() => {
    if (!open) return;
    const handlePointer = (event: MouseEvent) => {
      if (menuEl && !menuEl.contains(event.target as Node)) onClose();
    };
    const handleKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') onClose();
    };
    window.addEventListener('mousedown', handlePointer);
    window.addEventListener('keydown', handleKey);
    return () => {
      window.removeEventListener('mousedown', handlePointer);
      window.removeEventListener('keydown', handleKey);
    };
  });
</script>

{#if open}
  <div
    class="fp-menu"
    bind:this={menuEl}
    style={`position:fixed;left:${Math.min(x, window.innerWidth - 200)}px;top:${Math.min(y, window.innerHeight - 160)}px;`}
    role="menu"
  >
    {@render children?.()}
  </div>
{/if}
