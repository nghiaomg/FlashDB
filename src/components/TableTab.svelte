<script lang="ts">
  import { untrack } from 'svelte';
  import Icon from './Icon.svelte';
  import Tip from './ui/Tip.svelte';
  import Menu from './ui/Menu.svelte';
  import Dialog from './ui/Dialog.svelte';
  import DataExplorer from './DataExplorer.svelte';
  import { bridge } from '@/lib/bridge';
  import { store } from '@/lib/store';
  import { dialectFor } from '@/lib/dialect';
  import { kindOf } from '@/stores/connections.svelte';
  import { t, tp, te } from '@/lib/i18n';
  import type {
    ColumnInfo,
    IndexInfo,
    TableTabModel,
    TableTabState,
  } from '@/types';

  let {
    tab,
    connectionId,
    onOpenQueryTabWithSql,
    onUpdateTabState,
  }: {
    tab: TableTabModel;
    connectionId: string;
    onOpenQueryTabWithSql?: (sql: string, title?: string) => void;
    onUpdateTabState: (updates: Partial<TableTabState>) => void;
  } = $props();

  interface TriggerRow {
    trigger_name: string;
    definition: string;
    function_name: string;
  }

  const TAB_KEYS = ['data', 'columns', 'triggers', 'indexes'] as const;
  type TabKey = (typeof TAB_KEYS)[number];
  type TriggerTiming = 'BEFORE' | 'AFTER' | 'INSTEAD OF';
  type TriggerLevel = 'ROW' | 'STATEMENT';
  const TRIGGER_EVENTS = ['INSERT', 'UPDATE', 'DELETE', 'TRUNCATE'] as const;

  function initialTab(value?: string): TabKey {
    return TAB_KEYS.includes(value as TabKey) ? (value as TabKey) : 'data';
  }

  let dialect = $derived(dialectFor(kindOf(connectionId)));
  let isPostgres = $derived(kindOf(connectionId) === 'postgres');
  let isSql = $derived(dialect.kind === 'sql');

  let columns = $state<ColumnInfo[]>([]);
  let indexes = $state<IndexInfo[]>([]);
  let primaryKeyNames = $state<string[]>([]);
  let triggers = $state<TriggerRow[]>([]);
  let loading = $state(true);
  let loadError = $state<string | null>(null);
  let refreshKey = $state(0);

  let activeTab = $state<TabKey>(untrack(() => initialTab(tab.state?.activeTab)));
  let columnFilter = $state(untrack(() => tab.state?.columnFilter ?? ''));
  let selectedColumnNames = $state<string[]>(untrack(() => tab.state?.selectedColumnNames ?? []));

  let copiedStruct = $state(false);
  let copiedNames = $state(false);
  let copiedRow = $state<string | null>(null);
  let copyMenuOpen = $state(false);
  let copyMenuX = $state(0);
  let copyMenuY = $state(0);
  let searchInput = $state<HTMLInputElement | null>(null);
  let headerCheckbox = $state<HTMLInputElement | null>(null);
  let loadToken = 0;

  let renameOpen = $state(false);
  let renameTarget = $state<string | null>(null);
  let renameValue = $state('');
  let renameInput = $state<HTMLInputElement | null>(null);

  $effect(() => {
    if (renameOpen) renameInput?.focus();
  });

  let createOpen = $state(false);
  let newTriggerName = $state('');
  let newTriggerTiming = $state<TriggerTiming>('BEFORE');
  let newTriggerEvents = $state<Record<string, boolean>>({
    INSERT: true,
    UPDATE: false,
    DELETE: false,
    TRUNCATE: false,
  });
  let newTriggerLevel = $state<TriggerLevel>('ROW');
  let newTriggerFunction = $state('');
  let dbFunctions = $state<string[]>([]);

  let filteredColumns = $derived.by(() => {
    const query = columnFilter.trim().toLowerCase();
    if (!query) return columns;
    return columns.filter(
      (column) =>
        column.column_name.toLowerCase().includes(query) ||
        column.data_type.toLowerCase().includes(query)
    );
  });

  let allFilteredSelected = $derived(
    filteredColumns.length > 0 &&
      filteredColumns.every((column) => selectedColumnNames.includes(column.column_name))
  );
  let someFilteredSelected = $derived(
    filteredColumns.some((column) => selectedColumnNames.includes(column.column_name))
  );

  $effect(() => {
    if (headerCheckbox) {
      headerCheckbox.indeterminate = someFilteredSelected && !allFilteredSelected;
    }
  });

  $effect(() => {
    if (!isPostgres && activeTab === 'triggers') activeTab = 'data';
  });

  $effect(() => {
    const updates = { activeTab, columnFilter, selectedColumnNames };
    untrack(() => onUpdateTabState(updates));
  });

  $effect(() => {
    const conn = connectionId;
    const key = refreshKey;
    void key;
    const schema = untrack(() => tab.schema);
    const table = untrack(() => tab.table);
    const postgres = kindOf(conn) === 'postgres';
    const token = ++loadToken;

    loading = true;
    loadError = null;

    const triggerSql = `SELECT
       t.tgname AS trigger_name,
       pg_get_triggerdef(t.oid) AS definition,
       p.proname AS function_name
     FROM pg_catalog.pg_trigger t
     JOIN pg_catalog.pg_class c ON c.oid = t.tgrelid
     JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
     LEFT JOIN pg_catalog.pg_proc p ON p.oid = t.tgfoid
     WHERE n.nspname = ${dialectFor('postgres').stringLiteral(schema)}
       AND c.relname = ${dialectFor('postgres').stringLiteral(table)}
       AND NOT t.tgisinternal;`;

    void (async () => {
      try {
        const [columnResult, indexResult, pkResult, triggerResult] = await Promise.all([
          bridge.schema.columns(conn, schema, table),
          bridge.schema.indexes(conn, schema, table),
          bridge.schema.primaryKeys(conn, schema, table),
          postgres
            ? bridge.query.run(conn, triggerSql)
            : Promise.resolve({ ok: true, rows: [] as Record<string, unknown>[] }),
        ]);
        if (token !== loadToken) return;

        if (columnResult.ok) {
          const rows = columnResult.rows ?? [];
          columns = rows;
          const names = rows.map((column) => column.column_name);
          const seeded = untrack(() => tab.state?.selectedColumnNames ?? []);
          const prior = seeded.length > 0 ? seeded : untrack(() => selectedColumnNames);
          if (prior.length === 0) {
            selectedColumnNames = names;
          } else {
            const valid = prior.filter((name) => names.includes(name));
            const added = names.filter((name) => !prior.includes(name));
            const next = [...valid, ...added];
            selectedColumnNames = next.length > 0 ? next : names;
          }
        } else {
          loadError = te(columnResult.error) || t('table.noColumns');
        }

        indexes = indexResult.ok ? (indexResult.rows ?? []) : [];
        primaryKeyNames = pkResult.ok
          ? (pkResult.rows ?? []).map((row) => row.column_name)
          : [];

        if (triggerResult.ok) {
          triggers = (triggerResult.rows ?? []).map((row) => ({
            trigger_name: String(row.trigger_name ?? ''),
            definition: String(row.definition ?? ''),
            function_name: row.function_name == null ? '' : String(row.function_name),
          }));
        } else {
          triggers = [];
        }
      } catch (err) {
        if (token === loadToken) {
          loadError = err instanceof Error ? err.message : String(err);
        }
      } finally {
        if (token === loadToken) loading = false;
      }
    })();
  });

  $effect(() => {
    if (!createOpen) return;
    const conn = connectionId;
    const schema = untrack(() => tab.schema);
    void (async () => {
      try {
        const sql = `SELECT p.proname AS function_name
           FROM pg_catalog.pg_proc p
           JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace
           JOIN pg_catalog.pg_type t ON t.oid = p.prorettype
           WHERE t.typname = 'trigger'
             AND n.nspname = ${dialectFor('postgres').stringLiteral(schema)};`;
        const result = await bridge.query.run(conn, sql);
        if (!result.ok) return;
        const names = (result.rows ?? []).map((row) => String(row.function_name ?? ''));
        dbFunctions = names;
        if (!untrack(() => newTriggerFunction) && names.length > 0) {
          newTriggerFunction = names[0];
        }
      } catch {
        dbFunctions = [];
      }
    })();
  });

  function handleKeydown(event: KeyboardEvent) {
    if (activeTab !== 'columns') return;
    if ((event.ctrlKey || event.metaKey) && (event.key === 'k' || event.key === 'f')) {
      event.preventDefault();
      searchInput?.focus();
      searchInput?.select();
    }
    if (event.key === 'Escape' && document.activeElement === searchInput) {
      columnFilter = '';
      searchInput?.blur();
    }
  }

  function refresh() {
    refreshKey += 1;
  }

  function toggleAllFiltered(checked: boolean) {
    const names = filteredColumns.map((column) => column.column_name);
    if (checked) {
      const next = new Set(selectedColumnNames);
      for (const name of names) next.add(name);
      selectedColumnNames = Array.from(next);
    } else {
      selectedColumnNames = selectedColumnNames.filter(
        (name) => !names.includes(name) || primaryKeyNames.includes(name)
      );
    }
  }

  function toggleColumn(column: string, checked: boolean) {
    if (primaryKeyNames.includes(column)) return;
    if (checked) {
      if (!selectedColumnNames.includes(column)) {
        selectedColumnNames = [...selectedColumnNames, column];
      }
    } else {
      selectedColumnNames = selectedColumnNames.filter((name) => name !== column);
    }
  }

  async function copyText(text: string): Promise<boolean> {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      return false;
    }
  }

  async function copyStruct() {
    copyMenuOpen = false;
    const text = columns
      .map(
        (column) =>
          `${column.column_name.padEnd(32)} ${column.data_type}${
            column.is_nullable === 'YES' ? '' : ' NOT NULL'
          }${column.column_default ? ` DEFAULT ${column.column_default}` : ''}`
      )
      .join('\n');
    if (await copyText(text)) {
      copiedStruct = true;
      window.setTimeout(() => (copiedStruct = false), 1500);
    }
  }

  async function copyNames() {
    copyMenuOpen = false;
    if (await copyText(columns.map((column) => column.column_name).join(', '))) {
      copiedNames = true;
      window.setTimeout(() => (copiedNames = false), 1500);
    }
  }

  async function copyColumnName(name: string) {
    if (await copyText(name)) {
      copiedRow = name;
      window.setTimeout(() => {
        if (copiedRow === name) copiedRow = null;
      }, 1500);
    }
  }

  function openCopyMenu(event: MouseEvent) {
    const rect = (event.currentTarget as HTMLElement).getBoundingClientRect();
    copyMenuX = rect.left;
    copyMenuY = rect.bottom + 4;
    copyMenuOpen = true;
  }

  function startRename(column: string) {
    renameTarget = column;
    renameValue = column;
    renameOpen = true;
  }

  async function confirmRename() {
    const column = renameTarget;
    const newName = renameValue.trim();
    renameOpen = false;
    if (!column || !newName || newName === column) return;

    const qualified = dialect.quoteQualified(tab.schema, tab.table);
    const comment = `-- ${t('sqlComments.renameColumn', {
      column,
      name: newName,
      table: `${tab.schema}.${tab.table}`,
    })}`;
    const sql = `${comment}\nBEGIN;\nALTER TABLE ${qualified} RENAME COLUMN ${dialect.quoteIdent(
      column
    )} TO ${dialect.quoteIdent(newName)};\nCOMMIT;`;

    await store.pushRenameHistory({
      id: `rn-${Date.now()}`,
      kind: 'column',
      schema: tab.schema,
      table: tab.table,
      oldName: column,
      newName,
      renamedAt: Date.now(),
    });

    onOpenQueryTabWithSql?.(sql, t('table.renameColumnTab', { column }));
  }

  function openCreateTrigger() {
    newTriggerName = '';
    newTriggerTiming = 'BEFORE';
    newTriggerEvents = { INSERT: true, UPDATE: false, DELETE: false, TRUNCATE: false };
    newTriggerLevel = 'ROW';
    newTriggerFunction = '';
    dbFunctions = [];
    createOpen = true;
  }

  let triggerSql = $derived.by(() => {
    const name = newTriggerName.trim();
    const events = TRIGGER_EVENTS.filter((event) => newTriggerEvents[event]).join(' OR ');
    const fn = newTriggerFunction.trim();
    if (!name || !events || !fn) return '';
    const level = newTriggerLevel === 'ROW' ? 'FOR EACH ROW' : 'FOR EACH STATEMENT';
    const comment = `-- ${t('sqlComments.createTrigger', {
      name,
      table: `${tab.schema}.${tab.table}`,
    })}`;
    return `${comment}\nBEGIN;\nCREATE TRIGGER ${dialect.quoteIdent(name)}
${newTriggerTiming} ${events}
ON ${dialect.quoteQualified(tab.schema, tab.table)}
${level}
EXECUTE FUNCTION ${dialect.quoteIdent(fn)}();
COMMIT;`;
  });

  let triggerPreview = $derived(
    triggerSql || `-- ${t('table.triggerPreviewHint')}`
  );

  function handleCreateTrigger() {
    if (!triggerSql) return;
    onOpenQueryTabWithSql?.(triggerSql, t('table.createTriggerTab', { name: newTriggerName.trim() }));
    createOpen = false;
  }

  function handleDropTrigger(name: string) {
    const comment = `-- ${t('sqlComments.dropTrigger', {
      name,
      table: `${tab.schema}.${tab.table}`,
    })}`;
    const sql = `${comment}\nBEGIN;\nDROP TRIGGER IF EXISTS ${dialect.quoteIdent(name)} ON ${dialect.quoteQualified(
      tab.schema,
      tab.table
    )};\nCOMMIT;`;
    onOpenQueryTabWithSql?.(sql, t('table.dropTriggerTab', { name }));
  }
</script>

<svelte:window onkeydown={handleKeydown} />

<div class="fp-tabletab">
  <div class="fp-tabletab-head">
    <div class="fp-tabletab-title">
      <h2>{tab.schema}.{tab.table}</h2>
      <span class="fp-schema">{dialect.label}</span>
    </div>
    <span class="fp-badge">{tp('common.columns', columns.length)}</span>
    <span class="fp-badge">{tp('table.indexesBadge', indexes.length)}</span>

    <div class="fp-tabnav" style="margin-left:auto">
      <button data-active={activeTab === 'data'} onclick={() => (activeTab = 'data')}>
        <Icon name="rows" size={12} /> {t('table.data')}
      </button>
      <button data-active={activeTab === 'columns'} onclick={() => (activeTab = 'columns')}>
        <Icon name="columns" size={12} /> {t('table.columns')}
      </button>
      {#if isPostgres}
        <button data-active={activeTab === 'triggers'} onclick={() => (activeTab = 'triggers')}>
          <Icon name="zap" size={12} /> {t('table.triggers')}
        </button>
      {/if}
      <button data-active={activeTab === 'indexes'} onclick={() => (activeTab = 'indexes')}>
        <Icon name="key" size={12} /> {t('table.indexes')}
      </button>
    </div>
  </div>

  <div class="fp-tabletab-body">
    {#if loadError}
      <div class="fp-callout red" style="margin:8px 12px 0">
        <Icon name="alert" size={14} />
        <span>{loadError}</span>
      </div>
    {/if}

    {#if activeTab === 'data'}
      {#key `${connectionId}:${tab.schema}.${tab.table}:${refreshKey}`}
        <DataExplorer
          {connectionId}
          schema={tab.schema}
          table={tab.table}
          {onOpenQueryTabWithSql}
          selectedColumns={selectedColumnNames}
          tabState={tab.state}
          onUpdateTabState={(updates) => onUpdateTabState(updates)}
          onRefresh={refresh}
        />
      {/key}
    {:else if activeTab === 'columns'}
      <div class="fp-explorer-toolbar">
        <span class="fp-badge">
          {columnFilter.trim()
            ? t('table.columnsFiltered', { shown: filteredColumns.length, total: columns.length })
            : tp('common.columns', columns.length)}
        </span>
        <div class="fp-explorer-search" style="flex:none;width:240px">
          <span class="fp-search-icon"><Icon name="search" size={13} /></span>
          <input
            bind:this={searchInput}
            class="fp-input sm"
            placeholder={t('table.searchColumns')}
            bind:value={columnFilter}
          />
        </div>
        {#if columnFilter}
          <button
            class="fp-icon-btn sm"
            aria-label={t('common.clear')}
            onclick={() => {
              columnFilter = '';
              searchInput?.focus();
            }}
          >
            <Icon name="x" size={12} />
          </button>
        {/if}
        <div style="margin-left:auto;display:flex;gap:6px">
          <button class="fp-btn sm soft" onclick={openCopyMenu}>
            <Icon name="copy" size={12} />
            {t('table.copy')}
            <Icon name="chevron-down" size={11} />
          </button>
          <button class="fp-btn sm ghost" onclick={refresh}>
            <Icon name="refresh" size={12} />
            {t('common.refresh')}
          </button>
        </div>
      </div>

      <div class="fp-result-scroll">
        {#if loading}
          <div style="display:flex;justify-content:center;padding:24px">
            <span class="fp-spinner"></span>
          </div>
        {:else if columns.length === 0}
          <div class="fp-result-empty">{t('table.noColumns')}</div>
        {:else}
          <table class="fp-result-table fp-cols" style="table-layout:auto">
            <thead>
              <tr>
                <th style="width:40px;text-align:center">
                  <input
                    bind:this={headerCheckbox}
                    type="checkbox"
                    checked={allFilteredSelected}
                    onchange={(event) => toggleAllFiltered(event.currentTarget.checked)}
                  />
                </th>
                <th>{t('common.name')}</th>
                <th>{t('common.type')}</th>
                <th style="width:100px">{t('table.nullable')}</th>
                <th>{t('common.default')}</th>
                <th style="width:80px"></th>
              </tr>
            </thead>
            <tbody>
              {#each filteredColumns as column (column.column_name)}
                {@const isPk = primaryKeyNames.includes(column.column_name)}
                {@const checked = isPk || selectedColumnNames.includes(column.column_name)}
                <tr>
                  <td style="text-align:center">
                    <input
                      type="checkbox"
                      {checked}
                      disabled={isPk}
                      onchange={(event) => toggleColumn(column.column_name, event.currentTarget.checked)}
                    />
                  </td>
                  <td>
                    <span style="display:inline-flex;align-items:center;gap:6px">
                      <code style="font-size:12px;font-weight:600">{column.column_name}</code>
                      {#if isPk}
                        <span class="fp-badge amber">{t('common.primaryKey')}</span>
                      {/if}
                    </span>
                  </td>
                  <td>
                    <code style="font-size:12px;color:var(--accent-11)">{column.data_type}</code>
                  </td>
                  <td>
                    <span class="fp-badge" class:red={column.is_nullable !== 'YES'}>
                      {column.is_nullable === 'YES' ? t('common.null') : t('common.notNull')}
                    </span>
                  </td>
                  <td>
                    {#if column.column_default}
                      <code style="font-size:11px;color:var(--gray-9)">{column.column_default}</code>
                    {:else}
                      <span class="fp-sublabel">-</span>
                    {/if}
                  </td>
                  <td>
                    <span style="display:inline-flex;gap:2px">
                      {#if isSql}
                        <Tip text={t('table.renameColumn')}>
                          <button
                            class="fp-icon-btn sm"
                            aria-label={t('table.renameColumn')}
                            onclick={() => startRename(column.column_name)}
                          >
                            <Icon name="edit" size={12} />
                          </button>
                        </Tip>
                      {/if}
                      <Tip
                        text={copiedRow === column.column_name
                          ? t('common.copied')
                          : t('table.copyColumnName')}
                      >
                        <button
                          class="fp-icon-btn sm"
                          aria-label={t('table.copyColumnName')}
                          onclick={() => copyColumnName(column.column_name)}
                        >
                          <Icon
                            name={copiedRow === column.column_name ? 'check' : 'copy'}
                            size={12}
                          />
                        </button>
                      </Tip>
                    </span>
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        {/if}
      </div>
    {:else if activeTab === 'triggers'}
      {#if !isPostgres}
        <div class="fp-callout blue" style="margin:12px">
          <Icon name="info" size={14} />
          <span>{t('table.triggersPostgresOnly')}</span>
        </div>
      {:else}
        <div class="fp-explorer-toolbar">
          <span class="fp-badge">{tp('table.triggersBadge', triggers.length)}</span>
          <div style="margin-left:auto;display:flex;gap:6px">
            <button class="fp-btn sm solid" onclick={openCreateTrigger}>
              <Icon name="plus" size={12} />
              {t('table.createTrigger')}
            </button>
            <button class="fp-btn sm ghost" onclick={refresh}>
              <Icon name="refresh" size={12} />
              {t('common.refresh')}
            </button>
          </div>
        </div>

        <div class="fp-result-scroll">
          {#if loading}
            <div style="display:flex;justify-content:center;padding:24px">
              <span class="fp-spinner"></span>
            </div>
          {:else if triggers.length === 0}
            <div class="fp-result-empty">{t('table.triggersEmpty')}</div>
          {:else}
            <table class="fp-result-table fp-triggers" style="table-layout:auto">
              <thead>
                <tr>
                  <th>{t('table.triggerName')}</th>
                  <th>{t('table.triggerFunction')}</th>
                  <th>{t('table.triggerDefinition')}</th>
                  <th style="width:60px"></th>
                </tr>
              </thead>
              <tbody>
                {#each triggers as trigger (trigger.trigger_name)}
                  <tr>
                    <td><code style="font-size:12px;font-weight:600">{trigger.trigger_name}</code></td>
                    <td>
                      <code style="font-size:12px;color:var(--accent-11)">
                        {trigger.function_name || '-'}
                      </code>
                    </td>
                    <td>
                      <code style="font-size:11px;white-space:pre-wrap;word-break:break-all">
                        {trigger.definition}
                      </code>
                    </td>
                    <td style="text-align:center">
                      <Tip text={t('table.dropTriggerPreview')}>
                        <button
                          class="fp-icon-btn sm danger"
                          aria-label={t('table.dropTrigger')}
                          onclick={() => handleDropTrigger(trigger.trigger_name)}
                        >
                          <Icon name="trash" size={12} />
                        </button>
                      </Tip>
                    </td>
                  </tr>
                {/each}
              </tbody>
            </table>
          {/if}
        </div>
      {/if}
    {:else}
      <div
        class="fp-codeblock"
        style="flex:1;min-height:0;max-height:none;overflow:auto;margin:0;border-radius:0;border:none"
      >
        {#if loading}
          {t('common.loading')}
        {:else if indexes.length === 0}
          {t('table.indexesEmpty')}
        {:else}
          {indexes.map((item) => item.indexdef).join('\n\n')}
        {/if}
      </div>
    {/if}
  </div>
</div>

<Menu open={copyMenuOpen} x={copyMenuX} y={copyMenuY} onClose={() => (copyMenuOpen = false)}>
  <button class="fp-menu-item" onclick={copyStruct}>
    <Icon name={copiedStruct ? 'check' : 'copy'} size={13} />
    {t('table.copyStruct')}
  </button>
  <button class="fp-menu-item" onclick={copyNames}>
    <Icon name={copiedNames ? 'check' : 'copy'} size={13} />
    {t('table.copyNames')}
  </button>
</Menu>

<Dialog
  open={renameOpen}
  onClose={() => (renameOpen = false)}
  title={t('table.renameColumn')}
  description={t('table.renameColumnPrompt', {
    column: renameTarget ?? '',
    table: `${tab.schema}.${tab.table}`,
  })}
  width={520}
>
  <input
    class="fp-input"
    bind:this={renameInput}
    bind:value={renameValue}
    onkeydown={(event) => {
      if (event.key === 'Enter') {
        event.preventDefault();
        void confirmRename();
      }
    }}
  />
  {#snippet footer()}
    <button class="fp-btn ghost" onclick={() => (renameOpen = false)}>{t('common.cancel')}</button>
    <button
      class="fp-btn solid"
      disabled={!renameValue.trim() || renameValue.trim() === renameTarget}
      onclick={confirmRename}
    >
      {t('table.renameColumn')}
    </button>
  {/snippet}
</Dialog>

<Dialog
  open={createOpen}
  onClose={() => (createOpen = false)}
  title={t('table.triggerDialogTitle')}
  description={t('table.triggerDialogDescription')}
  width={560}
>
  <div style="display:flex;flex-direction:column;gap:12px">
    <div class="fp-field">
      <label for="trigger-name">{t('table.triggerNameLabel')}</label>
      <input
        id="trigger-name"
        class="fp-input"
        bind:value={newTriggerName}
        placeholder={t('table.triggerNamePlaceholder')}
      />
    </div>

    <div style="display:flex;gap:12px">
      <div class="fp-field" style="flex:1">
        <label for="trigger-timing">{t('table.timing')}</label>
        <select id="trigger-timing" class="fp-select" bind:value={newTriggerTiming}>
          <option value="BEFORE">{t('table.timingBefore')}</option>
          <option value="AFTER">{t('table.timingAfter')}</option>
          <option value="INSTEAD OF">{t('table.timingInsteadOf')}</option>
        </select>
      </div>
      <div class="fp-field" style="flex:1">
        <label for="trigger-level">{t('table.level')}</label>
        <select id="trigger-level" class="fp-select" bind:value={newTriggerLevel}>
          <option value="ROW">{t('table.levelRow')}</option>
          <option value="STATEMENT">{t('table.levelStatement')}</option>
        </select>
      </div>
    </div>

    <div class="fp-field">
      <span class="fp-label">{t('table.events')}</span>
      <div style="display:flex;gap:16px;flex-wrap:wrap">
        {#each TRIGGER_EVENTS as event (event)}
          <label class="fp-checkbox">
            <input
              type="checkbox"
              checked={newTriggerEvents[event]}
              onchange={(input) => (newTriggerEvents[event] = input.currentTarget.checked)}
            />
            <span>{event}</span>
          </label>
        {/each}
      </div>
    </div>

    <div class="fp-field">
      <label for="trigger-function">{t('table.triggerFunctionLabel')}</label>
      {#if dbFunctions.length === 0}
        <div class="fp-callout red">
          <Icon name="alert" size={14} />
          <span>{t('table.noFunctions')}</span>
        </div>
      {:else}
        <select id="trigger-function" class="fp-select" bind:value={newTriggerFunction}>
          {#each dbFunctions as fn (fn)}
            <option value={fn}>{fn}</option>
          {/each}
        </select>
      {/if}
    </div>

    <div class="fp-field">
      <span class="fp-label">{t('table.sqlPreview')}</span>
      <pre
        class="fp-codeblock"
        style="margin:0;max-height:160px;overflow:auto;white-space:pre-wrap;word-break:break-all">{triggerPreview}</pre>
    </div>
  </div>

  {#snippet footer()}
    <button class="fp-btn ghost" onclick={() => (createOpen = false)}>{t('common.cancel')}</button>
    <button class="fp-btn solid" disabled={!triggerSql} onclick={handleCreateTrigger}>
      {t('table.createTriggerPreview')}
    </button>
  {/snippet}
</Dialog>

<style>
  .fp-cols th,
  .fp-cols td,
  .fp-triggers th,
  .fp-triggers td {
    padding: 6px 10px;
  }
</style>
