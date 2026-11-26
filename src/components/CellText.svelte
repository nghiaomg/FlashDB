<script lang="ts">
  import { displayText } from '@/lib/format';

  let {
    value,
    max = 200,
    wrap = false,
  }: { value: unknown; max?: number; wrap?: boolean } = $props();

  let text = $derived(displayText(value));
  let truncated = $derived(text.length > max ? `${text.slice(0, max)}…` : text);
</script>

{#if value === null || value === undefined}
  <span class="fp-null">NULL</span>
{:else}
  <span class:fp-cell-wrap={wrap} title={text.length > max ? text : undefined}>{truncated}</span>
{/if}

<style>
  .fp-cell-wrap {
    white-space: pre-wrap;
    word-break: break-word;
  }
</style>
