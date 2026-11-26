<script lang="ts">
  import Icon from './Icon.svelte';
  import { envColor, envLabel } from '@/lib/env';
  import { t, tp } from '@/lib/i18n';
  import { driverLabel } from '@/lib/dialect';
  import type { ConnectionConfig } from '@/types';

  let {
    activeConnection,
    tabCount,
    snippetCount = 0,
  }: {
    activeConnection: ConnectionConfig | null;
    tabCount: number;
    snippetCount?: number;
  } = $props();
</script>

<div class="fp-statusbar">
  {#if activeConnection}
    <span class="fp-status-item">
      <span class="fp-dot" style={`background:${envColor(activeConnection)}`}></span>
      <span class="fp-dot" style="background:var(--green-9)"></span>
      {activeConnection.name}
      <span class="dim">({envLabel(activeConnection)})</span>
    </span>
    <span class="fp-status-item dim">
      <Icon name="database" size={11} />
      {driverLabel(activeConnection.driver)}
    </span>
  {:else}
    <span class="fp-status-item dim">
      <span class="fp-dot" style="background:var(--gray-8)"></span>
      {t('statusbar.disconnected')}
    </span>
  {/if}
  <span class="fp-status-item dim">
    <Icon name="list" size={11} />
    {tp('common.tabs', tabCount)}
  </span>
  <span class="fp-status-item dim">
    <Icon name="bookmark" size={11} />
    {tp('common.snippetsCount', snippetCount)}
  </span>
</div>
