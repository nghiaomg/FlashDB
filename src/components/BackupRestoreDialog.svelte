<script lang="ts">
  import Dialog from './ui/Dialog.svelte';
  import Icon from './Icon.svelte';
  import { bridge } from '@/lib/bridge';
  import { te, t, tp } from '@/lib/i18n';
  import {
    getSupportedBackupFormats,
    planRestore,
    serializeBackup,
    type BackupFormat,
    type BackupMode,
    type BackupObject,
    type EngineId,
    type RestorePlan,
  } from '@/lib/backup';
  import type { ConnectionConfig } from '@/types';

  let {
    open,
    onClose,
    connectionId,
    connection,
  }: {
    open: boolean;
    onClose: () => void;
    connectionId: string;
    connection: ConnectionConfig | null;
  } = $props();

  let tab = $state<'backup' | 'restore'>('backup');
  let format = $state<BackupFormat>('sql');
  let mode = $state<BackupMode>('full');
  let includeDrop = $state(false);
  let maxRows = $state(1000);
  let objects = $state<BackupObject[]>([]);
  let selected = $state<string[]>([]);
  let loadingObjects = $state(false);
  let busy = $state(false);
  let message = $state('');
  let restoreText = $state('');
  let plan = $state<RestorePlan | null>(null);
  let confirmed = $state(false);
  let progress = $state({ done: 0, total: 0 });

  const engine = $derived<EngineId>(connection?.driver ?? 'postgres');
  const formats = $derived(getSupportedBackupFormats(engine));

  function objectKey(object: BackupObject): string {
    return object.schema ? `${object.schema}.${object.name}` : object.name;
  }

  function reset() {
    tab = 'backup';
    format = formats.includes('sql') ? 'sql' : 'json';
    mode = 'full';
    includeDrop = false;
    maxRows = 1000;
    objects = [];
    selected = [];
    message = '';
    restoreText = '';
    plan = null;
    confirmed = false;
    progress = { done: 0, total: 0 };
  }

  $effect(() => {
    if (!open) return;
    reset();
    void loadObjects();
  });

  async function loadObjects() {
    if (!connectionId) return;
    loadingObjects = true;
    try {
      const schemasRes = await bridge.schema.schemas(connectionId);
      const collected: BackupObject[] = [];
      for (const schema of schemasRes.ok ? schemasRes.rows ?? [] : []) {
        const tablesRes = await bridge.schema.tables(connectionId, schema);
        for (const info of tablesRes.rows ?? []) {
          const [columnsRes, primaryKeysRes, indexesRes, previewRes] = await Promise.all([
            bridge.schema.columns(connectionId, schema, info.table_name),
            bridge.schema.primaryKeys(connectionId, schema, info.table_name),
            bridge.schema.indexes(connectionId, schema, info.table_name),
            bridge.schema.preview(connectionId, schema, info.table_name, maxRows),
          ]);
          const columns = (columnsRes.rows ?? []).map((column) => ({
            name: column.column_name,
            dataType: column.data_type,
            isNullable: column.is_nullable,
            columnDefault: column.column_default,
            dataTypeID: 0,
          }));
          const rows = previewRes.ok ? previewRes.rows ?? [] : [];
          collected.push({
            name: info.table_name,
            schema,
            kind:
              engine === 'mongodb'
                ? 'collection'
                : engine === 'redis'
                  ? 'key'
                  : info.table_type === 'VIEW'
                    ? 'view'
                    : 'table',
            columns: mode === 'data-only' ? undefined : columns,
            primaryKeys:
              mode === 'data-only' ? undefined : (primaryKeysRes.rows ?? []).map((pk) => pk.column_name),
            indexes:
              mode === 'data-only'
                ? undefined
                : (indexesRes.rows ?? []).map((index) => ({
                    indexname: index.indexname,
                    indexdef: index.indexdef,
                  })),
            ...(engine === 'mongodb' ? { documents: rows } : { rows }),
          });
        }
      }
      objects = collected;
      selected = collected.map(objectKey);
    } catch (error) {
      message = t('backupRestore.loadFailed', {
        error: error instanceof Error ? error.message : String(error),
      });
    } finally {
      loadingObjects = false;
    }
  }

  function toggleObject(key: string) {
    selected = selected.includes(key) ? selected.filter((item) => item !== key) : [...selected, key];
  }

  async function exportBackup() {
    busy = true;
    message = '';
    try {
      const text = serializeBackup(
        { engine, objects, createdAt: new Date().toISOString() },
        {
          engine,
          format,
          mode,
          includeDrop,
          selectedObjects: selected,
          maxRowsPerObject: Math.max(0, Math.floor(Number(maxRows) || 0)),
        }
      );
      const result = await bridge.saveTextFile(
        `flashdb-${engine}-${new Date().toISOString().slice(0, 10)}.${format}`,
        text,
        format === 'sql' ? 'text/plain;charset=utf-8' : 'application/json;charset=utf-8'
      );
      message = result.canceled
        ? t('backupRestore.exportCanceled')
        : result.ok
          ? t('backupRestore.exportDone', { path: result.path ?? '' })
          : t('backupRestore.exportFailed', { error: result.error ?? '' });
    } catch (error) {
      message = t('backupRestore.exportFailed', {
        error: error instanceof Error ? error.message : String(error),
      });
    } finally {
      busy = false;
    }
  }

  async function handleFile(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    if (!file) return;
    plan = null;
    confirmed = false;
    message = '';
    restoreText = await file.text();
    try {
      plan = planRestore(restoreText, { targetEngine: engine });
    } catch (error) {
      message = t('backupRestore.restorePlanFailed', {
        error: error instanceof Error ? error.message : String(error),
      });
    }
  }

  async function executeRestore() {
    if (!plan || busy) return;
    if (plan.warnings.length > 0 && !confirmed) return;
    busy = true;
    const total = plan.steps.length;
    let done = 0;
    progress = { done, total };
    for (const step of plan.steps) {
      try {
        const result = await bridge.query.run(connectionId, step.statement);
        if (!result.ok) {
          message = t('backupRestore.restoreFailed', { error: te(result.error) || result.error });
          busy = false;
          return;
        }
      } catch (error) {
        message = t('backupRestore.restoreFailed', {
          error: error instanceof Error ? error.message : String(error),
        });
        busy = false;
        return;
      }
      done += 1;
      progress = { done, total };
    }
    message = t('backupRestore.restoreDone', { count: done });
    busy = false;
  }
</script>

<Dialog
  {open}
  onClose={() => (busy ? undefined : onClose())}
  title={t('backupRestore.title')}
  description={t('backupRestore.description')}
  width={640}
>
  <div class="fp-backup-tabs" role="tablist" aria-label={t('backupRestore.title')}>
    <button
      type="button"
      role="tab"
      aria-selected={tab === 'backup'}
      class="fp-btn sm"
      class:soft={tab === 'backup'}
      class:ghost={tab !== 'backup'}
      onclick={() => (tab = 'backup')}
    >
      <Icon name="download" size={13} /> {t('backupRestore.tabBackup')}
    </button>
    <button
      type="button"
      role="tab"
      aria-selected={tab === 'restore'}
      class="fp-btn sm"
      class:soft={tab === 'restore'}
      class:ghost={tab !== 'restore'}
      onclick={() => (tab = 'restore')}
    >
      <Icon name="upload" size={13} /> {t('backupRestore.tabRestore')}
    </button>
  </div>

  {#if tab === 'backup'}
    <div class="fp-backup-grid">
      <label class="fp-field">
        <span>{t('backupRestore.format')}</span>
        <select class="fp-select" bind:value={format}>
          {#each formats as item (item)}
            <option value={item}>{item}</option>
          {/each}
        </select>
      </label>
      <label class="fp-field">
        <span>{t('backupRestore.mode')}</span>
        <select class="fp-select" bind:value={mode}>
          <option value="full">{t('backupRestore.modeFull')}</option>
          <option value="schema-only">{t('backupRestore.modeSchemaOnly')}</option>
          <option value="data-only">{t('backupRestore.modeDataOnly')}</option>
        </select>
      </label>
      <label class="fp-field fp-backup-row">
        <input type="checkbox" bind:checked={includeDrop} />
        <span>{t('backupRestore.includeDrop')}</span>
      </label>
      <label class="fp-field">
        <span>{t('backupRestore.maxRows')}</span>
        <input class="fp-input" type="number" min="0" step="100" bind:value={maxRows} />
      </label>
    </div>

    <div class="fp-backup-section">
      <div class="fp-backup-section-head">
        <span>{t('backupRestore.objects')}</span>
        <span class="fp-sublabel">{tp('backupRestore.objectCount', objects.length)}</span>
      </div>
      {#if loadingObjects}
        <div class="fp-sublabel fp-backup-empty">{t('backupRestore.loadingObjects')}</div>
      {:else if objects.length === 0}
        <div class="fp-sublabel fp-backup-empty">{t('backupRestore.noObjects')}</div>
      {:else}
        <div class="fp-backup-list">
          {#each objects as object (objectKey(object))}
            {@const key = objectKey(object)}
            <label class="fp-menu-item">
              <input
                type="checkbox"
                checked={selected.includes(key)}
                onchange={() => toggleObject(key)}
              />
              <span style="flex:1">{key}</span>
              <span class="fp-sublabel">{object.kind}</span>
            </label>
          {/each}
        </div>
      {/if}
    </div>
  {:else}
    <div class="fp-backup-section">
      <label class="fp-btn soft">
        <Icon name="upload" size={13} /> {t('backupRestore.loadFile')}
        <input type="file" accept=".sql,.json,.ndjson" hidden onchange={handleFile} />
      </label>
    </div>

    <div class="fp-backup-section">
      <h3 class="fp-backup-heading">{t('backupRestore.dryRun')}</h3>
      {#if plan}
        <div class="fp-backup-summary">
          <span>{tp('backupRestore.objectCount', plan.objectCount)}</span>
          <span>{tp('backupRestore.statementCount', plan.statementCount)}</span>
        </div>
        <div class="fp-backup-warnings">
          {#if plan.warnings.length === 0}
            <span class="fp-sublabel">{t('backupRestore.noWarnings')}</span>
          {:else}
            <div class="fp-backup-warning-banner">
              <Icon name="activity" size={13} />
              <ul>
                {#each plan.warnings as warning}
                  <li>{warning}</li>
                {/each}
              </ul>
            </div>
            <label class="fp-backup-row">
              <input type="checkbox" bind:checked={confirmed} />
              <span>{t('backupRestore.confirmWarning')}</span>
            </label>
          {/if}
        </div>
      {:else}
        <span class="fp-sublabel">{t('backupRestore.noPlan')}</span>
      {/if}
    </div>
  {/if}

  {#if message}
    <div class="fp-backup-message">{message}</div>
  {/if}

  {#snippet footer()}
    {#if tab === 'backup'}
      <button class="fp-btn ghost" onclick={onClose} disabled={busy}>{t('common.cancel')}</button>
      <button class="fp-btn solid" onclick={() => void exportBackup()} disabled={busy || objects.length === 0}>
        {busy ? t('backupRestore.exporting') : t('backupRestore.export')}
      </button>
    {:else}
      <span class="fp-sublabel">
        {t('backupRestore.progress', { done: progress.done, total: progress.total })}
      </span>
      <button class="fp-btn ghost" onclick={onClose} disabled={busy}>{t('common.cancel')}</button>
      <button
        class="fp-btn solid"
        onclick={() => void executeRestore()}
        disabled={busy || !plan || plan.steps.length === 0 || (plan.warnings.length > 0 && !confirmed)}
      >
        {busy ? t('backupRestore.executing') : t('backupRestore.execute')}
      </button>
    {/if}
  {/snippet}
</Dialog>

<style>
  .fp-backup-tabs {
    display: flex;
    gap: 6px;
    margin-bottom: 12px;
  }
  .fp-backup-grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 10px;
  }
  .fp-backup-row {
    display: flex;
    align-items: center;
    gap: 7px;
    font-size: 12.5px;
  }
  .fp-backup-section {
    margin-top: 12px;
    border-top: 1px solid var(--gray-a4);
    padding-top: 10px;
  }
  .fp-backup-section-head,
  .fp-backup-summary {
    display: flex;
    justify-content: space-between;
    gap: 8px;
    font-size: 12.5px;
    margin-bottom: 6px;
  }
  .fp-backup-list {
    max-height: 190px;
    overflow: auto;
    border: 1px solid var(--gray-a4);
    border-radius: 4px;
  }
  .fp-backup-empty,
  .fp-backup-message {
    padding: 10px 4px;
    font-size: 12.5px;
  }
  .fp-backup-heading {
    font-size: 12.5px;
    font-weight: 600;
    margin: 0 0 8px;
  }
  .fp-backup-warning-banner {
    display: flex;
    gap: 7px;
    background: var(--amber-a2);
    border: 1px solid var(--amber-a5);
    border-radius: 4px;
    padding: 8px;
    margin-bottom: 8px;
    font-size: 12px;
  }
  .fp-backup-warning-banner ul {
    margin: 0;
    padding-left: 16px;
  }
</style>
