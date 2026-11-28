<script lang="ts">
  import { onMount } from 'svelte';
  import Icon from './Icon.svelte';
  import Menu from './ui/Menu.svelte';
  import { bridge } from '@/lib/bridge';
  import { store } from '@/lib/store';
  import { dialectFor } from '@/lib/dialect';
  import { formatCompactNumber } from '@/lib/format';
  import { configOf, kindOf } from '@/stores/connections.svelte';
  import { te, t, tp } from '@/lib/i18n';
  import { saveTextFile } from '@/lib/exporters';
  import type { QueryResult, TableInfo } from '@/types';

  interface SchemaNode {
    name: string;
    expanded: boolean;
    loading: boolean;
    tables: TableInfo[];
  }

  interface DatabaseNode {
    name: string;
    expanded: boolean;
  }

  let {
    connectionId,
    onOpenTable,
    onOpenQueryTabWithSql,
  }: {
    connectionId: string;
    onOpenTable: (schema: string, table: string) => void;
    onOpenQueryTabWithSql?: (sql: string, title?: string) => void;
  } = $props();

  let schemas = $state<SchemaNode[]>([]);
  let databases = $state<DatabaseNode[]>([]);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let filter = $state('');
  let rowCounts = $state<Record<string, number>>({});
  let countsLoading = $state<Record<string, boolean>>({});
  let downloadingTables = $state<Set<string>>(new Set());

  let menuOpen = $state(false);
  let menuX = $state(0);
  let menuY = $state(0);
  let menuTable = $state<TableInfo | null>(null);

  let dialect = $derived(dialectFor(configOf(connectionId)?.driver ?? kindOf(connectionId)));
  let kind = $derived(dialect.kind);

  let showDatabases = $derived(databases.length > 1);

  let filteredSchemas = $derived.by(() => {
    const query = filter.trim().toLowerCase();
    if (!query || databases.some((database) => database.name.toLowerCase().includes(query))) {
      return schemas;
    }
    const out: SchemaNode[] = [];
    for (const schema of schemas) {
      const matchingTables = schema.tables.filter((table) =>
        table.table_name.toLowerCase().includes(query)
      );
      if (schema.name.toLowerCase().includes(query) || matchingTables.length > 0) {
        out.push({
          ...schema,
          expanded: true,
          tables: matchingTables.length > 0 ? matchingTables : schema.tables,
        });
      }
    }
    return out;
  });

  async function loadSchemas() {
    loading = true;
    error = null;
    let databaseNames: string[] = [];
    try {
      const databasesRes = await bridge.schema.databases(connectionId);
      if (databasesRes.ok) databaseNames = databasesRes.rows ?? [];
    } catch {
      // A database-level failure falls back to the schema list below.
    }
    const currentDatabase = configOf(connectionId)?.database ?? '';
    databases = databaseNames.map((name) => ({
      name,
      expanded: name === currentDatabase || (databaseNames.length === 1 && name === databaseNames[0]),
    }));
    if (databases.length > 1 && !databases.some((database) => database.expanded)) {
      databases[0].expanded = true;
    }
    const res = await bridge.schema.schemas(connectionId);
    if (!res.ok) {
      error = te(res.error) || t('explorer.loadSchemasFailed');
      loading = false;
      return;
    }
    const schemaList = res.rows ?? [];
    schemas = schemaList.map((name) => ({
      name,
      expanded: name === dialect.defaultSchema(configOf(connectionId) ?? undefined),
      loading: false,
      tables: [],
    }));
    loading = false;

    const autoSchema = dialect.defaultSchema(configOf(connectionId) ?? undefined);
    if (schemaList.includes(autoSchema)) {
      schemas = schemas.map((schema) =>
        schema.name === autoSchema ? { ...schema, loading: true } : schema
      );
      const tablesRes = await bridge.schema.tables(connectionId, autoSchema);
      schemas = schemas.map((schema) =>
        schema.name === autoSchema
          ? { ...schema, loading: false, tables: tablesRes.ok ? tablesRes.rows ?? [] : [] }
          : schema
      );
    }
  }

  function toggleDatabase(name: string) {
    databases = databases.map((database) => ({
      ...database,
      expanded: database.name === name ? !database.expanded : false,
    }));
  }

  async function toggle(name: string) {
    const target = schemas.find((schema) => schema.name === name);
    if (!target) return;
    const wasExpanded = target.expanded;
    schemas = schemas.map((schema) =>
      schema.name === name ? { ...schema, expanded: !schema.expanded } : schema
    );
    if (wasExpanded) return;

    if (target.tables.length === 0) {
      schemas = schemas.map((schema) =>
        schema.name === name ? { ...schema, loading: true } : schema
      );
      const res = await bridge.schema.tables(connectionId, name);
      schemas = schemas.map((schema) =>
        schema.name === name
          ? { ...schema, loading: false, tables: res.ok ? res.rows ?? [] : [] }
          : schema
      );
      if (!res.ok) return;
      await fetchCounts(name, res.rows ?? []);
    } else {
      const uncached = target.tables.filter((table) => {
        const key = `${name}.${table.table_name}`;
        return !(key in rowCounts) && !(key in countsLoading);
      });
      if (uncached.length > 0) await fetchCounts(name, uncached, true);
    }
  }

  async function fetchCounts(schema: string, tables: TableInfo[], onlyUncached = false) {
    if (kind === 'keyvalue') return;
    const capped = onlyUncached
      ? tables.filter((table) => {
          const key = `${schema}.${table.table_name}`;
          return !(key in rowCounts) && !(key in countsLoading);
        })
      : tables;
    if (capped.length === 0) return;
    const keys = capped.map((table) => `${schema}.${table.table_name}`);
    const nextLoading = { ...countsLoading };
    for (const key of keys) nextLoading[key] = true;
    countsLoading = nextLoading;

    const results = await Promise.all(
      capped.map((table) => bridge.schema.count(connectionId, schema, table.table_name))
    );
    const updates: Record<string, number> = {};
    for (let index = 0; index < capped.length; index += 1) {
      const res = results[index];
      if (res.ok && res.total !== undefined) updates[keys[index]] = res.total;
    }
    rowCounts = { ...rowCounts, ...updates };
    const afterLoading = { ...countsLoading };
    for (const key of keys) delete afterLoading[key];
    countsLoading = afterLoading;
  }

  function quoteRedisToken(value: string): string {
    return `"${value.replace(/\\/g, '\\\\').replace(/"/g, '\\"')}"`;
  }

  async function copyText(text: string): Promise<void> {
    try {
      await navigator.clipboard.writeText(text);
    } catch {
      alert(t('explorer.clipboardError'));
    }
  }

  function handleCopyFullName(schema: string, table: string) {
    const text =
      kind === 'keyvalue'
        ? table
        : kind === 'document'
          ? `${schema}.${table}`
          : dialect.quoteQualified(schema, table);
    void copyText(text);
  }

  function handleCopyAsSelect(schema: string, table: string) {
    void copyText(`SELECT * FROM ${dialect.quoteQualified(schema, table)} LIMIT 100;`);
  }

  async function handleDownloadJson(schema: string, table: string) {
    const key = `${schema}.${table}`;
    downloadingTables = new Set(downloadingTables).add(key);
    try {
      let result: QueryResult;
      if (kind === 'document') {
        result = await bridge.query.run(
          connectionId,
          JSON.stringify({
            database: schema,
            collection: table,
            operation: 'find',
            limit: 10000,
          })
        );
      } else {
        const sql = `SELECT * FROM ${dialect.quoteQualified(schema, table)} LIMIT 10000`;
        result = await bridge.query.run(connectionId, sql);
      }
      if (result.ok) {
        await saveTextFile(
          `${schema}.${table}.json`,
          JSON.stringify(result.rows, null, 2),
          'application/json;charset=utf-8'
        );
      } else {
        alert(te(result.error) || t('explorer.failedToLoadTableData'));
      }
    } catch (err) {
      alert(
        t('explorer.exportJsonError', {
          message: err instanceof Error ? err.message : String(err),
        })
      );
    } finally {
      const next = new Set(downloadingTables);
      next.delete(key);
      downloadingTables = next;
    }
  }

  function handleDeleteTable(schema: string, table: string) {
    if (kind === 'document') {
      const command = {
        database: schema,
        collection: table,
        operation: 'drop',
      };
      onOpenQueryTabWithSql?.(
        JSON.stringify(command, null, 2),
        t('explorer.dropTabTitle', { table })
      );
      return;
    }
    if (kind === 'keyvalue') {
      const sql = `-- ${t('sqlComments.dropKey', { key: table })}\nDEL ${quoteRedisToken(table)};`;
      onOpenQueryTabWithSql?.(sql, t('explorer.dropTabTitle', { table }));
      return;
    }
    const qualified = dialect.quoteQualified(schema, table);
    const sql = `-- ${t('sqlComments.droppingTable', { table })}\nBEGIN;\nDROP TABLE ${qualified};\nCOMMIT;`;
    onOpenQueryTabWithSql?.(sql, t('explorer.dropTabTitle', { table }));
  }

  async function handleRenameTable(schema: string, table: string) {
    const newName = prompt(
      t('explorer.renamePrompt', { table: `${schema}.${table}` }),
      table
    );
    if (!newName) return;
    const trimmed = newName.trim();
    if (!trimmed || trimmed === table) return;

    if (kind === 'document') {
      const command = {
        database: schema,
        collection: table,
        operation: 'rename',
        newName: trimmed,
      };
      onOpenQueryTabWithSql?.(
        JSON.stringify(command, null, 2),
        t('explorer.renameTabTitle', { table })
      );
      return;
    }
    if (kind === 'keyvalue') {
      const sql = `-- ${t('sqlComments.renameKey', { from: table, to: trimmed })}\nRENAME ${quoteRedisToken(table)} ${quoteRedisToken(trimmed)};`;
      onOpenQueryTabWithSql?.(sql, t('explorer.renameTabTitle', { table }));
      return;
    }

    const qualified = dialect.quoteQualified(schema, table);
    const sqlToRun = `-- ${t('sqlComments.renameTable', { from: `${schema}.${table}`, to: trimmed })}\nBEGIN;\nALTER TABLE ${qualified} RENAME TO ${dialect.quoteIdent(trimmed)};\nCOMMIT;`;

    await store.pushRenameHistory({
      id: `rn-${Date.now()}`,
      kind: 'table',
      schema,
      table: trimmed,
      oldName: table,
      newName: trimmed,
      renamedAt: Date.now(),
    });

    onOpenQueryTabWithSql?.(sqlToRun, t('explorer.renameTabTitle', { table }));
  }

  function openMenu(event: MouseEvent, table: TableInfo) {
    event.preventDefault();
    menuTable = table;
    menuX = event.clientX;
    menuY = event.clientY;
    menuOpen = true;
  }

  onMount(loadSchemas);
</script>

{#if loading}
  <div class="fp-row" style="padding:10px 14px;color:var(--gray-11)">
    <span class="fp-spinner"></span>
    <span class="fp-sublabel">{t('explorer.loadingSchemas')}</span>
  </div>
{:else if error}
  <div style="padding:12px">
    <div class="fp-error">{error}</div>
  </div>
{:else if schemas.length === 0}
  <div class="fp-empty-state">{t('explorer.noSchemas')}</div>
{:else}
  <div style="height:100%;display:flex;flex-direction:column;overflow:hidden">
    <div class="fp-tree-filter">
      <div class="fp-explorer-search" style="flex:none">
        <span class="fp-search-icon"><Icon name="search" size={13} /></span>
        <input
          class="fp-input sm"
          placeholder={t('explorer.filterPlaceholder')}
          bind:value={filter}
        />
      </div>
    </div>

    <div class="fp-tree-scroll">
      {#if showDatabases}
        {#each databases as database (database.name)}
          <div
            class="fp-tree-row"
            data-kind="schema"
            role="treeitem"
            tabindex="0"
            aria-selected={database.expanded}
            onclick={() => toggleDatabase(database.name)}
            onkeydown={(event) => {
              if (event.key === 'Enter' || event.key === ' ') {
                event.preventDefault();
                toggleDatabase(database.name);
              }
            }}
          >
            <Icon name={database.expanded ? 'chevron-down' : 'chevron-right'} size={12} />
            <Icon name="database" size={12} />
            <span style="flex:1;font-size:12.5px">{database.name}</span>
          </div>
          {#if database.expanded}
            {#each filteredSchemas.filter((schema) => schema.name === database.name) as schema (schema.name)}
              {@render tablesFor(schema)}
            {/each}
            {@render schemaTree([database.name])}
          {/if}
        {/each}
      {:else}
        {@render schemaTree([])}
      {/if}
    </div>

    {#snippet tablesFor(schema: SchemaNode)}
      <div class="fp-tree-children">
        {#if schema.tables.length === 0 && !schema.loading}
          <div style="padding:3px 8px" class="fp-sublabel">
            {kind === 'document'
              ? t('explorer.noCollections')
              : kind === 'keyvalue'
                ? t('explorer.noKeys')
                : t('explorer.noTables')}
          </div>
        {/if}
        {#each schema.tables as table (table.table_name)}
          {@const countKey = `${table.table_schema}.${table.table_name}`}
          {@const count = rowCounts[countKey]}
          {@const countIsLoading = countsLoading[countKey]}
          {@const isDownloading = downloadingTables.has(countKey)}
          <div
            class="fp-tree-row"
            data-kind="table"
            onclick={() => onOpenTable(table.table_schema, table.table_name)}
            oncontextmenu={(event) => openMenu(event, table)}
            role="treeitem"
            tabindex="0"
            aria-selected={false}
            onkeydown={(event) => {
              if (event.key === 'Enter' || event.key === ' ') {
                event.preventDefault();
                onOpenTable(table.table_schema, table.table_name);
              }
            }}
          >
            <Icon
              name={table.table_type === 'VIEW'
                ? 'eye'
                : table.table_type === 'COLLECTION'
                  ? 'file-text'
                  : table.table_type === 'KEY'
                    ? 'key'
                    : 'table'}
              size={12}
            />
            <span style="flex:1;overflow:hidden;text-overflow:ellipsis">{table.table_name}</span>
            {#if count !== undefined}
              <span class="fp-badge" title={tp('explorer.rowsTitle', count)}>
                {formatCompactNumber(count)}
              </span>
            {/if}
            {#if countIsLoading || isDownloading}
              <span class="fp-spinner" style="width:10px;height:10px;margin-left:4px"></span>
            {/if}
            <span class="fp-sublabel" style="margin-left:2px">
              {table.table_type === 'VIEW'
                ? t('common.view')
                : table.table_type === 'COLLECTION'
                  ? t('common.collection')
                  : table.table_type === 'KEY'
                    ? t('common.key')
                    : t('common.table')}
            </span>
          </div>
        {/each}
      </div>
    {/snippet}

    {#snippet schemaTree(skipNames: string[])}
      {#each filteredSchemas as schema (schema.name)}
        {#if !skipNames.includes(schema.name)}
          <div>
            <div
              class="fp-tree-row"
              data-kind="schema"
              role="treeitem"
              tabindex="0"
              aria-selected={schema.expanded}
              onclick={() => toggle(schema.name)}
              onkeydown={(event) => {
                if (event.key === 'Enter' || event.key === ' ') {
                  event.preventDefault();
                  void toggle(schema.name);
                }
              }}
            >
              <Icon name={schema.expanded ? 'chevron-down' : 'chevron-right'} size={12} />
              <span style="flex:1;font-size:12.5px">{schema.name}</span>
              {#if schema.loading}<span class="fp-spinner" style="width:11px;height:11px"></span>{/if}
            </div>
            {#if schema.expanded}
              {@render tablesFor(schema)}
            {/if}
          </div>
        {/if}
      {/each}
    {/snippet}
  </div>
{/if}

<Menu open={menuOpen} x={menuX} y={menuY} onClose={() => (menuOpen = false)}>
  {#if menuTable}
    {@const table = menuTable}
    {@const key = `${table.table_schema}.${table.table_name}`}
    <button
      class="fp-menu-item"
      onclick={() => {
        menuOpen = false;
        handleCopyFullName(table.table_schema, table.table_name);
      }}
    >
      <Icon name="copy" size={13} /> {t('explorer.copyFullName')}
    </button>
    <button
      class="fp-menu-item"
      onclick={() => {
        menuOpen = false;
        void copyText(table.table_name);
      }}
    >
      <Icon name="code" size={13} />
      {kind === 'document'
        ? t('explorer.copyCollectionName')
        : kind === 'keyvalue'
          ? t('explorer.copyKeyName')
          : t('explorer.copyTableName')}
    </button>
    {#if kind === 'sql'}
      <button
        class="fp-menu-item"
        onclick={() => {
          menuOpen = false;
          handleCopyAsSelect(table.table_schema, table.table_name);
        }}
      >
        <Icon name="code" size={13} /> {t('explorer.copyAsSelect')}
      </button>
    {/if}
    {#if kind !== 'keyvalue'}
      <div class="fp-menu-sep"></div>
      <button
        class="fp-menu-item"
        disabled={downloadingTables.has(key)}
        onclick={() => {
          menuOpen = false;
          handleDownloadJson(table.table_schema, table.table_name);
        }}
      >
        <Icon name="download" size={13} /> {t('explorer.downloadJson')}
      </button>
    {/if}
    <div class="fp-menu-sep"></div>
    <button
      class="fp-menu-item"
      onclick={() => {
        menuOpen = false;
        handleRenameTable(table.table_schema, table.table_name);
      }}
    >
      <Icon name="edit" size={13} />
      {kind === 'document'
        ? t('explorer.renameCollection')
        : kind === 'keyvalue'
          ? t('explorer.renameKey')
          : t('explorer.renameTable')}
    </button>
    <button
      class="fp-menu-item danger"
      onclick={() => {
        menuOpen = false;
        handleDeleteTable(table.table_schema, table.table_name);
      }}
    >
      <Icon name="trash" size={13} />
      {kind === 'document'
        ? t('explorer.dropCollection')
        : kind === 'keyvalue'
          ? t('explorer.deleteKey')
          : t('explorer.dropTable')}
    </button>
  {/if}
</Menu>
