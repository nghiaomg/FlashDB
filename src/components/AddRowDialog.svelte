<script lang="ts">
  import Dialog from './ui/Dialog.svelte';
  import Icon from './Icon.svelte';
  import { bridge } from '@/lib/bridge';
  import { dialectFor } from '@/lib/dialect';
  import { buildInsertSql } from '@/lib/sqlBuilders';
  import { kindOf } from '@/stores/connections.svelte';
  import { t, te } from '@/lib/i18n';
  import type { ColumnInfo } from '@/types';

  let {
    open,
    onOpenChange,
    connectionId,
    schema,
    table,
    columns,
    onInserted,
  }: {
    open: boolean;
    onOpenChange: (open: boolean) => void;
    connectionId: string;
    schema: string;
    table: string;
    columns: ColumnInfo[];
    onInserted: () => void;
  } = $props();

  type Tab = 'form' | 'json' | 'sql';

  let activeTab = $state<Tab>('form');
  let formData = $state<Record<string, string>>({});
  let enabledFields = $state<Record<string, boolean>>({});
  let jsonText = $state('');
  let sqlText = $state('');
  let loading = $state(false);
  let error = $state<string | null>(null);

  let dialect = $derived(dialectFor(kindOf(connectionId)));

  function isBoolType(dataType: string): boolean {
    return dataType.toLowerCase().includes('bool');
  }

  function isNumericType(dataType: string): boolean {
    const type = dataType.toLowerCase();
    return (
      type.includes('int') ||
      type.includes('num') ||
      type.includes('double') ||
      type.includes('float') ||
      type.includes('real') ||
      type.includes('dec')
    );
  }

  function hasDefault(column: ColumnInfo): boolean {
    return column.column_default !== null || column.data_type.toLowerCase().includes('serial');
  }

  $effect(() => {
    if (!open) return;
    const cols = columns;
    const initialForm: Record<string, string> = {};
    const initialEnabled: Record<string, boolean> = {};
    const jsonInit: Record<string, unknown> = {};

    for (const column of cols) {
      const name = column.column_name;
      const withDefault = hasDefault(column);
      initialEnabled[name] = !withDefault;
      initialForm[name] = isBoolType(column.data_type) ? 'true' : '';
      if (!withDefault) {
        jsonInit[name] = isBoolType(column.data_type) ? true : isNumericType(column.data_type) ? null : '';
      }
    }

    formData = initialForm;
    enabledFields = initialEnabled;
    jsonText = JSON.stringify(jsonInit, null, 2);
    activeTab = 'form';
    error = null;
    loading = false;
    sqlText = '';
  });

  let formSql = $derived(buildInsertSql(dialect, schema, table, columns, formData, enabledFields));

  let jsonState = $derived.by(() => {
    try {
      const parsed = JSON.parse(jsonText);
      if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) {
        return { sql: '', error: t('addRow.jsonMustBeObject') };
      }
      const data: Record<string, string> = {};
      const enabled: Record<string, boolean> = {};
      const record = parsed as Record<string, unknown>;
      for (const column of columns) {
        const name = column.column_name;
        if (name in record) {
          const value = record[name];
          data[name] =
            typeof value === 'object' && value !== null ? JSON.stringify(value) : String(value ?? '');
          enabled[name] = true;
        } else {
          enabled[name] = false;
        }
      }
      return { sql: buildInsertSql(dialect, schema, table, columns, data, enabled), error: null };
    } catch (err) {
      const detail = err instanceof Error ? err.message : String(err);
      return { sql: '', error: `${t('addRow.invalidJson')} ${detail}` };
    }
  });

  function switchTab(tab: Tab) {
    if (tab === 'sql') {
      if (activeTab === 'form') sqlText = formSql;
      else if (activeTab === 'json') sqlText = jsonState.error ? '' : jsonState.sql;
    }
    activeTab = tab;
  }

  async function handleSave() {
    error = null;
    let sqlToRun = '';
    if (activeTab === 'form') {
      sqlToRun = formSql;
    } else if (activeTab === 'json') {
      if (jsonState.error) {
        error = t('addRow.cannotInsertInvalidJson');
        return;
      }
      sqlToRun = jsonState.sql;
    } else {
      sqlToRun = sqlText;
    }

    if (!sqlToRun.trim() || sqlToRun.startsWith('--')) {
      error = t('addRow.cannotInsertEmpty');
      return;
    }

    loading = true;
    try {
      const result = await bridge.query.run(connectionId, sqlToRun);
      if (result.ok) {
        onInserted();
        onOpenChange(false);
      } else {
        error = te(result.error) || t('addRow.failedToInsert');
      }
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    } finally {
      loading = false;
    }
  }
</script>

<Dialog
  {open}
  onClose={() => onOpenChange(false)}
  title={t('addRow.title')}
  description={t('addRow.description', { table: `${schema}.${table}` })}
  width={650}
>
  {#if error}
    <div class="fp-callout red" style="margin-bottom:12px">
      <Icon name="alert" size={14} />
      <span>{error}</span>
    </div>
  {/if}

  <div class="fp-tabnav" style="margin-bottom:12px">
    <button data-active={activeTab === 'form'} onclick={() => switchTab('form')}>
      {t('addRow.formFields')}
    </button>
    <button data-active={activeTab === 'json'} onclick={() => switchTab('json')}>
      {t('addRow.rawJson')}
    </button>
    <button data-active={activeTab === 'sql'} onclick={() => switchTab('sql')}>
      {t('addRow.sqlStatement')}
    </button>
  </div>

  {#if activeTab === 'form'}
    <div class="fp-row-form">
      {#each columns as column (column.column_name)}
        {@const name = column.column_name}
        {@const enabled = enabledFields[name] ?? false}
        <div class="fp-row-field">
          <label class="fp-row-field-label" style="flex-direction:row;align-items:center;gap:8px">
            <input
              type="checkbox"
              checked={enabled}
              onchange={(event) => {
                enabledFields[name] = event.currentTarget.checked;
              }}
            />
            <span style="display:flex;flex-direction:column;min-width:0">
              <span class="fp-row-field-name" title={name}>{name}</span>
              <span class="fp-row-field-type">{column.data_type}</span>
            </span>
          </label>

          {#if isBoolType(column.data_type)}
            <select
              class="fp-select"
              disabled={!enabled}
              value={formData[name] ?? 'true'}
              onchange={(event) => {
                formData[name] = event.currentTarget.value;
              }}
            >
              <option value="true">true</option>
              <option value="false">false</option>
              <option value="NULL">{t('common.null')}</option>
            </select>
          {:else}
            <input
              class="fp-input"
              disabled={!enabled}
              type={isNumericType(column.data_type) ? 'number' : 'text'}
              step={isNumericType(column.data_type) ? 'any' : undefined}
              placeholder={column.column_default
                ? t('addRow.defaultPlaceholder', { value: column.column_default })
                : column.is_nullable === 'YES'
                  ? t('addRow.nullPlaceholder')
                  : t('addRow.noDefault')}
              value={formData[name] ?? ''}
              oninput={(event) => {
                formData[name] = event.currentTarget.value;
              }}
            />
          {/if}
        </div>
      {/each}
    </div>
  {:else if activeTab === 'json'}
    <textarea
      class="fp-textarea fp-jsonarea"
      style="width:100%"
      bind:value={jsonText}
      spellcheck="false"
      placeholder={'{}'}
    ></textarea>
    {#if jsonState.error}
      <div class="fp-sublabel" style="color:var(--red-11);margin-top:6px">{jsonState.error}</div>
    {/if}
  {:else}
    <textarea
      class="fp-textarea fp-jsonarea"
      style="width:100%"
      bind:value={sqlText}
      spellcheck="false"
      placeholder="INSERT INTO ..."
    ></textarea>
    <div class="fp-sublabel" style="margin-top:6px">{t('addRow.sqlHint')}</div>
  {/if}

  {#snippet footer()}
    <button class="fp-btn ghost" disabled={loading} onclick={() => onOpenChange(false)}>
      {t('common.cancel')}
    </button>
    <button class="fp-btn solid" disabled={loading} onclick={handleSave}>
      {#if loading}
        <span class="fp-spinner" style="width:12px;height:12px"></span>
      {:else}
        <Icon name="plus" size={13} />
      {/if}
      {t('addRow.saveRow')}
    </button>
  {/snippet}
</Dialog>
