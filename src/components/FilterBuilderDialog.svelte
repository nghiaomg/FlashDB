<script lang="ts">
  import { untrack } from 'svelte';
  import Dialog from './ui/Dialog.svelte';
  import Icon from './Icon.svelte';
  import Tip from './ui/Tip.svelte';
  import SearchableSelect from './SearchableSelect.svelte';
  import { bridge } from '@/lib/bridge';
  import { dialectFor } from '@/lib/dialect';
  import { kindOf } from '@/stores/connections.svelte';
  import { t } from '@/lib/i18n';
  import type { ColumnInfo, FilterGroup, FilterRule, JoinConfig } from '@/types';

  let {
    open,
    onOpenChange,
    connectionId,
    schema,
    table,
    columns,
    initialGroups,
    initialOuterConjunction = 'AND',
    initialJoins,
    initialSortColumn,
    initialSortDir,
    onApply,
  }: {
    open: boolean;
    onOpenChange: (open: boolean) => void;
    connectionId: string;
    schema: string;
    table: string;
    columns: ColumnInfo[];
    initialGroups?: FilterGroup[];
    initialOuterConjunction?: 'AND' | 'OR';
    initialJoins?: JoinConfig[];
    initialSortColumn?: string | null;
    initialSortDir?: 'ASC' | 'DESC' | null;
    onApply: (
      groups: FilterGroup[],
      outerConjunction: 'AND' | 'OR',
      joins: JoinConfig[],
      sortColumn: string | null,
      sortDir: 'ASC' | 'DESC' | null
    ) => void;
  } = $props();

  type Tab = 'filters' | 'sorts' | 'joins';
  type JoinType = JoinConfig['type'];

  const JOIN_TYPES: JoinType[] = ['LEFT JOIN', 'INNER JOIN', 'RIGHT JOIN', 'FULL JOIN'];
  const BASE_OPERATORS = [
    '=',
    '!=',
    '<',
    '<=',
    '>',
    '>=',
    'LIKE',
    'NOT LIKE',
    'ILIKE',
    'NOT ILIKE',
    'IS NULL',
    'IS NOT NULL',
    'IN',
    'NOT IN',
  ];

  let activeTab = $state<Tab>('filters');
  let outerConjunction = $state<'AND' | 'OR'>('AND');
  let groups = $state<FilterGroup[]>([]);
  let joins = $state<JoinConfig[]>([]);
  let sortColumn = $state<string | null>(null);
  let sortDir = $state<'ASC' | 'DESC' | null>(null);
  let allTables = $state<{ table_name: string }[]>([]);
  let joinedColumnsCache = $state<Record<string, ColumnInfo[]>>({});

  let dialect = $derived(dialectFor(kindOf(connectionId)));
  let operators = $derived(
    dialect.supportsIlike ? BASE_OPERATORS : BASE_OPERATORS.filter((op) => !op.includes('ILIKE'))
  );

  function uid(prefix: string): string {
    return `${prefix}-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`;
  }

  function emptyRule(): FilterRule {
    return { id: uid('r'), column: '', operator: '=', value: '' };
  }

  function emptyGroup(): FilterGroup {
    return { id: uid('g'), conjunction: 'AND', rules: [emptyRule()] };
  }

  function clone<T>(value: T): T {
    return JSON.parse(JSON.stringify(value)) as T;
  }

  $effect(() => {
    if (!open) return;
    const seedGroups = initialGroups;
    const seedJoins = initialJoins;
    outerConjunction = initialOuterConjunction;
    sortColumn = initialSortColumn ?? null;
    sortDir = initialSortDir ?? null;
    groups = seedGroups && seedGroups.length > 0 ? clone(seedGroups) : [emptyGroup()];
    joins = seedJoins && seedJoins.length > 0 ? clone(seedJoins) : [];
    activeTab = 'filters';
    allTables = [];
    joinedColumnsCache = {};
  });

  $effect(() => {
    if (!open) return;
    const conn = connectionId;
    const currentSchema = schema;
    void (async () => {
      try {
        const response = await bridge.schema.tables(conn, currentSchema);
        if (response.ok) allTables = response.rows ?? [];
      } catch {
        allTables = [];
      }
    })();
  });

  async function ensureJoinedColumns(target: string) {
    if (!target || joinedColumnsCache[target]) return;
    try {
      const response = await bridge.schema.columns(connectionId, schema, target);
      if (response.ok) {
        joinedColumnsCache = { ...joinedColumnsCache, [target]: response.rows ?? [] };
      }
    } catch {
      // The join target stays empty until it can be loaded.
    }
  }

  $effect(() => {
    if (!open) return;
    const targets = joins.map((join) => join.table).filter((name) => name !== '');
    untrack(() => {
      for (const target of targets) void ensureJoinedColumns(target);
    });
  });

  function addGroup() {
    groups = [...groups, emptyGroup()];
  }

  function deleteGroup(groupId: string) {
    const next = groups.filter((group) => group.id !== groupId);
    groups = next.length === 0 ? [emptyGroup()] : next;
  }

  function addRule(groupId: string) {
    groups = groups.map((group) =>
      group.id === groupId ? { ...group, rules: [...group.rules, emptyRule()] } : group
    );
  }

  function deleteRule(groupId: string, ruleId: string) {
    groups = groups.map((group) => {
      if (group.id !== groupId) return group;
      const nextRules = group.rules.filter((rule) => rule.id !== ruleId);
      return {
        ...group,
        rules: nextRules.length === 0 ? [emptyRule()] : nextRules,
      };
    });
  }

  function updateRule(groupId: string, ruleId: string, updates: Partial<FilterRule>) {
    groups = groups.map((group) => {
      if (group.id !== groupId) return group;
      return {
        ...group,
        rules: group.rules.map((rule) => {
          if (rule.id !== ruleId) return rule;
          const updated = { ...rule, ...updates };
          if (updates.operator === 'IS NULL' || updates.operator === 'IS NOT NULL') {
            updated.value = '';
          }
          return updated;
        }),
      };
    });
  }

  function updateGroupConjunction(groupId: string, conjunction: 'AND' | 'OR') {
    groups = groups.map((group) => (group.id === groupId ? { ...group, conjunction } : group));
  }

  function addJoin() {
    joins = [
      ...joins,
      {
        id: uid('j'),
        type: 'LEFT JOIN',
        schema,
        table: '',
        sourceColumn: columns[0]?.column_name ?? '',
        targetColumn: '',
      },
    ];
  }

  function deleteJoin(id: string) {
    joins = joins.filter((join) => join.id !== id);
  }

  function updateJoin(id: string, updates: Partial<JoinConfig>) {
    joins = joins.map((join) => (join.id === id ? { ...join, ...updates } : join));
    if (updates.table) void ensureJoinedColumns(updates.table);
  }

  function clearAll() {
    outerConjunction = 'AND';
    groups = [emptyGroup()];
    joins = [];
    sortColumn = null;
    sortDir = null;
  }

  function handleApply() {
    const cleanedGroups = groups
      .map((group) => ({ ...group, rules: group.rules.filter((rule) => rule.column !== '') }))
      .filter((group) => group.rules.length > 0);
    const cleanedJoins = joins.filter((join) => join.table !== '' && join.targetColumn !== '');
    onApply(cleanedGroups, outerConjunction, cleanedJoins, sortColumn, sortDir);
    onOpenChange(false);
  }

  let availableColumns = $derived.by(() => {
    if (joins.length === 0) {
      return columns.map((column) => ({
        value: column.column_name,
        label: column.column_name,
      }));
    }
    const main = columns.map((column) => ({
      value: `${table}.${column.column_name}`,
      label: `${table}.${column.column_name}`,
    }));
    const joined: { value: string; label: string }[] = [];
    for (const join of joins) {
      if (!join.table) continue;
      for (const column of joinedColumnsCache[join.table] ?? []) {
        joined.push({
          value: `${join.table}.${column.column_name}`,
          label: `${join.table}.${column.column_name}`,
        });
      }
    }
    return [...main, ...joined];
  });

  let tableOptions = $derived(
    allTables
      .filter((item) => item.table_name !== table)
      .map((item) => ({ value: item.table_name, label: item.table_name }))
  );

  let sourceColumnOptions = $derived(
    columns.map((column) => ({
      value: column.column_name,
      label: `${table}.${column.column_name}`,
    }))
  );

  function targetColumnOptions(join: JoinConfig): { value: string; label: string }[] {
    return (joinedColumnsCache[join.table] ?? []).map((column) => ({
      value: column.column_name,
      label: `${join.table}.${column.column_name}`,
    }));
  }

  function operatorLabel(value: string): string {
    switch (value) {
      case 'ILIKE':
        return t('filterBuilder.operators.ilike');
      case 'NOT ILIKE':
        return t('filterBuilder.operators.notIlike');
      case 'IN':
        return t('filterBuilder.operators.in');
      case 'NOT IN':
        return t('filterBuilder.operators.notIn');
      default:
        return value;
    }
  }

  let cleanedGroupsCount = $derived(
    groups.filter((group) => group.rules.some((rule) => rule.column !== '')).length
  );
</script>

<Dialog
  {open}
  onClose={() => onOpenChange(false)}
  title={t('filterBuilder.title')}
  description={t('filterBuilder.description')}
  width={700}
>
  <div class="fp-tabnav" style="margin-bottom:12px">
    <button data-active={activeTab === 'filters'} onclick={() => (activeTab = 'filters')}>
      <Icon name="filter" size={12} />
      {t('filterBuilder.filters')}
      {#if cleanedGroupsCount > 0}
        <span class="fp-badge blue">{cleanedGroupsCount}</span>
      {/if}
    </button>
    <button data-active={activeTab === 'sorts'} onclick={() => (activeTab = 'sorts')}>
      <Icon name="sort" size={12} />
      {t('filterBuilder.sort')}
      {#if sortColumn}
        <span class="fp-badge blue">1</span>
      {/if}
    </button>
    <button data-active={activeTab === 'joins'} onclick={() => (activeTab = 'joins')}>
      <Icon name="link" size={12} />
      {t('filterBuilder.tableJoins')}
      {#if joins.length > 0}
        <span class="fp-badge blue">{joins.length}</span>
      {/if}
    </button>
  </div>

  {#if activeTab === 'filters'}
    <div style="display:flex;flex-direction:column;gap:12px">
      <div class="fp-row" style="flex-wrap:wrap">
        <span class="fp-label">{t('filterBuilder.match')}</span>
        <select
          class="fp-select sm"
          style="width:auto"
          value={outerConjunction}
          onchange={(event) => (outerConjunction = event.currentTarget.value as 'AND' | 'OR')}
        >
          <option value="AND">{t('filterBuilder.matchAll')}</option>
          <option value="OR">{t('filterBuilder.matchAny')}</option>
        </select>
        <span class="fp-sublabel">{t('filterBuilder.ofFollowingGroups')}</span>
      </div>

      {#each groups as group, groupIndex (group.id)}
        <div class="fp-filter-group">
          <div class="fp-filter-group-head">
            <span style="color:var(--accent-11);font-weight:600;font-size:12.5px">
              {t('filterBuilder.groupTitle', { n: groupIndex + 1 })}
            </span>
            <span class="fp-sublabel">{t('filterBuilder.rulesConnectVia')}</span>
            <select
              class="fp-select sm"
              style="width:auto"
              value={group.conjunction}
              onchange={(event) =>
                updateGroupConjunction(group.id, event.currentTarget.value as 'AND' | 'OR')}
            >
              <option value="AND">{t('filterBuilder.andAll')}</option>
              <option value="OR">{t('filterBuilder.orAny')}</option>
            </select>
            <span style="margin-left:auto">
              <Tip text={t('filterBuilder.deleteGroup')}>
                <button
                  class="fp-icon-btn sm danger"
                  aria-label={t('filterBuilder.deleteGroup')}
                  onclick={() => deleteGroup(group.id)}
                >
                  <Icon name="x" size={12} />
                </button>
              </Tip>
            </span>
          </div>

          {#each group.rules as rule (rule.id)}
            <div class="fp-filter-rule">
              <div style="width:220px;flex-shrink:0">
                <SearchableSelect
                  options={availableColumns}
                  value={rule.column}
                  placeholder={t('filterBuilder.selectColumn')}
                  onSelect={(value) => updateRule(group.id, rule.id, { column: value })}
                  small
                />
              </div>
              <select
                class="fp-select sm"
                style="width:150px;flex-shrink:0"
                value={rule.operator}
                onchange={(event) =>
                  updateRule(group.id, rule.id, { operator: event.currentTarget.value })}
              >
                {#each operators as operator (operator)}
                  <option value={operator}>{operatorLabel(operator)}</option>
                {/each}
              </select>
              <input
                class="fp-input sm"
                style="flex:1;min-width:90px"
                placeholder={t('filterBuilder.valuePlaceholder')}
                value={rule.value}
                disabled={rule.operator === 'IS NULL' || rule.operator === 'IS NOT NULL'}
                oninput={(event) =>
                  updateRule(group.id, rule.id, { value: event.currentTarget.value })}
              />
              <Tip text={t('filterBuilder.deleteRule')}>
                <button
                  class="fp-icon-btn sm danger"
                  aria-label={t('filterBuilder.deleteRule')}
                  onclick={() => deleteRule(group.id, rule.id)}
                >
                  <Icon name="trash" size={12} />
                </button>
              </Tip>
            </div>
          {/each}

          <button class="fp-btn ghost xs" onclick={() => addRule(group.id)}>
            <Icon name="plus" size={12} />
            {t('filterBuilder.addRule')}
          </button>
        </div>
      {/each}

      <button class="fp-btn soft sm" style="align-self:flex-start" onclick={addGroup}>
        <Icon name="plus" size={12} />
        {t('filterBuilder.addGroup')}
      </button>
    </div>
  {:else if activeTab === 'sorts'}
    <div class="fp-filter-group" style="padding:14px">
      <div style="display:flex;flex-direction:column;gap:14px">
        <span style="font-weight:600;font-size:13px">{t('filterBuilder.sortTitle')}</span>

        <div class="fp-field">
          <span class="fp-label">{t('filterBuilder.sortColumn')}</span>
          <SearchableSelect
            options={availableColumns}
            value={sortColumn ?? ''}
            placeholder={t('filterBuilder.sortPlaceholder')}
            onSelect={(value) => {
              sortColumn = value || null;
              if (!sortColumn) sortDir = null;
              else if (!sortDir) sortDir = 'ASC';
            }}
          />
        </div>

        <div class="fp-field">
          <span class="fp-label">{t('filterBuilder.direction')}</span>
          <select
            class="fp-select"
            disabled={!sortColumn}
            value={sortDir ?? 'ASC'}
            onchange={(event) => (sortDir = event.currentTarget.value as 'ASC' | 'DESC')}
          >
            <option value="ASC">{t('filterBuilder.ascending')}</option>
            <option value="DESC">{t('filterBuilder.descending')}</option>
          </select>
        </div>

        {#if sortColumn}
          <button
            class="fp-btn ghost sm"
            style="align-self:flex-end"
            onclick={() => {
              sortColumn = null;
              sortDir = null;
            }}
          >
            {t('filterBuilder.clearSort')}
          </button>
        {/if}
      </div>
    </div>
  {:else}
    <div style="display:flex;flex-direction:column;gap:10px">
      <div class="fp-row" style="flex-wrap:wrap">
        <span class="fp-sublabel" style="flex:1;min-width:180px">{t('filterBuilder.joinsHelp')}</span>
        <button class="fp-btn soft sm" onclick={addJoin}>
          <Icon name="plus" size={12} />
          {t('filterBuilder.addJoin')}
        </button>
      </div>

      {#if joins.length === 0}
        <div class="fp-sublabel" style="text-align:center;padding:16px;font-style:italic">
          {t('filterBuilder.noJoins')}
        </div>
      {:else}
        {#each joins as join (join.id)}
          <div class="fp-filter-group">
            <div class="fp-filter-group-head">
              <select
                class="fp-select sm"
                style="width:120px"
                value={join.type}
                onchange={(event) =>
                  updateJoin(join.id, { type: event.currentTarget.value as JoinType })}
              >
                {#each JOIN_TYPES as joinType (joinType)}
                  <option value={joinType}>{joinType}</option>
                {/each}
              </select>
              <div style="width:180px">
                <SearchableSelect
                  options={tableOptions}
                  value={join.table}
                  placeholder={t('filterBuilder.selectTable')}
                  onSelect={(value) => updateJoin(join.id, { table: value, targetColumn: '' })}
                  small
                />
              </div>
              <span style="margin-left:auto">
                <Tip text={t('filterBuilder.deleteJoin')}>
                  <button
                    class="fp-icon-btn sm danger"
                    aria-label={t('filterBuilder.deleteJoin')}
                    onclick={() => deleteJoin(join.id)}
                  >
                    <Icon name="trash" size={12} />
                  </button>
                </Tip>
              </span>
            </div>

            <div
              class="fp-row"
              style="background:var(--gray-a2);padding:6px 8px;border-radius:4px;flex-wrap:wrap"
            >
              <span class="fp-sublabel">{t('filterBuilder.on')}</span>
              <div style="width:160px">
                <SearchableSelect
                  options={sourceColumnOptions}
                  value={join.sourceColumn}
                  placeholder={t('filterBuilder.sourceColumn')}
                  onSelect={(value) => updateJoin(join.id, { sourceColumn: value })}
                  small
                />
              </div>
              <span class="fp-sublabel">=</span>
              <div style="width:160px">
                <SearchableSelect
                  options={targetColumnOptions(join)}
                  value={join.targetColumn}
                  placeholder={t('filterBuilder.targetColumn')}
                  onSelect={(value) => updateJoin(join.id, { targetColumn: value })}
                  disabled={!join.table}
                  small
                />
              </div>
            </div>
          </div>
        {/each}
      {/if}
    </div>
  {/if}

  {#snippet footer()}
    <button class="fp-btn ghost" style="margin-right:auto" onclick={clearAll}>
      {t('filterBuilder.clearAll')}
    </button>
    <button class="fp-btn ghost" onclick={() => onOpenChange(false)}>{t('common.cancel')}</button>
    <button class="fp-btn solid" onclick={handleApply}>{t('filterBuilder.applyFiltersSort')}</button>
  {/snippet}
</Dialog>
