<script lang="ts">
  import { untrack } from 'svelte';
  import Icon from './Icon.svelte';
  import Dialog from './ui/Dialog.svelte';
  import Tip from './ui/Tip.svelte';
  import Menu from './ui/Menu.svelte';
  import DataCell from './DataCell.svelte';
  import ApplyDialog from './ApplyDialog.svelte';
  import AddRowDialog from './AddRowDialog.svelte';
  import CsvImportDialog from './CsvImportDialog.svelte';
  import FilterBuilderDialog from './FilterBuilderDialog.svelte';
  import RichCellDrawer from './RichCellDrawer.svelte';
  import MongoExplainVisualizer from './MongoExplainVisualizer.svelte';
  import BsonDocumentEditor from './BsonDocumentEditor.svelte';
  import PgStorageHealthPanel from './PgStorageHealthPanel.svelte';
  import DataChartDrawer from './DataChartDrawer.svelte';
  import DataProfileBenchDrawer from './DataProfileBenchDrawer.svelte';
  import ScriptPluginDrawer from './ScriptPluginDrawer.svelte';
  import { bridge } from '@/lib/bridge';
  import { store } from '@/lib/store';
  import { exportCsv, exportJson } from '@/lib/exporters';
  import { formatNumber } from '@/lib/format';
  import { dialectFor } from '@/lib/dialect';
  import { kindOf } from '@/stores/connections.svelte';
  import {
    buildDeleteSql,
    buildFilterGroupsSql,
    buildJoinsClause,
    buildRowUpdates,
    type FilterGroup,
    type JoinConfig,
    type PendingCellEdit,
  } from '@/lib/sqlBuilders';
  import { isBoolOid, isJsonOid, isNumericOid, typeDotColor, typeLabel } from '@/lib/pgTypes';
  import { t, tp, te } from '@/lib/i18n';
  import type { ColumnInfo, QueryField, TableTabState } from '@/types';

  type ActiveResultPayload = {
    columns: string[];
    rows: Record<string, unknown>[];
    connectionId: string;
    sql: string;
    executedAt: number;
    sourceLabel?: string;
  };
  type ActiveResultSlot = {
    set?: (payload: ActiveResultPayload) => void;
    value?: ActiveResultPayload;
    current?: ActiveResultPayload;
  };
  type ActiveResultModule = {
    activeResult?: ActiveResultSlot;
    activeResultState?: ActiveResultSlot;
    setActiveResult?: (payload: ActiveResultPayload) => void;
    publishActiveResult?: (payload: ActiveResultPayload) => void;
  };

  // The shared store is created in M64. Load it lazily so this component stays
  // type-safe whether or not the module has landed yet.
  const activeResultLoaders = import.meta.glob<ActiveResultModule>(
    '/src/lib/stores/activeResult.svelte.ts'
  );
  const ACTIVE_RESULT_PATH = '/src/lib/stores/activeResult.svelte.ts';

  let {
    connectionId,
    schema,
    table,
    initialLimit = 50,
    onOpenQueryTabWithSql,
    selectedColumns,
    tabState,
    onUpdateTabState,
    onRefresh,
  }: {
    connectionId: string;
    schema: string;
    table: string;
    initialLimit?: number;
    onOpenQueryTabWithSql?: (sql: string, title?: string) => void;
    selectedColumns?: string[];
    tabState?: TableTabState;
    onUpdateTabState?: (updates: Partial<TableTabState>) => void;
    onRefresh?: () => void;
  } = $props();

  interface CellEdit {
    oldValue: unknown;
    newValue: unknown;
    dataTypeID: number;
  }

  let dialect = $derived(dialectFor(kindOf(connectionId)));
  let isSql = $derived(dialect.kind === 'sql');
  let isDocument = $derived(dialect.kind === 'document');
  let isKeyValue = $derived(dialect.kind === 'keyvalue');
  let erTitle = $derived(t('erDiagram.title'));

  let primaryKeys = $state<string[]>([]);
  let columns = $state<ColumnInfo[]>([]);
  let rows = $state<Record<string, unknown>[]>([]);
  let fields = $state<QueryField[]>([]);
  let total = $state<number | null>(null);
  let page = $state(untrack(() => tabState?.page ?? 0));
  let pageSize = $state(untrack(() => tabState?.pageSize ?? initialLimit));
  let filter = $state(untrack(() => tabState?.dataFilter ?? ''));
  let debouncedFilter = $state(untrack(() => tabState?.dataFilter ?? ''));
  let sortColumn = $state<string | null>(untrack(() => tabState?.sortColumn ?? null));
  let sortDir = $state<'ASC' | 'DESC' | null>(untrack(() => tabState?.sortDir ?? null));
  let loading = $state(true);
  let error = $state<string | null>(null);
  let pageInput = $state('');

  let filterBuilderOpen = $state(false);
  let advancedGroups = $state<FilterGroup[]>(untrack(() => tabState?.advancedFilterGroups ?? []));
  let advancedOuterConjunction = $state<'AND' | 'OR'>(
    untrack(() => tabState?.advancedFilterOuterConjunction ?? 'AND')
  );
  let advancedSql = $state<string | undefined>(untrack(() => tabState?.advancedFilterSql));
  let advancedLabel = $state(untrack(() => tabState?.advancedFilterLabel ?? ''));
  let advancedJoins = $state<JoinConfig[]>(untrack(() => tabState?.advancedFilterJoins ?? []));
  let joinedColsCache = $state<Record<string, ColumnInfo[]>>({});

  let pending = $state<Map<string, Map<string, CellEdit>>>(new Map());
  let editing = $state<{ rowKey: string; column: string } | null>(null);
  let editDraft = $state('');

  let applyOpen = $state(false);
  let applyResult = $state<{ ok: boolean; message: string } | null>(null);
  let applying = $state(false);
  let addRowOpen = $state(false);
  let csvImportOpen = $state(false);
  let richCell = $state<{
    columnName: string;
    columnType: string;
    value: unknown;
    rowKey?: string;
    oldValue?: unknown;
    editable?: boolean;
  } | null>(null);

  function isComplexCell(value: unknown): 'json' | 'hex' | null {
    if (value !== null && typeof value === 'object') return 'json';
    if (typeof value === 'string') {
      const text = value.trim();
      if (/^[{[]/.test(text)) return 'json';
      if (/^(\\x|0x)[0-9a-f]+$/i.test(text)) return 'hex';
    }
    return null;
  }

  let complexCell = $derived.by(() => {
    for (let index = 0; index < rows.length; index += 1) {
      const rk = rowKeyFor(rows[index], index);
      for (const field of fields) {
        const value = pending.get(rk)?.get(field.name)?.newValue ?? rows[index][field.name];
        const kind = isComplexCell(value);
        if (kind) return { rk, column: field.name, value, kind };
      }
    }
    return null;
  });

  function openRichCellFor(rk: string, column: string, value: unknown): void {
    richCell = {
      columnName: column,
      columnType: columns.find((item) => item.column_name === column)?.data_type ?? '',
      value,
      rowKey: rk,
      oldValue: value,
      editable: canEdit && !primaryKeys.includes(column),
    };
  }

  function saveRichCell(nextValue: unknown): void {
    const current = richCell;
    if (!current?.rowKey || !current.editable) return;
    const oid = oidByColumn.get(current.columnName) ?? 0;
    const next = new Map(pending);
    const rowMap = new Map(next.get(current.rowKey) ?? []);
    if (valuesEqual(nextValue, current.oldValue)) {
      rowMap.delete(current.columnName);
    } else {
      rowMap.set(current.columnName, {
        oldValue: current.oldValue,
        newValue: nextValue,
        dataTypeID: oid,
      });
    }
    if (rowMap.size === 0) next.delete(current.rowKey);
    else next.set(current.rowKey, rowMap);
    pending = next;
    richCell = null;
  }

  let explainOpen = $state(false);
  let bsonOpen = $state(false);
  let storageOpen = $state(false);
  let chartOpen = $state(false);
  let profileOpen = $state(false);
  let scriptOpen = $state(false);

  let exportMenuOpen = $state(false);
  let exportMenuX = $state(0);
  let exportMenuY = $state(0);

  let requestSeq = 0;
  let initialRun = true;
  let autoSorted = false;

  let oidByColumn = $derived.by(() => {
    const map = new Map<string, number>();
    for (const field of fields) map.set(field.name, field.dataTypeID);
    return map;
  });

  let searchWhere = $derived.by<string | undefined>(() => {
    const query = debouncedFilter.trim();
    if (!query || columns.length === 0) return undefined;
    if (isDocument) {
      const escaped = query.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
      return JSON.stringify({
        $or: columns.map((column) => ({
          [column.column_name]: { $regex: escaped, $options: 'i' },
        })),
      });
    }
    if (!isSql) return undefined;
    const pattern = dialect.stringLiteral(`%${query.replace(/'/g, "''")}%`);
    const operator = dialect.supportsIlike ? 'ILIKE' : 'LIKE';
    return columns
      .map((column) => {
        const expression =
          advancedJoins.length > 0
            ? dialect.quoteQualified(table, column.column_name)
            : dialect.quoteIdent(column.column_name);
        return `${dialect.textCast(expression)} ${operator} ${pattern}`;
      })
      .join(' OR ');
  });

  let whereClause = $derived.by<string | undefined>(() => {
    const parts: string[] = [];
    if (searchWhere) parts.push(isDocument ? searchWhere : `(${searchWhere})`);
    if (advancedSql) parts.push(`(${advancedSql})`);
    if (parts.length === 0) return undefined;
    return parts.join(' AND ');
  });

  let joinClause = $derived(buildJoinsClause(dialect, advancedJoins, schema, table));

  let canEdit = $derived(isSql && primaryKeys.length > 0 && advancedJoins.length === 0);

  let totalPages = $derived(total !== null ? Math.max(1, Math.ceil(total / pageSize)) : 1);

  function errorMessage(err: unknown): string {
    if (err instanceof Error) return err.message;
    if (typeof err === 'string') return err;
    return t('common.unknownError');
  }

  function rowKeyFor(row: Record<string, unknown>, index: number): string {
    if (primaryKeys.length === 0) return `__row_${index}`;
    return primaryKeys
      .map((pk) => {
        const name = advancedJoins.length > 0 ? `${table}.${pk}` : pk;
        return `${pk}=${formatKey(row[name])}`;
      })
      .join('|');
  }

  function pkValuesFor(row: Record<string, unknown>): Record<string, unknown> {
    const out: Record<string, unknown> = {};
    for (const pk of primaryKeys) {
      const name = advancedJoins.length > 0 ? `${table}.${pk}` : pk;
      out[pk] = row[name];
    }
    return out;
  }

  let pendingList = $derived.by<PendingCellEdit[]>(() => {
    const result: PendingCellEdit[] = [];
    const byKey = new Map<string, Record<string, unknown>>();
    rows.forEach((row, index) => byKey.set(rowKeyFor(row, index), row));
    for (const [rk, edits] of pending.entries()) {
      const baseRow = byKey.get(rk);
      if (!baseRow) continue;
      const pkValues = pkValuesFor(baseRow);
      for (const [column, edit] of edits.entries()) {
        result.push({
          pkValues,
          column,
          oldValue: edit.oldValue,
          newValue: edit.newValue,
          dataTypeID: edit.dataTypeID,
        });
      }
    }
    return result;
  });

  let updateStatements = $derived(
    buildRowUpdates(dialect, schema, table, pendingList, primaryKeys)
  );

  $effect(() => {
    const value = filter;
    const timer = setTimeout(() => {
      debouncedFilter = value;
    }, 400);
    return () => clearTimeout(timer);
  });

  $effect(() => {
    const missing = Array.from(
      new Set(
        advancedJoins
          .map((join) => join.table)
          .filter((name) => name && !joinedColsCache[name])
      )
    );
    if (missing.length === 0) return;
    let active = true;
    void (async () => {
      const updates: Record<string, ColumnInfo[]> = {};
      for (const name of missing) {
        try {
          const res = await bridge.schema.columns(connectionId, schema, name);
          if (!active) return;
          if (res.ok && res.rows) updates[name] = res.rows;
        } catch {
          // Joined-table metadata is optional; filters fall back to text.
        }
      }
      if (active && Object.keys(updates).length > 0) {
        joinedColsCache = { ...joinedColsCache, ...updates };
      }
    })();
    return () => {
      active = false;
    };
  });

  let previousWhere = $state<string | undefined>(untrack(() => whereClause));
  $effect(() => {
    const current = whereClause;
    if (current !== previousWhere) {
      previousWhere = current;
      if (page !== 0) page = 0;
    }
  });

  $effect(() => {
    const updates = {
      page,
      pageSize,
      dataFilter: filter,
      sortColumn,
      sortDir,
      advancedFilterGroups: advancedGroups,
      advancedFilterOuterConjunction: advancedOuterConjunction,
      advancedFilterSql: advancedSql,
      advancedFilterLabel: advancedLabel,
      advancedFilterJoins: advancedJoins,
    };
    untrack(() => onUpdateTabState?.(updates));
  });

  $effect(() => {
    if (autoSorted) return;
    if (!isSql && !isDocument) return;
    if (columns.length === 0) return;
    autoSorted = true;
    if (sortColumn !== null) return;

    const priorityColumns = [
      'created_at', 'createdat', 'create_at', 'createat',
      'updated_at', 'updatedat', 'update_at', 'updateat',
      'modified_at', 'modifiedat',
      'id', 'idx', 'serial', 'idate',
      'inserted_at', 'insertedat', 'last_modified',
    ];
    const colMap = new Map(columns.map((column) => [column.column_name.toLowerCase(), column.column_name]));
    for (const priority of priorityColumns) {
      const actual = colMap.get(priority);
      if (!actual) continue;
      const info = columns.find((column) => column.column_name === actual);
      if (!info) continue;
      const type = info.data_type.toLowerCase();
      const isTimestamp = ['timestamp', 'timestamptz', 'date', 'time', 'timetz'].some((part) =>
        type.includes(part)
      );
      const isId = ['integer', 'bigint', 'serial', 'bigserial'].some((part) => type.includes(part));
      if (
        isTimestamp ||
        isId ||
        priority.startsWith('created') ||
        priority.startsWith('updated') ||
        priority.startsWith('modified')
      ) {
        sortColumn = actual;
        sortDir = 'DESC';
        page = 0;
        break;
      }
    }
  });

  $effect(() => {
    const _page = page;
    const _pageSize = pageSize;
    const _sortColumn = sortColumn;
    const _sortDir = sortDir;
    const _where = whereClause;
    const _join = joinClause;
    const _selected = JSON.stringify(selectedColumns ?? []);
    const _joins = advancedJoins.length;
    const _cache = Object.keys(joinedColsCache).join('|');
    void _joins;
    void _cache;

    if (initialRun) {
      initialRun = false;
      untrack(() => void load());
      return;
    }
    const timer = setTimeout(() => {
      untrack(() => void load());
    }, 250);
    return () => clearTimeout(timer);
  });

  async function publishActiveResult(
    columnNames: string[],
    resultRows: Record<string, unknown>[]
  ): Promise<void> {
    const loader = activeResultLoaders[ACTIVE_RESULT_PATH];
    if (!loader) return;
    const sourceSql = isSql
      ? `SELECT * FROM ${dialect.quoteQualified(schema, table)} LIMIT ${resultRows.length}`
      : `${table}.find()`;
    const payload: ActiveResultPayload = {
      columns: columnNames,
      rows: resultRows,
      connectionId,
      sql: sourceSql,
      executedAt: Date.now(),
      sourceLabel: table,
    };
    try {
      const module = await loader();
      if (module.setActiveResult) {
        module.setActiveResult(payload);
      } else if (module.publishActiveResult) {
        module.publishActiveResult(payload);
      } else {
        const slot = module.activeResult ?? module.activeResultState;
        if (slot?.set) slot.set(payload);
        else if (slot) {
          slot.value = payload;
          slot.current = payload;
        }
      }
    } catch {
      // The shared result store is optional tooling; browsing must still work.
    }
  }

  async function load() {
    const token = ++requestSeq;
    loading = true;
    error = null;
    try {
      const [pkRes, colsRes] = await Promise.all([
        bridge.schema.primaryKeys(connectionId, schema, table),
        bridge.schema.columns(connectionId, schema, table),
      ]);
      if (token !== requestSeq) return;
      if (!pkRes.ok) {
        error = te(pkRes.error) || t('data.failedToLoadPrimaryKeys');
        return;
      }
      if (!colsRes.ok) {
        error = te(colsRes.error) || t('data.failedToLoadColumns');
        return;
      }

      const freshColumns = colsRes.rows ?? [];
      const freshNames = freshColumns.map((column) => column.column_name);
      const freshKeys = (pkRes.rows ?? []).map((row) => row.column_name);
      const selected = untrack(() => selectedColumns ?? []);
      let safeSelectFields: string[] | undefined;

      if (advancedJoins.length === 0) {
        const current = selected.length > 0 ? selected : freshNames;
        safeSelectFields = current.filter((name) => freshNames.includes(name));
        if (safeSelectFields.length === 0 && freshNames.length > 0) {
          safeSelectFields = [freshNames[0]];
        }
        if (freshKeys.includes('ctid') && !safeSelectFields.includes('ctid')) {
          safeSelectFields.push('ctid');
        }
      } else {
        const mainColumns = (selected.length > 0 ? selected : freshNames)
          .filter((name) => freshNames.includes(name))
          .map((name) => `${table}.${name}`);
        const safeMain = mainColumns.length > 0 ? mainColumns : [`${table}.${freshNames[0]}`];
        const joinedColumns: string[] = [];
        for (const join of advancedJoins) {
          const cache = joinedColsCache[join.table];
          if (join.table && cache) {
            cache.forEach((column) => joinedColumns.push(`${join.table}.${column.column_name}`));
          }
        }
        safeSelectFields = [...safeMain, ...joinedColumns];
      }

      const [countRes, previewRes] = await Promise.all([
        bridge.schema.count(connectionId, schema, table, whereClause, joinClause),
        bridge.schema.preview(
          connectionId,
          schema,
          table,
          pageSize,
          page * pageSize,
          sortColumn ?? undefined,
          sortDir ?? undefined,
          whereClause,
          safeSelectFields,
          joinClause
        ),
      ]);
      if (token !== requestSeq) return;

      if (!previewRes.ok) {
        error = te(previewRes.error) || t('data.failedToLoadRows');
        return;
      }

      primaryKeys = freshKeys;
      columns = freshColumns;
      fields = previewRes.fields;
      rows = previewRes.rows;
      void publishActiveResult(
        previewRes.fields.map((field) => field.name),
        previewRes.rows
      );
      if (countRes.ok) total = countRes.total ?? null;
    } catch (err) {
      if (token === requestSeq) error = errorMessage(err);
    } finally {
      if (token === requestSeq) loading = false;
    }
  }

  function beginEdit(row: Record<string, unknown>, column: string, rk: string) {
    if (!isSql) {
      error = t('data.readonlyEngine');
      return;
    }
    if (!canEdit) {
      error = t('data.editDisabled');
      return;
    }
    if (primaryKeys.includes(column)) {
      error = t('data.pkCannotEdit');
      return;
    }
    error = null;
    const oid = oidByColumn.get(column) ?? 0;
    const current = pending.get(rk)?.get(column)?.newValue ?? row[column];
    editing = { rowKey: rk, column };
    editDraft = formatForEdit(current, oid);
  }

  function commitEdit(row: Record<string, unknown>) {
    const current = editing;
    if (!current) return;
    const { rowKey, column } = current;
    const oid = oidByColumn.get(column) ?? 0;
    const newValue = parseForType(editDraft, oid);
    const oldValue = row[column];
    const next = new Map(pending);
    const rowMap = new Map(next.get(rowKey) ?? []);
    if (valuesEqual(newValue, oldValue)) {
      rowMap.delete(column);
    } else {
      rowMap.set(column, { oldValue, newValue, dataTypeID: oid });
    }
    if (rowMap.size === 0) next.delete(rowKey);
    else next.set(rowKey, rowMap);
    pending = next;
    editing = null;
    editDraft = '';
  }

  function cancelEdit() {
    editing = null;
    editDraft = '';
  }

  function revertAll() {
    pending = new Map();
  }

  function getCompleteRowObj(
    row: Record<string, unknown>,
    rk: string
  ): Record<string, unknown> {
    const edits = pending.get(rk);
    const out: Record<string, unknown> = {};
    for (const field of fields) {
      const edit = edits?.get(field.name);
      out[field.name] = edit ? edit.newValue : row[field.name];
    }
    return out;
  }

  async function applyChanges() {
    if (updateStatements.length === 0) return;
    applying = true;
    try {
      const res = await bridge.query.transaction(connectionId, updateStatements);
      if (res.ok) {
        const affected = (res.affectedCounts ?? []).reduce((sum, count) => sum + count, 0);
        applyResult = {
          ok: true,
          message: t('data.updatedMessage', {
            rows: tp('common.rows', affected),
            statements: tp('common.statements', updateStatements.length),
          }),
        };
        pending = new Map();
        await load();
      } else {
        applyResult = {
          ok: false,
          message: te(res.error) || t('data.transactionFailed'),
        };
      }
    } catch (err) {
      applyResult = { ok: false, message: te(errorMessage(err)) };
    } finally {
      applying = false;
    }
  }

  async function handleDeleteRow(row: Record<string, unknown>, rk: string) {
    const rowObj = getCompleteRowObj(row, rk);
    const deleteSql = buildDeleteSql(dialect, schema, table, rowObj, primaryKeys, fields);
    const sqlToRun = `-- ${t('sqlComments.deleteRow', {
      table: `${schema}.${table}`,
    })}\nBEGIN;\n${deleteSql};\nCOMMIT;`;

    const entry = {
      id: `del-${Date.now()}-${Math.random().toString(36).slice(2, 9)}`,
      schema,
      table,
      row: rowObj,
      primaryKeys,
      fields,
      deletedAt: Date.now(),
      connectionId,
      sqlUsed: sqlToRun,
    };
    try {
      await store.pushDeleteHistory(entry);
    } catch {
      // The rollback entry is best-effort; still offer the generated SQL.
    }

    if (onOpenQueryTabWithSql) {
      onOpenQueryTabWithSql(sqlToRun, t('data.deletesTitle', { table: `${schema}.${table}` }));
    } else {
      try {
        await navigator.clipboard.writeText(sqlToRun);
      } catch {
        // Clipboard access can be denied.
      }
      error = t('query.copied');
    }
  }

  function cycleSort(fieldName: string) {
    if (sortColumn !== fieldName) {
      sortColumn = fieldName;
      sortDir = 'DESC';
    } else if (sortDir === 'DESC') {
      sortDir = 'ASC';
    } else if (sortDir === 'ASC') {
      sortColumn = null;
      sortDir = null;
    } else {
      sortDir = 'DESC';
    }
    page = 0;
  }

  function toggleNewestSort() {
    sortDir = sortDir === 'DESC' ? 'ASC' : 'DESC';
    page = 0;
  }

  function clearAdvancedFilter() {
    advancedGroups = [];
    advancedOuterConjunction = 'AND';
    advancedJoins = [];
    advancedSql = undefined;
    advancedLabel = '';
    page = 0;
  }

  function handleApplyAdvancedFilter(
    groups: FilterGroup[],
    outer: 'AND' | 'OR',
    joins: JoinConfig[],
    sortCol: string | null,
    sortDirection: 'ASC' | 'DESC' | null
  ) {
    advancedGroups = groups;
    advancedOuterConjunction = outer;
    advancedJoins = joins;

    const mainColumns = columns.map((column) => ({
      column_name: `${table}.${column.column_name}`,
      data_type: column.data_type,
    }));
    const joinedColumns: { column_name: string; data_type: string }[] = [];
    for (const join of joins) {
      const cache = joinedColsCache[join.table];
      if (join.table && cache) {
        cache.forEach((column) => {
          joinedColumns.push({
            column_name: `${join.table}.${column.column_name}`,
            data_type: column.data_type,
          });
        });
      }
    }
    const available = joins.length === 0 ? columns : [...mainColumns, ...joinedColumns];
    const built = buildFilterGroupsSql(dialect, groups, outer, available, oidByColumn);
    advancedSql = built.sql;
    advancedLabel = built.label;

    if (sortCol) {
      sortColumn = sortCol;
      sortDir = sortDirection ?? 'DESC';
    } else {
      sortColumn = null;
      sortDir = null;
    }
    page = 0;
  }

  function openExportMenu(event: MouseEvent) {
    const rect = (event.currentTarget as HTMLElement).getBoundingClientRect();
    exportMenuX = rect.left;
    exportMenuY = rect.bottom + 4;
    exportMenuOpen = true;
  }

  function openErDiagram(): void {
    window.dispatchEvent(
      new CustomEvent('flashdb:open-er-diagram', { detail: { schema, table } })
    );
  }

  function exportRows(format: 'csv' | 'json') {
    exportMenuOpen = false;
    if (rows.length === 0) return;
    if (format === 'csv') {
      void exportCsv(`${schema}.${table}.csv`, rows, fields);
    } else {
      void exportJson(`${schema}.${table}.json`, rows);
    }
  }

  function submitPageInput() {
    const raw = pageInput.trim();
    if (raw === '') {
      page = 0;
    } else {
      const num = Number.parseInt(raw, 10);
      if (!Number.isNaN(num) && num >= 1 && num <= totalPages) page = num - 1;
    }
    pageInput = '';
  }

  function sortTip(): string {
    if (sortDir === 'DESC') return t('data.sortNewestTip');
    if (sortDir === 'ASC') return t('data.sortOldestTip');
    return t('data.sortAnyTip');
  }

  function formatForEdit(value: unknown, oid: number): string {
    if (value === null || value === undefined) return '';
    if (typeof value === 'object') return JSON.stringify(value);
    if (typeof value === 'boolean') return value ? 'true' : 'false';
    if (value instanceof Date) return value.toISOString();
    if (typeof value === 'string' && isJsonOid(oid)) return value;
    return String(value);
  }

  function parseForType(value: string, oid: number): unknown {
    if (value === '' || value === 'null' || value === 'NULL') return null;
    if (isBoolOid(oid)) {
      if (/^(true|t|1|yes|y)$/i.test(value)) return true;
      if (/^(false|f|0|no|n)$/i.test(value)) return false;
      return value;
    }
    if (isNumericOid(oid)) {
      const numeric = Number(value);
      if (!Number.isNaN(numeric)) return numeric;
      return value;
    }
    if (isJsonOid(oid)) {
      try {
        return JSON.parse(value);
      } catch {
        return value;
      }
    }
    return value;
  }

  function valuesEqual(a: unknown, b: unknown): boolean {
    if (a === b) return true;
    if (a == null || b == null) return a == null && b == null;
    if (typeof a === 'object' && typeof b === 'object') {
      return JSON.stringify(a) === JSON.stringify(b);
    }
    return String(a) === String(b);
  }

  function formatKey(value: unknown): string {
    if (value === null || value === undefined) return '∅';
    if (typeof value === 'object') return JSON.stringify(value);
    return String(value);
  }

  function columnMeta(fieldName: string): { name: string; owner: string; info?: ColumnInfo } {
    if (fieldName.includes('.')) {
      const [owner, name] = fieldName.split('.');
      return {
        name,
        owner,
        info:
          owner === table
            ? columns.find((column) => column.column_name === name)
            : joinedColsCache[owner]?.find((column) => column.column_name === name),
      };
    }
    return {
      name: fieldName,
      owner: table,
      info: columns.find((column) => column.column_name === fieldName),
    };
  }
</script>

<div class="fp-explorer">
  {#if error}
    <div style="padding:6px 12px 0">
      <div class="fp-error">{error}</div>
    </div>
  {/if}

  <div class="fp-explorer-toolbar">
    {#if !isKeyValue}
      <div class="fp-explorer-search">
        <span class="fp-search-icon"><Icon name="search" size={13} /></span>
        <input
          class="fp-input sm"
          placeholder={isDocument ? t('data.searchPlaceholderMongo') : t('data.searchPlaceholder')}
          bind:value={filter}
        />
      </div>
    {/if}

    {#if !isKeyValue}
      <Tip text={sortTip()}>
        <button class="fp-icon-btn sm" onclick={toggleNewestSort} aria-label={sortTip()}>
          <Icon name={sortDir === 'DESC' ? 'arrow-down' : 'arrow-up'} size={14} />
        </button>
      </Tip>
    {/if}

    {#if isSql}
      <Tip text={t('data.advancedFilter')}>
        <button
          class="fp-icon-btn sm"
          style={advancedSql ? 'background:var(--accent-a3);color:var(--accent-11)' : ''}
          onclick={() => (filterBuilderOpen = true)}
          aria-label={t('data.advancedFilter')}
        >
          <Icon name="filter" size={14} />
        </button>
      </Tip>
    {/if}

    {#if complexCell}
      <Tip text={t('data.openRichCell')}>
        <button
          class="fp-btn soft sm"
          style="text-transform:uppercase"
          onclick={() => openRichCellFor(complexCell.rk, complexCell.column, complexCell.value)}
          aria-label={t('data.openRichCell')}
        >{complexCell.kind}</button>
      </Tip>
    {/if}

    {#if isDocument}
      <button class="fp-btn soft sm" onclick={() => (explainOpen = true)}>SQL</button>
      <button class="fp-btn soft sm" onclick={() => (bsonOpen = true)}>JSON</button>
    {/if}
    {#if isSql}
      <button class="fp-btn soft sm" onclick={() => (storageOpen = true)}>PG</button>
    {/if}
    <button class="fp-btn soft sm" onclick={() => (chartOpen = true)}>Chart</button>
    <button class="fp-btn soft sm" onclick={() => (profileOpen = true)}>Profile</button>
    <button class="fp-btn soft sm" onclick={() => (scriptOpen = true)}>Script</button>
    {#if isSql}
      <Tip text={erTitle}>
        <button
          class="fp-btn soft sm"
          onclick={openErDiagram}
          title={erTitle}
          aria-label={erTitle}
        >ER</button>
      </Tip>
    {/if}

    <span class="fp-result-meta">
      {total === null ? '…' : tp('data.totalRows', total)}
    </span>

    <div style="margin-left:auto;display:flex;align-items:center;gap:6px">
      {#if pendingList.length > 0}
        <span class="fp-pending-count">
          <Icon name="alert" size={11} />
          {tp('data.pending', pendingList.length)}
        </span>
        <button class="fp-btn ghost sm" onclick={revertAll}>{t('data.revert')}</button>
        <button class="fp-btn solid sm" onclick={() => (applyOpen = true)}>
          {t('data.applyChanges')}
        </button>
      {/if}
      {#if isSql}
        <button class="fp-btn soft sm" onclick={() => (addRowOpen = true)}>
          <Icon name="plus" size={12} /> {t('data.addRow')}
        </button>
      {/if}
      <Tip text={t('data.importExport')}>
        <button class="fp-icon-btn sm" onclick={openExportMenu} aria-label={t('data.importExport')}>
          <Icon name="more" size={14} />
        </button>
      </Tip>
      <Tip text={t('data.refresh')}>
        <button
          class="fp-icon-btn sm"
          onclick={() => (onRefresh ? onRefresh() : void load())}
          disabled={loading}
          aria-label={t('data.refresh')}
        >
          {#if loading}
            <span class="fp-spinner" style="width:12px;height:12px"></span>
          {:else}
            <Icon name="refresh" size={14} />
          {/if}
        </button>
      </Tip>
    </div>
  </div>

  {#if !canEdit}
    <div style="padding:0 12px 6px">
      <div class="fp-callout amber">
        <Icon name="alert" size={13} />
        <span>
          {#if !isSql}
            {isDocument ? t('data.documentReadonly') : t('data.keyvalueReadonly')}
          {:else}
            {advancedJoins.length > 0 ? t('data.joinsCallout') : t('data.noPkCallout')}
          {/if}
        </span>
      </div>
    </div>
  {/if}

  {#if sortColumn || debouncedFilter || advancedSql}
    <div class="fp-explorer-chips">
      {#if advancedSql}
        <span class="fp-chip">
          <span class="fp-chip-text">
            <b>{t('data.advancedChip')}</b>
            {advancedLabel.length > 40 ? `${advancedLabel.slice(0, 40)}…` : advancedLabel}
          </span>
          <button
            class="fp-chip-x"
            onclick={clearAdvancedFilter}
            title={t('data.removeAdvanced')}
            aria-label={t('data.removeAdvanced')}
          >
            <Icon name="x" size={10} />
          </button>
        </span>
      {/if}
      {#if sortColumn}
        <span class="fp-chip">
          <span class="fp-chip-text">
            <b>{t('data.sortChip')}</b>
            {sortColumn} {sortDir}
          </span>
          <button
            class="fp-chip-x"
            onclick={() => {
              sortColumn = null;
              sortDir = null;
              page = 0;
            }}
            title={t('data.removeSort')}
            aria-label={t('data.removeSort')}
          >
            <Icon name="x" size={10} />
          </button>
        </span>
      {/if}
      {#if debouncedFilter}
        <span class="fp-chip">
          <span class="fp-chip-text">
            <b>{t('data.filterChip')}</b>
            <span>"{debouncedFilter}"</span>
          </span>
          <button
            class="fp-chip-x"
            onclick={() => {
              filter = '';
              debouncedFilter = '';
            }}
            title={t('data.removeFilter')}
            aria-label={t('data.removeFilter')}
          >
            <Icon name="x" size={10} />
          </button>
        </span>
      {/if}
    </div>
  {/if}

  <div class="fp-explorer-grid">
    <table class="fp-result-table">
      <thead>
        <tr>
          {#each fields as field (field.name)}
            {@const meta = columnMeta(field.name)}
            {@const isPk = meta.owner === table && primaryKeys.includes(meta.name)}
            {@const isSorted = sortColumn === field.name}
            {@const dotColor = typeDotColor(field.dataTypeID)}
            <th>
              <button
                style="display:flex;align-items:center;gap:4px;border:none;background:transparent;color:inherit;font:inherit;font-weight:500;padding:0;cursor:pointer;user-select:none;white-space:nowrap;text-align:left"
                onclick={() => {
                  if (!isKeyValue) cycleSort(field.name);
                }}
              >
                {#if dotColor}
                  <span
                    class="fp-type-dot"
                    style={`background:${dotColor}`}
                    title={typeLabel(field.dataTypeID)}
                  ></span>
                {/if}
                {#if isPk}
                  <span class="fp-badge">{t('common.primaryKey')}</span>
                {/if}
                {#if meta.info?.is_nullable === 'YES'}
                  <span class="fp-nullable-badge" title={t('common.nullable')}>?</span>
                {/if}
                <span>{field.name}</span>
                {#if isSorted}
                  <Icon name={sortDir === 'ASC' ? 'chevron-up' : 'chevron-down'} size={11} />
                {/if}
              </button>
            </th>
          {/each}
        </tr>
      </thead>
      <tbody>
        {#each rows as row, index (index)}
          {@const rk = rowKeyFor(row, index)}
          {@const rowEdits = pending.get(rk)}
          <tr>
            {#each fields as field (field.name)}
              {@const meta = columnMeta(field.name)}
              {@const isPk = meta.owner === table && primaryKeys.includes(meta.name)}
              {@const pendingEdit = rowEdits?.get(field.name)}
              {@const isEditing = editing?.rowKey === rk && editing.column === field.name}
              {@const value = pendingEdit ? pendingEdit.newValue : row[field.name]}
              <DataCell
                {field}
                {isPk}
                {pendingEdit}
                {isEditing}
                {value}
                {canEdit}
                editDraft={isEditing ? editDraft : ''}
                onDraft={(next) => (editDraft = next)}
                onBeginEdit={() => beginEdit(row, field.name, rk)}
                onCommitEdit={() => commitEdit(row)}
                onCancelEdit={cancelEdit}
                getCompleteRowObj={() => getCompleteRowObj(row, rk)}
                allFields={fields}
                {primaryKeys}
                {schema}
                {table}
                {dialect}
                onDeleteRow={canEdit ? () => void handleDeleteRow(row, rk) : undefined}
                onOpenRichCell={() => openRichCellFor(rk, field.name, pendingEdit ? pendingEdit.newValue : row[field.name])}
              />
            {/each}
          </tr>
        {/each}
        {#if rows.length === 0 && !loading}
          <tr>
            <td colspan={fields.length || 1}>
              <div style="display:flex;align-items:center;justify-content:center;padding:24px;color:var(--gray-9)">
                {t('data.noRows')}
              </div>
            </td>
          </tr>
        {/if}
      </tbody>
    </table>
  </div>

  <div class="fp-explorer-footer">
    <span>{t('common.page')}</span>
    <input
      class="fp-input sm"
      style="width:56px;text-align:center"
      value={pageInput}
      placeholder="1"
      oninput={(event) => (pageInput = event.currentTarget.value)}
      onfocus={() => (pageInput = String(page + 1))}
      onblur={() => (pageInput = '')}
      onkeydown={(event) => {
        if (event.key === 'Enter') {
          event.preventDefault();
          submitPageInput();
        }
      }}
    />
    <span>/ {totalPages}</span>
    <button
      class="fp-icon-btn sm"
      disabled={page === 0}
      onclick={() => (page = Math.max(0, page - 1))}
      aria-label={t('common.page')}
    >
      <Icon name="chevron-left" size={13} />
    </button>
    <button
      class="fp-icon-btn sm"
      disabled={page + 1 >= totalPages}
      onclick={() => (page = page + 1)}
      aria-label={t('common.page')}
    >
      <Icon name="chevron-right" size={13} />
    </button>
    <span style="margin-left:auto">{t('common.pageSize')}</span>
    <select
      class="fp-select sm"
      style="width:80px"
      value={String(pageSize)}
      onchange={(event) => {
        pageSize = Number.parseInt(event.currentTarget.value, 10);
        page = 0;
      }}
    >
      {#each [25, 50, 100, 200, 500, 1000] as size (size)}
        <option value={String(size)}>{size}</option>
      {/each}
    </select>
  </div>
</div>

<Menu
  open={exportMenuOpen}
  x={exportMenuX}
  y={exportMenuY}
  onClose={() => (exportMenuOpen = false)}
>
  {#if isSql}
    <div class="fp-sublabel" style="padding:4px 9px 2px">{t('data.import')}</div>
    <button
      class="fp-menu-item"
      onclick={() => {
        exportMenuOpen = false;
        csvImportOpen = true;
      }}
    >
      <Icon name="upload" size={13} /> {t('data.importCsv')}
    </button>
    <div class="fp-menu-sep"></div>
  {/if}
  <div class="fp-sublabel" style="padding:4px 9px 2px">{t('data.export')}</div>
  <button class="fp-menu-item" disabled={rows.length === 0} onclick={() => exportRows('csv')}>
    <Icon name="download" size={13} /> {t('data.exportCsvExcel')}
  </button>
  <button class="fp-menu-item" disabled={rows.length === 0} onclick={() => exportRows('json')}>
    <Icon name="download" size={13} /> {t('data.exportJson')}
  </button>
</Menu>

<ApplyDialog
  open={applyOpen}
  statements={updateStatements}
  {applying}
  result={applyResult}
  onApply={applyChanges}
  onClose={() => {
    applyOpen = false;
    applyResult = null;
  }}
/>

<AddRowDialog
  open={addRowOpen}
  onOpenChange={(open) => (addRowOpen = open)}
  {connectionId}
  {schema}
  {table}
  {columns}
  onInserted={load}
/>

<CsvImportDialog
  open={csvImportOpen}
  onOpenChange={(open) => (csvImportOpen = open)}
  {connectionId}
  {schema}
  {table}
  {columns}
  onImported={load}
/>

<FilterBuilderDialog
  open={filterBuilderOpen}
  onOpenChange={(open) => (filterBuilderOpen = open)}
  {connectionId}
  {schema}
  {table}
  {columns}
  initialGroups={advancedGroups}
  initialOuterConjunction={advancedOuterConjunction}
  initialJoins={advancedJoins}
  initialSortColumn={sortColumn}
  initialSortDir={sortDir}
  onApply={handleApplyAdvancedFilter}
/>

<RichCellDrawer
  open={richCell !== null}
  columnName={richCell?.columnName ?? ''}
  columnType={richCell?.columnType ?? ''}
  value={richCell?.value}
  readonly={richCell?.editable === false}
  onSave={saveRichCell}
  onClose={() => (richCell = null)}
/>

<Dialog
  open={explainOpen && isDocument}
  onClose={() => (explainOpen = false)}
  title={t('common.sql')}
  width={820}
>
  <MongoExplainVisualizer rawExplain={null} collection={table} />
</Dialog>

<Dialog
  open={bsonOpen && isDocument}
  onClose={() => (bsonOpen = false)}
  title={t('common.sql')}
  width={720}
>
  <BsonDocumentEditor value={rows[0] ?? {}} readonly={true} />
</Dialog>

<Dialog
  open={storageOpen && isSql}
  onClose={() => (storageOpen = false)}
  title={t('common.name')}
  width={820}
>
  <PgStorageHealthPanel {connectionId} {schema} />
</Dialog>

<DataChartDrawer
  open={chartOpen}
  columns={fields.map((field) => field.name)}
  rows={rows}
  title={table}
  onClose={() => (chartOpen = false)}
/>

<DataProfileBenchDrawer
  open={profileOpen}
  {connectionId}
  columns={fields.map((field) => field.name)}
  {rows}
  onClose={() => (profileOpen = false)}
/>

<ScriptPluginDrawer
  open={scriptOpen}
  columns={fields.map((field) => field.name)}
  {rows}
  onApplyRows={(_nextColumns, nextRows) => (rows = nextRows)}
  onClose={() => (scriptOpen = false)}
/>
