<script lang="ts">
  import Icon from './Icon.svelte';

  let {
    title,
    description,
    actionLabel,
    onAction,
  }: {
    title: string;
    description: string;
    actionLabel: string;
    onAction: () => void;
  } = $props();
</script>

<div class="fp-empty">
  <h3>{title}</h3>
  <p>{description}</p>
  <button class="fp-btn solid" style="margin-top:6px" onclick={onAction}>
    <Icon name="plus" size={13} /> {actionLabel}
  </button>
</div>
