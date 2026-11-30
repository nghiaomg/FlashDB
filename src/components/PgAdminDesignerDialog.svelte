<script lang="ts">
  import Dialog from './ui/Dialog.svelte';
  import { bridge } from '@/lib/bridge';
  import { t, tp, te } from '@/lib/i18n';
  import type { QueryResult } from '@/types';
  import {
    PG_CATALOG_KINDS,
    PG_INDEX_METHODS,
    PG_MAINTENANCE_OPERATIONS,
    PG_PRIVILEGES,
    PG_REFERENTIAL_ACTIONS,
    buildAlterTableDdl,
    buildCreateIndexDdl,
    buildCreateTableDdl,
    buildForeignKeyClause,
    buildPgCatalogQuery,
    buildPgGrantSql,
    buildPgMaintenanceSql,
    buildPgObjectActionSql,
    buildPgTableHealthQuery,
    parsePgTableHealth,
    type PgCatalogKind,
    type PgIndexMethod,
    type PgMaintenanceOperation,
    type PgPrivilege,
    type PgReferentialAction,
    type PgTableHealth,
  } from '@/lib/pgAdminSuite';

  type WorkspaceTab = 'ddl' | 'objects' | 'acl' | 'maintenance';
  type DdlMode = 'table' | 'alter' | 'index' | 'fk';

  interface ColumnDraft {
    name: string;
    dataType: string;
    notNull: boolean;
    defaultValue: string;
    primaryKey: boolean;
    unique: boolean;
    check: string;
  }

  interface ForeignKeyDraft {
    name: string;
    columns: string;
    refSchema: string;
    refTable: string;
    refColumns: string;
    onDelete: PgReferentialAction;
    onUpdate: PgReferentialAction;
  }

  let {
    open = false,
    connectionId,
    schema = 'public',
    table = '',
    onClose,
  }: {
    open: boolean;
    connectionId: string;
    schema?: string;
    table?: string;
    onClose: () => void;
  } = $props();

  const DATA_TYPES = [
    'BIGINT',
    'BOOLEAN',
    'DATE',
    'INTEGER',
    'JSONB',
    'NUMERIC',
    'TEXT',
    'TIMESTAMPTZ',
    'UUID',
    'VARCHAR(255)',
  ];
  const MAINTENANCE_LABEL = 'maintenance'.toUpperCase();
  const WITH_GRANT_LABEL = 'with grant option'.toUpperCase();
  const ON_DELETE_LABEL = 'on delete'.toUpperCase();
  const ON_UPDATE_LABEL = 'on update'.toUpperCase();

  function blankColumn(): ColumnDraft {
    return {
      name: '',
      dataType: 'TEXT',
      notNull: false,
      defaultValue: '',
      primaryKey: false,
      unique: false,
      check: '',
    };
  }

  function blankForeignKey(): ForeignKeyDraft {
    return {
      name: '',
      columns: '',
      refSchema: 'public',
      refTable: '',
      refColumns: '',
      onDelete: PG_REFERENTIAL_ACTIONS[0],
      onUpdate: PG_REFERENTIAL_ACTIONS[0],
    };
  }

  function splitList(value: string): string[] {
    return value
      .split(',')
      .map((part) => part.trim())
      .filter(Boolean);
  }

  function kindLabel(kind: PgCatalogKind): string {
    if (kind === 'functions') return t('table.triggerFunction');
    if (kind === 'triggers') return t('table.triggers');
    return kind.toUpperCase();
  }

  function operationLabel(operation: PgMaintenanceOperation): string {
    if (operation === 'vacuum_analyze') {
      return 'VACUUM (' + 'verbose'.toUpperCase() + ', ' + 'ANALYZE' + ')';
    }
    if (operation === 'vacuum_full') {
      return 'VACUUM (' + 'full'.toUpperCase() + ', ' + 'verbose'.toUpperCase() + ', ' + 'ANALYZE' + ')';
    }
    return operation.toUpperCase();
  }

  function formatCell(value: unknown): string {
    if (value === undefined || value === null) return t('common.null');
    return String(value);
  }

  let activeTab = $state<WorkspaceTab>('ddl');
  let ddlMode = $state<DdlMode>('table');
  let tableSchema = $state('');
  let tableName = $state('');
  let columns = $state<ColumnDraft[]>([blankColumn()]);
  let alterDropColumns = $state('');
  let alterSetNotNull = $state('');
  let alterDropNotNull = $state('');
  let indexName = $state('');
  let indexColumns = $state('');
  let indexExpressions = $state('');
  let indexMethod = $state<PgIndexMethod>('btree');
  let indexUnique = $state(false);
  let indexConcurrent = $state(false);
  let indexWhere = $state('');
  let foreignKey = $state<ForeignKeyDraft>(blankForeignKey());

  let objectKind = $state<PgCatalogKind>('functions');
  let objectSchema = $state('');
  let objectName = $state('');
  let objectValue = $state('0');
  let concurrentRefresh = $state(false);
  let extensionMode = $state<'create' | 'drop'>('create');
  let extensionCascade = $state(false);

  let role = $state('');
  let aclSchema = $state('');
  let aclTable = $state('');
  let privileges = $state<PgPrivilege[]>(['SELECT']);
  let aclMode = $state<'grant' | 'revoke'>('grant');
  let grantOption = $state(false);
  let aclCascade = $state(false);

  let maintSchema = $state('');
  let maintTable = $state('');
  let maintOperation = $state<PgMaintenanceOperation>('vacuum_analyze');

  let result = $state<QueryResult | null>(null);
  let catalogRows = $state<Record<string, unknown>[]>([]);
  let healthRows = $state<PgTableHealth[]>([]);
  let busy = $state(false);

  $effect(() => {
    if (!open) return;
    tableSchema = schema;
    tableName = table;
    objectSchema = schema;
    aclSchema = schema;
    aclTable = table;
    maintSchema = schema;
    maintTable = table;
  });

  let catalogSql = $derived(buildPgCatalogQuery(objectKind, objectSchema));
  let healthQuery = $derived(buildPgTableHealthQuery(maintSchema));

  function columnSpecs(): ColumnDraft[] {
    return columns
      .filter((column) => column.name.trim().length > 0)
      .map((column) => ({
        name: column.name,
        dataType: column.dataType,
        notNull: column.notNull,
        defaultValue: column.defaultValue,
        primaryKey: column.primaryKey,
        unique: column.unique,
        check: column.check,
      }));
  }

  function objectActionSql(): string {
    const name = objectName.trim();
    if (objectKind === 'matviews') {
      return buildPgObjectActionSql({
        kind: 'matviews',
        action: 'refresh',
        schema: objectSchema,
        name,
        concurrently: concurrentRefresh,
      });
    }
    if (objectKind === 'sequences') {
      return buildPgObjectActionSql({
        kind: 'sequences',
        action: 'setval',
        schema: objectSchema,
        name,
        value: objectValue.trim(),
      });
    }
    return buildPgObjectActionSql({
      kind: 'extensions',
      action: extensionMode,
      name,
      schema: objectSchema,
      cascade: extensionCascade,
    });
  }

  function currentSql(): string {
    try {
      if (activeTab === 'ddl') {
        if (ddlMode === 'table') {
          return buildCreateTableDdl({
            schema: tableSchema,
            name: tableName,
            columns: columnSpecs(),
          });
        }
        if (ddlMode === 'alter') {
          return buildAlterTableDdl({
            schema: tableSchema,
            name: tableName,
            addColumns: columnSpecs(),
            dropColumns: splitList(alterDropColumns),
            setNotNull: splitList(alterSetNotNull),
            dropNotNull: splitList(alterDropNotNull),
          });
        }
        if (ddlMode === 'index') {
          return buildCreateIndexDdl({
            schema: tableSchema,
            table: tableName,
            name: indexName,
            columns: splitList(indexColumns),
            expressions: splitList(indexExpressions),
            method: indexMethod,
            unique: indexUnique,
            concurrently: indexConcurrent,
            where: indexWhere,
          });
        }
        return `${buildAlterTableDdl({
          schema: tableSchema,
          name: tableName,
          addForeignKeys: [
            {
              name: foreignKey.name,
              columns: splitList(foreignKey.columns),
              refSchema: foreignKey.refSchema,
              refTable: foreignKey.refTable,
              refColumns: splitList(foreignKey.refColumns),
              onDelete: foreignKey.onDelete,
              onUpdate: foreignKey.onUpdate,
            },
          ],
        })}`;
      }
      if (activeTab === 'objects') {
        if (
          objectKind === 'matviews' ||
          objectKind === 'sequences' ||
          objectKind === 'extensions'
        ) {
          return objectActionSql();
        }
        return catalogSql;
      }
      if (activeTab === 'acl') {
        return buildPgGrantSql({
          role,
          schema: aclSchema,
          table: aclTable,
          privileges,
          mode: aclMode,
          withGrantOption: grantOption,
          cascade: aclCascade,
        });
      }
      return buildPgMaintenanceSql(maintSchema, maintTable, maintOperation);
    } catch {
      return '';
    }
  }

  let sqlPreview = $derived(currentSql());
  let resultColumns = $derived(
    result && result.ok && result.rows.length > 0 ? Object.keys(result.rows[0]) : []
  );
  let catalogColumns = $derived(
    catalogRows.length > 0 ? Object.keys(catalogRows[0]) : []
  );

  async function execute(
    sql: string,
    target: 'result' | 'catalog' | 'health' = 'result'
  ): Promise<void> {
    if (!sql.trim() || busy) return;
    busy = true;
    try {
      const response = await bridge.query.run(connectionId, sql);
      result = response;
      if (response.ok && target === 'catalog') catalogRows = response.rows;
      if (response.ok && target === 'health') healthRows = parsePgTableHealth(response.rows);
    } catch (error) {
      result = {
        ok: false,
        error: error instanceof Error ? error.message : String(error),
      };
    } finally {
      busy = false;
    }
  }

  function togglePrivilege(privilege: PgPrivilege): void {
    privileges = privileges.includes(privilege)
      ? privileges.filter((item) => item !== privilege)
      : [...privileges, privilege];
  }
</script>

<Dialog {open} onClose={onClose} title="pgAdmin" width={1040}>
  <div class="pg-wrap">
    <div class="fp-tabnav pg-tabs" role="tablist" aria-label="DDL">
      <button
        type="button"
        role="tab"
        aria-selected={activeTab === 'ddl'}
        data-active={activeTab === 'ddl' ? 'true' : 'false'}
        onclick={() => (activeTab = 'ddl')}>DDL</button
      >
      <button
        type="button"
        role="tab"
        aria-selected={activeTab === 'objects'}
        data-active={activeTab === 'objects' ? 'true' : 'false'}
        onclick={() => (activeTab = 'objects')}>{t('backupRestore.objects')}</button
      >
      <button
        type="button"
        role="tab"
        aria-selected={activeTab === 'acl'}
        data-active={activeTab === 'acl' ? 'true' : 'false'}
        onclick={() => (activeTab = 'acl')}>ACL</button
      >
      <button
        type="button"
        role="tab"
        aria-selected={activeTab === 'maintenance'}
        data-active={activeTab === 'maintenance' ? 'true' : 'false'}
        onclick={() => (activeTab = 'maintenance')}>{MAINTENANCE_LABEL}</button
      >
    </div>

    {#if activeTab === 'ddl'}
      <div class="pg-segments">
        <button
          type="button"
          class="fp-btn xs"
          data-active={ddlMode === 'table' ? 'true' : 'false'}
          onclick={() => (ddlMode = 'table')}>{t('common.table')}</button
        >
        <button
          type="button"
          class="fp-btn xs"
          data-active={ddlMode === 'alter' ? 'true' : 'false'}
          onclick={() => (ddlMode = 'alter')}>ALTER</button
        >
        <button
          type="button"
          class="fp-btn xs"
          data-active={ddlMode === 'index' ? 'true' : 'false'}
          onclick={() => (ddlMode = 'index')}>{t('table.indexes')}</button
        >
        <button
          type="button"
          class="fp-btn xs"
          data-active={ddlMode === 'fk' ? 'true' : 'false'}
          onclick={() => (ddlMode = 'fk')}>FK</button
        >
      </div>

      <div class="pg-form">
        <div class="fp-field">
          <label for="pg-ddl-schema">{t('snippets.folders.schema')}</label>
          <input id="pg-ddl-schema" class="fp-input sm" bind:value={tableSchema} />
        </div>
        <div class="fp-field">
          <label for="pg-ddl-table">{t('common.table')}</label>
          <input id="pg-ddl-table" class="fp-input sm" bind:value={tableName} />
        </div>
      </div>

      {#if ddlMode === 'table' || ddlMode === 'alter'}
        <div class="pg-section-title">{t('table.columns')}</div>
        <div class="pg-columns">
          {#each columns as column, index (index)}
            <div class="pg-column-row">
              <input
                class="fp-input sm"
                bind:value={column.name}
                aria-label={t('common.name')}
              />
              <select class="fp-select sm" bind:value={column.dataType} aria-label={t('common.type')}>
                {#each DATA_TYPES as dataType (dataType)}
                  <option value={dataType}>{dataType}</option>
                {/each}
              </select>
              <input
                class="fp-input sm"
                bind:value={column.defaultValue}
                aria-label={t('common.default')}
                placeholder={t('common.default')}
              />
              <label class="pg-check" title={t('common.primaryKey')}>
                <input type="checkbox" bind:checked={column.primaryKey} />
                {t('common.primaryKey')}
              </label>
              <label class="pg-check" title={t('common.notNull')}>
                <input type="checkbox" bind:checked={column.notNull} />
                {t('common.notNull')}
              </label>
              <label class="pg-check" title="UNIQUE">
                <input type="checkbox" bind:checked={column.unique} />
                UNIQUE
              </label>
              <input
                class="fp-input sm"
                bind:value={column.check}
                aria-label="CHECK"
                placeholder="CHECK"
              />
              <button
                type="button"
                class="fp-btn xs ghost"
                aria-label={t('common.clear')}
                onclick={() => (columns = columns.filter((_, i) => i !== index))}>×</button
              >
            </div>
          {/each}
        </div>
        <button type="button" class="fp-btn sm" onclick={() => (columns = [...columns, blankColumn()])}>
          {t('data.addRow')}
        </button>

        {#if ddlMode === 'alter'}
          <div class="pg-form">
            <div class="fp-field">
              <label for="pg-alter-drop">DROP COLUMN</label>
              <input id="pg-alter-drop" class="fp-input sm" bind:value={alterDropColumns} />
            </div>
            <div class="fp-field">
              <label for="pg-alter-setnn">SET NOT NULL</label>
              <input id="pg-alter-setnn" class="fp-input sm" bind:value={alterSetNotNull} />
            </div>
            <div class="fp-field">
              <label for="pg-alter-dropnn">DROP NOT NULL</label>
              <input id="pg-alter-dropnn" class="fp-input sm" bind:value={alterDropNotNull} />
            </div>
          </div>
        {/if}
      {:else if ddlMode === 'index'}
        <div class="pg-form">
          <div class="fp-field">
            <label for="pg-index-name">{t('common.name')}</label>
            <input id="pg-index-name" class="fp-input sm" bind:value={indexName} />
          </div>
          <div class="fp-field">
            <label for="pg-index-method">{t('common.type')}</label>
            <select id="pg-index-method" class="fp-select sm" bind:value={indexMethod}>
              {#each PG_INDEX_METHODS as method (method)}
                <option value={method}>{method.toUpperCase()}</option>
              {/each}
            </select>
          </div>
          <div class="fp-field">
            <label for="pg-index-columns">{t('table.columns')}</label>
            <input id="pg-index-columns" class="fp-input sm" bind:value={indexColumns} />
          </div>
          <div class="fp-field">
            <label for="pg-index-expressions">{t('common.sql')}</label>
            <input id="pg-index-expressions" class="fp-input sm" bind:value={indexExpressions} />
          </div>
          <div class="fp-field">
            <label for="pg-index-where">WHERE</label>
            <input id="pg-index-where" class="fp-input sm" bind:value={indexWhere} />
          </div>
          <div class="pg-checks">
            <label class="pg-check"><input type="checkbox" bind:checked={indexUnique} /> UNIQUE</label>
            <label class="pg-check"
              ><input type="checkbox" bind:checked={indexConcurrent} /> CONCURRENTLY</label
            >
          </div>
        </div>
      {:else}
        <div class="pg-form">
          <div class="fp-field">
            <label for="pg-fk-name">{t('common.name')}</label>
            <input id="pg-fk-name" class="fp-input sm" bind:value={foreignKey.name} />
          </div>
          <div class="fp-field">
            <label for="pg-fk-columns">{t('table.columns')}</label>
            <input id="pg-fk-columns" class="fp-input sm" bind:value={foreignKey.columns} />
          </div>
          <div class="fp-field">
            <label for="pg-fk-ref-schema">{t('snippets.folders.schema')}</label>
            <input id="pg-fk-ref-schema" class="fp-input sm" bind:value={foreignKey.refSchema} />
          </div>
          <div class="fp-field">
            <label for="pg-fk-ref-table">{t('common.table')}</label>
            <input id="pg-fk-ref-table" class="fp-input sm" bind:value={foreignKey.refTable} />
          </div>
          <div class="fp-field">
            <label for="pg-fk-ref-columns">REFERENCES</label>
            <input id="pg-fk-ref-columns" class="fp-input sm" bind:value={foreignKey.refColumns} />
          </div>
          <div class="fp-field">
            <label for="pg-fk-delete">{ON_DELETE_LABEL}</label>
            <select id="pg-fk-delete" class="fp-select sm" bind:value={foreignKey.onDelete}>
              {#each PG_REFERENTIAL_ACTIONS as action (action)}
                <option value={action}>{action}</option>
              {/each}
            </select>
          </div>
          <div class="fp-field">
            <label for="pg-fk-update">{ON_UPDATE_LABEL}</label>
            <select id="pg-fk-update" class="fp-select sm" bind:value={foreignKey.onUpdate}>
              {#each PG_REFERENTIAL_ACTIONS as action (action)}
                <option value={action}>{action}</option>
              {/each}
            </select>
          </div>
        </div>
      {/if}
    {:else if activeTab === 'objects'}
      <div class="pg-segments">
        {#each PG_CATALOG_KINDS as kind (kind)}
          <button
            type="button"
            class="fp-btn xs"
            data-active={objectKind === kind ? 'true' : 'false'}
            onclick={() => (objectKind = kind)}>{kindLabel(kind)}</button
          >
        {/each}
      </div>
      <div class="pg-form">
        <div class="fp-field">
          <label for="pg-object-schema">{t('snippets.folders.schema')}</label>
          <input id="pg-object-schema" class="fp-input sm" bind:value={objectSchema} />
        </div>
        <div class="fp-field pg-inline-action">
          <button type="button" class="fp-btn sm" disabled={busy} onclick={() => execute(catalogSql, 'catalog')}>
            {t('common.refresh')}
          </button>
        </div>
      </div>
      <div class="pg-preview compact">
        <div class="pg-preview-head"><span>{t('common.sql')}</span></div>
        <pre class="pg-sql">{catalogSql}</pre>
      </div>
      {#if catalogRows.length > 0}
        <div class="pg-table-scroll">
          <table class="pg-grid">
            <thead>
              <tr>
                {#each catalogColumns as column (column)}<th>{column}</th>{/each}
              </tr>
            </thead>
            <tbody>
              {#each catalogRows as row, index (index)}
                <tr>
                  {#each catalogColumns as column (column)}<td>{formatCell(row[column])}</td>{/each}
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}

      {#if objectKind === 'matviews' || objectKind === 'sequences' || objectKind === 'extensions'}
        <div class="pg-section-title">{t('diagnostics.actions')}</div>
        <div class="pg-form">
          <div class="fp-field">
            <label for="pg-object-name">{t('common.name')}</label>
            <input id="pg-object-name" class="fp-input sm" bind:value={objectName} />
          </div>
          {#if objectKind === 'sequences'}
            <div class="fp-field">
              <label for="pg-object-value">setval</label>
              <input id="pg-object-value" class="fp-input sm" bind:value={objectValue} />
            </div>
          {:else if objectKind === 'extensions'}
            <div class="fp-field">
              <label for="pg-extension-mode">{t('common.type')}</label>
              <select id="pg-extension-mode" class="fp-select sm" bind:value={extensionMode}>
                <option value="create">CREATE</option>
                <option value="drop">DROP</option>
              </select>
            </div>
            <div class="pg-checks">
              <label class="pg-check"
                ><input type="checkbox" bind:checked={extensionCascade} /> CASCADE</label
              >
            </div>
          {:else}
            <div class="pg-checks">
              <label class="pg-check"
                ><input type="checkbox" bind:checked={concurrentRefresh} /> CONCURRENTLY</label
              >
            </div>
          {/if}
        </div>
      {/if}
    {:else if activeTab === 'acl'}
      <div class="pg-form">
        <div class="fp-field">
          <label for="pg-acl-role">{t('connectionDialog.user')}</label>
          <input id="pg-acl-role" class="fp-input sm" bind:value={role} />
        </div>
        <div class="fp-field">
          <label for="pg-acl-schema">{t('snippets.folders.schema')}</label>
          <input id="pg-acl-schema" class="fp-input sm" bind:value={aclSchema} />
        </div>
        <div class="fp-field">
          <label for="pg-acl-table">{t('common.table')}</label>
          <input id="pg-acl-table" class="fp-input sm" bind:value={aclTable} />
        </div>
        <div class="fp-field">
          <label for="pg-acl-mode">{t('common.type')}</label>
          <select id="pg-acl-mode" class="fp-select sm" bind:value={aclMode}>
            <option value="grant">GRANT</option>
            <option value="revoke">REVOKE</option>
          </select>
        </div>
      </div>
      <div class="pg-section-title">{t('common.type')}</div>
      <div class="pg-privileges">
        {#each PG_PRIVILEGES as privilege (privilege)}
          <label class="pg-check">
            <input
              type="checkbox"
              checked={privileges.includes(privilege)}
              onchange={() => togglePrivilege(privilege)}
            />
            {privilege}
          </label>
        {/each}
      </div>
      <div class="pg-checks">
        <label class="pg-check"
          ><input type="checkbox" bind:checked={grantOption} /> {WITH_GRANT_LABEL}</label
        >
        <label class="pg-check"><input type="checkbox" bind:checked={aclCascade} /> CASCADE</label>
      </div>
    {:else}
      <div class="pg-form">
        <div class="fp-field">
          <label for="pg-maint-schema">{t('snippets.folders.schema')}</label>
          <input id="pg-maint-schema" class="fp-input sm" bind:value={maintSchema} />
        </div>
        <div class="fp-field">
          <label for="pg-maint-table">{t('common.table')}</label>
          <input id="pg-maint-table" class="fp-input sm" bind:value={maintTable} />
        </div>
        <div class="fp-field">
          <label for="pg-maint-op">{t('common.type')}</label>
          <select id="pg-maint-op" class="fp-select sm" bind:value={maintOperation}>
            {#each PG_MAINTENANCE_OPERATIONS as operation (operation)}
              <option value={operation}>{operationLabel(operation)}</option>
            {/each}
          </select>
        </div>
        <div class="fp-field pg-inline-action">
          <button type="button" class="fp-btn sm" disabled={busy} onclick={() => execute(healthQuery, 'health')}>
            {t('common.refresh')}
          </button>
        </div>
      </div>
      <div class="pg-section-title">{t('diagnostics.tablesSizeTitle')}</div>
      {#if healthRows.length > 0}
        <div class="pg-table-scroll">
          <table class="pg-grid">
            <thead>
              <tr>
                <th>{t('snippets.folders.schema')}</th>
                <th>{t('common.table')}</th>
                <th>MB</th>
                <th>{t('table.indexes')}</th>
                <th>%</th>
                <th>VACUUM</th>
              </tr>
            </thead>
            <tbody>
              {#each healthRows as health (health.schema + '.' + health.table)}
                <tr>
                  <td>{health.schema}</td>
                  <td>{health.table}</td>
                  <td>{health.totalMb}</td>
                  <td>{health.indexMb}</td>
                  <td>{health.bloatPct}</td>
                  <td>{health.needsVacuum ? 'YES' : 'NO'}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
    {/if}

    <div class="pg-preview">
      <div class="pg-preview-head">
        <span>{t('table.sqlPreview')}</span>
        <button
          type="button"
          class="fp-btn sm solid"
          disabled={!sqlPreview || busy}
          onclick={() => execute(sqlPreview)}
        >
          {busy ? t('query.running') : t('query.run')}
        </button>
      </div>
      <pre class="pg-sql">{sqlPreview || t('common.noItems')}</pre>
    </div>

    {#if result}
      <div class="pg-result">
        {#if result.ok}
          <div class="pg-note">{tp('common.rows', result.rowCount)}</div>
          {#if resultColumns.length > 0}
            <div class="pg-table-scroll">
              <table class="pg-grid">
                <thead>
                  <tr>
                    {#each resultColumns as column (column)}<th>{column}</th>{/each}
                  </tr>
                </thead>
                <tbody>
                  {#each result.rows as row, index (index)}
                    <tr>
                      {#each resultColumns as column (column)}<td>{formatCell(row[column])}</td>{/each}
                    </tr>
                  {/each}
                </tbody>
              </table>
            </div>
          {/if}
        {:else}
          <div class="pg-error">{te(result.error) || t('common.unknownError')}</div>
        {/if}
      </div>
    {/if}
  </div>
</Dialog>

<style>
  .pg-wrap {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .pg-tabs {
    border-bottom: 1px solid var(--gray-a5);
    gap: 6px;
  }
  .pg-segments {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .pg-segments [data-active='true'] {
    background: var(--accent-a3);
    color: var(--accent-11);
    border-color: var(--accent-a6);
  }
  .pg-form {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 10px 14px;
  }
  .pg-inline-action {
    display: flex;
    align-items: flex-end;
  }
  .pg-section-title {
    font-size: 12px;
    font-weight: 600;
    color: var(--gray-11);
    border-bottom: 1px solid var(--gray-a4);
    padding-bottom: 4px;
  }
  .pg-columns {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .pg-column-row {
    display: grid;
    grid-template-columns: 1.1fr 1fr 1fr auto auto auto 1fr auto;
    gap: 6px;
    align-items: center;
  }
  .pg-checks,
  .pg-privileges {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 12px;
  }
  .pg-check {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: 12px;
    white-space: nowrap;
    color: var(--gray-12);
  }
  .pg-preview {
    border: 1px solid var(--gray-a5);
    border-radius: 6px;
    background: var(--gray-a2);
    overflow: hidden;
  }
  .pg-preview-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 6px 10px;
    border-bottom: 1px solid var(--gray-a4);
    font-size: 12px;
    color: var(--gray-11);
  }
  .pg-sql {
    margin: 0;
    padding: 10px;
    font-size: 12px;
    line-height: 1.5;
    white-space: pre-wrap;
    word-break: break-word;
    color: var(--gray-12);
  }
  .pg-table-scroll {
    max-height: 220px;
    overflow: auto;
    border: 1px solid var(--gray-a5);
    border-radius: 6px;
  }
  .pg-grid {
    width: 100%;
    border-collapse: collapse;
    font-size: 12px;
  }
  .pg-grid th,
  .pg-grid td {
    text-align: left;
    padding: 6px 8px;
    border-bottom: 1px solid var(--gray-a4);
    white-space: nowrap;
  }
  .pg-grid th {
    position: sticky;
    top: 0;
    background: var(--gray-a2);
    color: var(--gray-11);
    font-weight: 600;
  }
  .pg-note {
    font-size: 12px;
    color: var(--gray-11);
  }
  .pg-error {
    font-size: 12px;
    color: var(--red-11, var(--gray-11));
  }
</style>
