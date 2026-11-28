<script lang="ts">
  import { onMount, tick } from 'svelte';
  import Titlebar from '@/components/Titlebar.svelte';
  import Icon from '@/components/Icon.svelte';
  import Sidebar from '@/components/Sidebar.svelte';
  import Statusbar from '@/components/Statusbar.svelte';
  import TabBar from '@/components/TabBar.svelte';
  import EmptyState from '@/components/EmptyState.svelte';
  import ConnectionDialog from '@/components/ConnectionDialog.svelte';
  import SnippetDialog from '@/components/SnippetDialog.svelte';
  import Dialog from '@/components/ui/Dialog.svelte';
  import CommandPalette from '@/components/CommandPalette.svelte';
  import BackupRestoreDialog from '@/components/BackupRestoreDialog.svelte';
  import LogsPanel from '@/components/LogsPanel.svelte';
  import QueryHistoryPanel from '@/components/QueryHistoryPanel.svelte';
  import ErDiagramView from '@/components/ErDiagramView.svelte';
  import WorkspaceToolsDialog from '@/components/WorkspaceToolsDialog.svelte';
  import type { PaletteCommand } from '@/components/CommandPalette.svelte';
  import SnippetsPanel from '@/components/SnippetsPanel.svelte';
  import QueryTab from '@/components/QueryTab.svelte';
  import TableTab from '@/components/TableTab.svelte';
  import DiagnosticsTab from '@/components/DiagnosticsTab.svelte';
  import { folderLabel, initLanguage, localizeSnippet, t } from '@/lib/i18n';
  import { getLanguage, setLanguage } from '@/lib/i18n/language.svelte';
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
  import { isSqlDriver } from '@/lib/dialect';
  import type { ConnectionConfig, Snippet } from '@/types';

  let ready = $state(false);
  let dialogOpen = $state(true);
  let editing = $state<ConnectionConfig | null>(null);
  let snippetDialogOpen = $state(false);
  let snippetEditing = $state<Snippet | null>(null);
  let snippetDefaultSql = $state('');
  let snippetPickerOpen = $state(false);
  let paletteOpen = $state(false);
  let backupDialogOpen = $state(false);
  let logsOpen = $state(false);
  let historyOpen = $state(false);
  let erDiagramOpen = $state(false);
  let toolsOpen = $state(false);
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

  const paletteCommands = $derived<PaletteCommand[]>([
    {
      id: 'palette-new-query',
      label: t('tabs.newQuery'),
      hint: t('commandPalette.groupWorkspace'),
      icon: 'plus',
      run: () => addQueryTab(),
    },
    {
      id: 'palette-connections',
      label: t('commandPalette.openConnections'),
      hint: t('commandPalette.groupWorkspace'),
      icon: 'link',
      run: openNewConnection,
    },
    {
      id: 'palette-insert-snippet',
      label: t('query.insertSnippet'),
      hint: t('commandPalette.groupWorkspace'),
      icon: 'bookmark',
      run: openSnippetPicker,
    },
    {
      id: 'palette-toggle-theme',
      label: t('commandPalette.toggleTheme'),
      hint: t('commandPalette.groupPreferences'),
      icon: 'sun',
      run: () => void toggleTheme(),
    },
    {
      id: 'palette-toggle-language',
      label: t('commandPalette.toggleLanguage'),
      hint: t('commandPalette.groupPreferences'),
      icon: 'code',
      run: () => void setLanguage(getLanguage() === 'en' ? 'vi' : 'en'),
    },
    ...(activeId
      ? [
          {
            id: 'palette-backup-restore',
            label: t('backupRestore.paletteAction'),
            hint: t('backupRestore.group'),
            icon: 'download',
            run: () => (backupDialogOpen = true),
          },
          {
            id: 'palette-logs',
            label: t('logs.paletteAction'),
            hint: t('backupRestore.group'),
            icon: 'activity',
            run: () => (logsOpen = true),
          },
          {
            id: 'palette-query-history',
            label: t('historyPanel.paletteAction'),
            hint: t('backupRestore.group'),
            icon: 'clock',
            run: () => (historyOpen = true),
          },
          {
            id: 'palette-workspace-tools',
            label: t('workspaceTools.paletteAction'),
            hint: t('backupRestore.group'),
            icon: 'code',
            run: () => (toolsOpen = true),
          },
          ...(isSqlDriver(activeConn?.driver)
            ? [
                {
                  id: 'palette-er-diagram',
                  label: t('erDiagram.paletteAction'),
                  hint: t('backupRestore.group'),
                  icon: 'link',
                  run: () => (erDiagramOpen = true),
                },
              ]
            : []),
        ]
      : []),
    ...connectionsState.items.map((connection) => ({
      id: `palette-connection-${connection.id}`,
      label: `${t('commandPalette.switchConnection')}: ${connection.name}`,
      hint: connection.env,
      icon: 'database',
      run: () => void handleConnect(connection.id),
    })),
  ]);

  function handleGlobalKeydown(event: KeyboardEvent) {
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') {
      event.preventDefault();
      paletteOpen = !paletteOpen;
    }
  }

  function handleOpenErDiagram() {
    if (activeId && isSqlDriver(activeConn?.driver)) erDiagramOpen = true;
  }

  let lastResetId: string | null | undefined = undefined;

  $effect(() => {
    const id = activeId;
    if (id === lastResetId) return;
    lastResetId = id;
    resetTabs(id);
  });

  onMount(() => {
    void boot();
    const narrow = window.matchMedia('(max-width: 1100px)');
    showSnippets = !narrow.matches;
    let wasNarrow = narrow.matches;
    const handleNarrowChange = (event: MediaQueryListEvent) => {
      if (event.matches && !wasNarrow) showSnippets = false;
      wasNarrow = event.matches;
    };
    narrow.addEventListener('change', handleNarrowChange);
    window.addEventListener('flashdb:open-er-diagram', handleOpenErDiagram);
    return () => {
      narrow.removeEventListener('change', handleNarrowChange);
      window.removeEventListener('flashdb:open-er-diagram', handleOpenErDiagram);
    };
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
    const resizer = event.currentTarget as HTMLElement;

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

  function handleResizeKeydown(event: KeyboardEvent) {
    if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
    event.preventDefault();
    const delta = event.key === 'ArrowLeft' ? -16 : 16;
    sidebarWidth = Math.max(180, Math.min(600, sidebarWidth + delta));
    void store.setSidebarWidth(sidebarWidth);
  }

  function openErTable(schema: string, table: string) {
    openTable(schema, table);
    erDiagramOpen = false;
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

  function openSnippetPicker() {
    if (!activeQueryTab) addQueryTab();
    snippetPickerOpen = true;
  }

  function insertFromPicker(snippet: Snippet) {
    insertSnippet(snippet.sql);
    snippetPickerOpen = false;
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

<svelte:window onkeydown={handleGlobalKeydown} />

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
        <div role="separator" aria-orientation="vertical" class="fp-resizer-wrap">
          <button
            type="button"
            class="fp-sidebar-resizer-x"
            aria-label={t('titlebar.resizeSidebar')}
            onmousedown={handleResizeStart}
            onkeydown={handleResizeKeydown}
          ></button>
        </div>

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
                  onInsertSnippet={openSnippetPicker}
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

    <Dialog
      open={snippetPickerOpen}
      onClose={() => (snippetPickerOpen = false)}
      title={t('snippets.pickerTitle')}
      description={t('snippets.pickerDescription')}
      width={520}
    >
      {#if snippetsState.items.length === 0}
        <div class="fp-sublabel">{t('snippets.pickerEmpty')}</div>
      {:else}
        <div style="display:flex;flex-direction:column;gap:4px;max-height:340px;overflow:auto">
          {#each snippetsState.items.map(localizeSnippet) as snippet (snippet.id)}
            <button class="fp-menu-item" onclick={() => insertFromPicker(snippet)}>
              <Icon name="bookmark" size={13} />
              <span style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis">
                {snippet.name}
              </span>
              <span class="fp-sublabel">{folderLabel(snippet.folder)}</span>
            </button>
          {/each}
        </div>
      {/if}
    </Dialog>

    <BackupRestoreDialog
      open={backupDialogOpen}
      onClose={() => (backupDialogOpen = false)}
      connectionId={activeId ?? ''}
      connection={activeConn}
    />

    <LogsPanel
      open={logsOpen}
      onClose={() => (logsOpen = false)}
      connectionId={activeId ?? ''}
    />

    <QueryHistoryPanel
      open={historyOpen}
      onClose={() => (historyOpen = false)}
      connectionId={activeId ?? ''}
    />

    <Dialog
      open={erDiagramOpen}
      onClose={() => (erDiagramOpen = false)}
      title={t('erDiagram.title')}
      description={t('erDiagram.hint')}
      width={900}
    >
      <ErDiagramView
        connectionId={activeId ?? ''}
        onSelectTable={(schema, table) => openErTable(schema, table)}
      />
    </Dialog>

    <WorkspaceToolsDialog
      open={toolsOpen}
      onClose={() => (toolsOpen = false)}
      connection={activeConn}
    />

    <CommandPalette
      open={paletteOpen}
      commands={paletteCommands}
      onClose={() => (paletteOpen = false)}
    />
  </div>
{/if}

<style>
  .fp-resizer-wrap {
    display: flex;
    flex: 0 0 4px;
  }
  button.fp-sidebar-resizer-x {
    border: 0;
    padding: 0;
  }
</style>
