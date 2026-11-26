<script lang="ts">
  import type { Snippet } from 'svelte';

  let {
    text,
    children,
    side = 'top',
  }: {
    text: string;
    children?: Snippet;
    side?: 'top' | 'bottom';
  } = $props();
</script>

<span class="fp-tip" data-side={side}>
  {@render children?.()}
  <span class="fp-tip-bubble" style={side === 'bottom' ? 'top:calc(100% + 6px);bottom:auto' : ''}>
    {text}
  </span>
</span>
