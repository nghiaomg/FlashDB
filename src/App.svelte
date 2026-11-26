<script lang="ts">
  import { onMount, tick } from 'svelte';
  import Titlebar from '@/components/Titlebar.svelte';
  import Sidebar from '@/components/Sidebar.svelte';
  import Statusbar from '@/components/Statusbar.svelte';
  import TabBar from '@/components/TabBar.svelte';
  import EmptyState from '@/components/EmptyState.svelte';
  import ConnectionDialog from '@/components/ConnectionDialog.svelte';
  import SnippetDialog from '@/components/SnippetDialog.svelte';
  import SnippetsPanel from '@/components/SnippetsPanel.svelte';
  import QueryTab from '@/components/QueryTab.svelte';
  import TableTab from '@/components/TableTab.svelte';
  import DiagnosticsTab from '@/components/DiagnosticsTab.svelte';
  import { initLanguage, t } from '@/lib/i18n';
  import { bridge } from '@/lib/bridge';
  import { store } from '@/lib/store';
  import {
    connectionsState,
    connectProfile,
    disconnectActive,
    loadConnections,
    refreshConnections,
    setActiveConnection,
  } from '@/stores/connections.svelte';
  import {
    tabsState,
    addQueryTab,
    closeTab,
    openDiagnosticsTab,
    openQueryTabWithSql,
    openTable,
    renameTab,
    resetTabs,
    setActiveTab,
    updateQuerySql,
    updateTabState,
  } from '@/stores/tabs.svelte';
  import {
    snippetsState,
    deleteSnippet,
    loadSnippets,
    saveSnippet,
  } from '@/stores/snippets.svelte';
  import { initTheme, themeState, toggleTheme } from '@/stores/theme.svelte';
  import type { ConnectionConfig, Snippet } from '@/types';

  let ready = $state(false);
  let dialogOpen = $state(true);
  let editing = $state<ConnectionConfig | null>(null);
  let snippetDialogOpen = $state(false);
  let snippetEditing = $state<Snippet | null>(null);
  let snippetDefaultSql = $state('');
  let showSnippets = $state(true);
  let sidebarWidth = $state(280);
  let sidebarEl = $state<HTMLDivElement | null>(null);

  const activeId = $derived(connectionsState.activeId);
  const activeConn = $derived(
    activeId ? (connectionsState.items.find((item) => item.id === activeId) ?? null) : null
  );
  const currentTab = $derived(
    tabsState.items.find((tab) => tab.id === tabsState.activeId) ?? null
  );
  const activeQueryTab = $derived(currentTab?.kind === 'query' ? currentTab : null);

  let lastResetId: string | null | undefined = undefined;

  $effect(() => {
    const id = activeId;
    if (id === lastResetId) return;
    lastResetId = id;
    resetTabs(id);
  });

  onMount(() => {
    void boot();
  });

  async function boot() {
    try {
      await initTheme();
    } catch {
      // The shell falls back to the default light tokens.
    }
    try {
      await loadConnections();
    } catch {
      // An unreadable store leaves the app with no profiles.
    }
    try {
      await initLanguage();
    } catch {
      // English remains the active catalog.
    }
    try {
      await loadSnippets();
    } catch {
      // Snippets are optional; the panel can stay empty.
    }
    try {
      const width = await store.getSidebarWidth();
      if (width >= 180 && width <= 600) sidebarWidth = width;
    } catch {
      // Keep the default width.
    }
    ready = true;
    await tick();
    requestAnimationFrame(() => {
      requestAnimationFrame(() => {
        void bridge.window.show();
      });
    });
  }

  async function handleConnect(id: string): Promise<{ ok: boolean; error?: string }> {
    try {
      return await connectProfile(id);
    } catch (err) {
      return {
        ok: false,
        error: err instanceof Error ? err.message : t('connectionList.connectionFailed'),
      };
    }
  }

  async function handleSelectConnection(id: string | null) {
    try {
      await setActiveConnection(id);
    } catch {
      // Selecting a profile is best-effort state.
    }
  }

  function openNewConnection() {
    editing = null;
    dialogOpen = true;
  }

  function openEditConnection(config: ConnectionConfig) {
    editing = config;
    dialogOpen = true;
  }

  async function handleSaved(config: ConnectionConfig) {
    try {
      const next = [
        ...connectionsState.items.filter((item) => item.id !== config.id),
        config,
      ];
      await refreshConnections(next);
      await connectProfile(config.id);
    } catch {
      // The profile is saved even when the first connect attempt fails.
    }
    dialogOpen = false;
    editing = null;
  }

  async function handleDisconnect() {
    try {
      await disconnectActive();
    } catch {
      await handleSelectConnection(null);
    }
  }

  function handleResizeStart(event: MouseEvent) {
    event.preventDefault();
    const startX = event.clientX;
    const startWidth = sidebarEl?.getBoundingClientRect().width ?? sidebarWidth;
    const resizer = event.currentTarget as HTMLDivElement;

    document.body.classList.add('resizing-x');
    resizer.classList.add('resizing');

    const handleMouseMove = (moveEvent: MouseEvent) => {
      sidebarWidth = Math.max(180, Math.min(600, startWidth + (moveEvent.clientX - startX)));
    };
    const handleMouseUp = () => {
      document.body.classList.remove('resizing-x');
      resizer.classList.remove('resizing');
      window.removeEventListener('mousemove', handleMouseMove);
      window.removeEventListener('mouseup', handleMouseUp);
      void store.setSidebarWidth(sidebarWidth);
    };

    window.addEventListener('mousemove', handleMouseMove);
    window.addEventListener('mouseup', handleMouseUp);
  }

  function appendSql(current: string, snippet: string): string {
    const trimmed = current.replace(/\s+$/g, '');
    if (!trimmed.trim()) return snippet;
    return `${trimmed}\n\n${snippet}`;
  }

  function insertSnippet(sql: string) {
    const tab = activeQueryTab;
    if (!tab) return;
    updateQuerySql(tab.id, appendSql(tab.sql, sql));
  }

  function openSnippetDialogForNew(sql: string) {
    snippetEditing = null;
    snippetDefaultSql = sql;
    snippetDialogOpen = true;
  }

  function openSnippetDialogForEdit(snippet: Snippet) {
    snippetEditing = snippet;
    snippetDefaultSql = '';
    snippetDialogOpen = true;
  }
</script>

{#if ready}
  <div class="fp-app">
    <Titlebar
      activeConnection={activeConn}
      onNewConnection={openNewConnection}
      onDisconnect={handleDisconnect}
      onToggleSnippets={() => (showSnippets = !showSnippets)}
      snippetsVisible={showSnippets}
      theme={themeState.mode}
      onToggleTheme={() => void toggleTheme()}
    />

    <div class="fp-body">
      <div class="fp-content-row">
        <div class="fp-sidebar" bind:this={sidebarEl} style={`width:${sidebarWidth}px`}>
          <Sidebar
            connections={connectionsState.items}
            {activeId}
            onConnect={handleConnect}
            onSelect={handleSelectConnection}
            onAddNew={openNewConnection}
            onEdit={openEditConnection}
            onOpenTable={openTable}
            onOpenMonitor={openDiagnosticsTab}
            onOpenQueryTabWithSql={openQueryTabWithSql}
          />
        </div>
        <div
          class="fp-sidebar-resizer-x"
          role="separator"
          aria-orientation="vertical"
          onmousedown={handleResizeStart}
        ></div>

        <div class="fp-main">
          <TabBar
            tabs={tabsState.items}
            activeId={tabsState.activeId}
            onSelect={setActiveTab}
            onClose={closeTab}
            onAddQuery={addQueryTab}
            onRename={renameTab}
          />

          <div class="fp-content">
            {#if !activeId}
              <EmptyState
                title={t('empty.noConnectionTitle')}
                description={t('empty.noConnectionDescription')}
                actionLabel={t('empty.newConnection')}
                onAction={openNewConnection}
              />
            {:else if currentTab && currentTab.kind === 'query'}
              {#key currentTab.id}
                <QueryTab
                  tab={currentTab}
                  connectionId={activeId}
                  onUpdateSql={(sql) => updateQuerySql(currentTab.id, sql)}
                />
              {/key}
            {:else if currentTab && currentTab.kind === 'table'}
              {#key currentTab.id}
                <TableTab
                  tab={currentTab}
                  connectionId={activeId}
                  onOpenQueryTabWithSql={openQueryTabWithSql}
                  onUpdateTabState={(updates) => updateTabState(currentTab.id, updates)}
                />
              {/key}
            {:else if currentTab && currentTab.kind === 'diagnostics'}
              {#key currentTab.id}
                <DiagnosticsTab connectionId={activeId} />
              {/key}
            {:else}
              <EmptyState
                title={t('empty.pickTitle')}
                description={t('empty.pickDescription')}
                actionLabel={t('empty.newQuery')}
                onAction={addQueryTab}
              />
            {/if}
          </div>
        </div>

        {#if showSnippets}
          <div class="fp-snippets">
            <SnippetsPanel
              snippets={snippetsState.items}
              onInsert={insertSnippet}
              onSaveCurrent={openSnippetDialogForNew}
              onEdit={openSnippetDialogForEdit}
              onDelete={(id) => void deleteSnippet(id)}
              currentSql={activeQueryTab?.sql ?? ''}
            />
          </div>
        {/if}
      </div>

      <Statusbar
        activeConnection={activeConn}
        tabCount={tabsState.items.length}
        snippetCount={snippetsState.items.length}
      />
    </div>

    <ConnectionDialog
      open={dialogOpen}
      onOpenChange={(open) => {
        dialogOpen = open;
        if (!open) editing = null;
      }}
      onSaved={handleSaved}
      initial={editing}
    />

    <SnippetDialog
      open={snippetDialogOpen}
      onOpenChange={(open) => (snippetDialogOpen = open)}
      initial={snippetEditing}
      defaultSql={snippetDefaultSql}
      onSave={(snippet) => void saveSnippet(snippet)}
    />
  </div>
{/if}
