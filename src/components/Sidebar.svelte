<script lang="ts">
  import { onMount } from 'svelte';
  import Icon from './Icon.svelte';
  import Tip from './ui/Tip.svelte';
  import ConnectionList from './ConnectionList.svelte';
  import SidebarTree from './SidebarTree.svelte';
  import { store } from '@/lib/store';
  import { kindOf } from '@/stores/connections.svelte';
  import { t } from '@/lib/i18n';
  import type { ConnectionConfig } from '@/types';

  let {
    connections,
    activeId,
    onConnect,
    onSelect,
    onAddNew,
    onEdit,
    onOpenTable,
    onOpenMonitor,
    onOpenQueryTabWithSql,
  }: {
    connections: ConnectionConfig[];
    activeId: string | null;
    onConnect: (id: string) => Promise<{ ok: boolean; error?: string }>;
    onSelect: (id: string | null) => void | Promise<void>;
    onAddNew: () => void;
    onEdit: (config: ConnectionConfig) => void;
    onOpenTable: (schema: string, table: string) => void;
    onOpenMonitor: () => void;
    onOpenQueryTabWithSql?: (sql: string, title?: string) => void;
  } = $props();

  let connListEl: HTMLDivElement | undefined;
  let connListHeight = $state(220);
  let showMonitor = $derived(activeId ? kindOf(activeId) === 'postgres' : false);

  function clampHeight(value: number): number {
    const ceiling = Math.max(160, (typeof window === 'undefined' ? 800 : window.innerHeight) - 360);
    return Math.max(120, Math.min(Math.min(500, ceiling), value));
  }

  onMount(() => {
    store.getSidebarHeight().then((height) => {
      if (height && height >= 100) connListHeight = clampHeight(height);
    });
  });

  function handleMouseDownY(event: MouseEvent) {
    event.preventDefault();
    const startY = event.clientY;
    const startHeight = connListEl?.getBoundingClientRect().height ?? connListHeight;
    const resizer = event.currentTarget as HTMLDivElement;

    document.body.classList.add('resizing-y');
    resizer.classList.add('resizing');

    const handleMouseMove = (moveEvent: MouseEvent) => {
      const deltaY = moveEvent.clientY - startY;
      connListHeight = clampHeight(startHeight + deltaY);
    };

    const handleMouseUp = () => {
      document.body.classList.remove('resizing-y');
      resizer.classList.remove('resizing');
      window.removeEventListener('mousemove', handleMouseMove);
      window.removeEventListener('mouseup', handleMouseUp);
      store.setSidebarHeight(connListHeight);
    };

    window.addEventListener('mousemove', handleMouseMove);
    window.addEventListener('mouseup', handleMouseUp);
  }

  function handleResizeKeydown(event: KeyboardEvent) {
    if (event.key !== 'ArrowUp' && event.key !== 'ArrowDown') return;
    event.preventDefault();
    const step = (event.shiftKey ? 32 : 16) * (event.key === 'ArrowUp' ? -1 : 1);
    connListHeight = clampHeight(connListHeight + step);
    void store.setSidebarHeight(connListHeight);
  }
</script>

<div style="height:100%;min-height:0;display:flex;flex-direction:column">
  <div class="fp-sidebar-section-head" style="border-bottom:1px solid var(--gray-a4)">
    <h2 class="fp-sidebar-heading">{t('sidebar.connections')}</h2>
    <Tip text={t('sidebar.addConnection')}>
      <button class="fp-icon-btn sm" onclick={onAddNew} aria-label={t('sidebar.addConnection')}>
        <Icon name="plus" size={13} />
      </button>
    </Tip>
  </div>

  <div
    bind:this={connListEl}
    style={`height:${activeId ? `${connListHeight}px` : 'auto'};flex:${activeId ? '0 0 auto' : '1'};min-height:120px;display:flex;flex-direction:column;overflow:hidden;`}
  >
    <ConnectionList
      {connections}
      {activeId}
      {onConnect}
      {onSelect}
      {onEdit}
      {onAddNew}
      {onOpenMonitor}
    />
  </div>

  {#if activeId}
    <button
      type="button"
      class="fp-sidebar-resizer-y"
      aria-label={`${t('sidebar.connections')} / ${t('sidebar.explorer')}`}
      style="margin:0;padding:0;border:0;width:100%;box-shadow:none"
      onmousedown={handleMouseDownY}
      onkeydown={handleResizeKeydown}
    ></button>
    <div style="height:6px;flex:0 0 auto"></div>
    <div style="flex:1;min-height:120px;display:flex;flex-direction:column;overflow:hidden">
      <div style="display:flex;align-items:center;justify-content:space-between;padding:6px 8px 6px 12px;flex:0 0 auto;min-height:30px">
        <h2 class="fp-sidebar-heading">{t('sidebar.explorer')}</h2>
        {#if showMonitor}
          <button class="fp-btn ghost sm" onclick={onOpenMonitor}>
            <Icon name="activity" size={12} /> {t('sidebar.monitor')}
          </button>
        {/if}
      </div>
      <div style="flex:1;min-height:0;display:flex;flex-direction:column;overflow:hidden">
        {#key activeId}
          <SidebarTree connectionId={activeId} {onOpenTable} {onOpenQueryTabWithSql} />
        {/key}
      </div>
    </div>
  {/if}
</div>
