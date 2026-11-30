<script lang="ts">
  import { t } from '@/lib/i18n';
  import Icon from './Icon.svelte';
  import {
    buildAlterPublicationAddTablesSql,
    buildCreatePartitionSql,
    buildCreatePublicationSql,
    buildCreateSubscriptionSql,
    buildPartitionedTableSql,
    buildPartitionTreeQuery,
    buildPublicationCatalogQuery,
    buildReplicationStatsQuery,
    buildRoutineCallTemplate,
    buildRoutineCatalogQuery,
    buildSubscriptionCatalogQuery,
    redactConninfo,
    type PartitionStrategy,
    type RoutineKind,
  } from '@/lib/pgAdvancedOps';

  let {
    open = false,
    onClose,
  }: {
    open?: boolean;
    onClose: () => void;
  } = $props();

  type Tab = 'replication' | 'partitions' | 'routines';

  const STRATEGIES: PartitionStrategy[] = ['range', 'list', 'hash'];
  const KINDS: RoutineKind[] = ['function', 'procedure'];

  let tab = $state<Tab>('replication');
  let error = $state('');

  let pubName = $state('app_pub');
  let pubTables = $state('public.users, public.orders');
  let pubAddName = $state('app_pub');
  let pubAddTables = $state('public.events');
  let subName = $state('app_sub');
  let subPublication = $state('app_pub');
  let subConninfo = $state('postgres://user:password@host:5432/db');
  let subSlot = $state('');

  let partSchema = $state('public');
  let partParent = $state('events');
  let partColumns = $state('id bigint, created_at timestamptz');
  let partKeys = $state('created_at');
  let partStrategy = $state<PartitionStrategy>('range');
  let partChildName = $state('events_2024');
  let partFrom = $state('2024-01-01');
  let partTo = $state('2025-01-01');
  let partValues = $state('eu, apac');
  let partModulus = $state(4);
  let partRemainder = $state(0);

  let routineSchema = $state('public');
  let routineName = $state('add_user');
  let routineKind = $state<RoutineKind>('function');
  let routineArgs = $state('p_email text = a@b.com, p_count int = 3');

  function splitList(value: string): string[] {
    return value
      .split(',')
      .map((item) => item.trim())
      .filter(Boolean);
  }

  function run(builder: () => string): void {
    try {
      error = builder();
    } catch (caught) {
      error = caught instanceof Error ? caught.message : t('common.unknownError');
    }
  }

  function publicationSql(): void {
    run(() => buildCreatePublicationSql({ name: pubName, tables: splitList(pubTables) }));
  }

  function addTablesSql(): void {
    run(() => buildAlterPublicationAddTablesSql(pubAddName, splitList(pubAddTables)));
  }

  function subscriptionSql(): void {
    run(() =>
      buildCreateSubscriptionSql({
        name: subName,
        publicationName: subPublication,
        conninfo: subConninfo,
        slotName: subSlot.trim() || undefined,
      })
    );
  }

  function partitionedTableSql(): void {
    run(() =>
      buildPartitionedTableSql({
        schema: partSchema,
        name: partParent,
        columns: splitList(partColumns).map((item) => {
          const [name, dataType = 'text'] = item.split(/\s+/);
          return { name, dataType };
        }),
        partitionBy: partStrategy,
        partitionColumns: splitList(partKeys),
      })
    );
  }

  function partitionSql(): void {
    run(() => {
      const common = { schema: partSchema, parent: partParent, name: partChildName, strategy: partStrategy };
      if (partStrategy === 'range') {
        return buildCreatePartitionSql({ ...common, from: splitList(partFrom), to: splitList(partTo) });
      }
      if (partStrategy === 'list') return buildCreatePartitionSql({ ...common, values: splitList(partValues) });
      return buildCreatePartitionSql({ ...common, modulus: partModulus, remainder: partRemainder });
    });
  }

  function routineSql(): void {
    run(() =>
      buildRoutineCallTemplate({
        schema: routineSchema,
        name: routineName,
        kind: routineKind,
        args: splitList(routineArgs).map((item) => {
          const [name, dataType = 'text', ...rest] = item.split(/\s+/);
          const defaultValue = rest.join(' ').replace(/^=\s*/, '');
          return { name, dataType, defaultValue: defaultValue || undefined };
        }),
      })
    );
  }

  function catalog(kind: 'publication' | 'subscription' | 'replication' | 'partitions' | 'routines'): void {
    run(() => {
      if (kind === 'publication') return buildPublicationCatalogQuery();
      if (kind === 'subscription') return buildSubscriptionCatalogQuery();
      if (kind === 'replication') return buildReplicationStatsQuery();
      if (kind === 'partitions') return buildPartitionTreeQuery(partSchema, partParent);
      return buildRoutineCatalogQuery(routineSchema, routineName);
    });
  }

  function handleKeydown(event: KeyboardEvent): void {
    if (open && event.key === 'Escape') {
      event.stopPropagation();
      onClose();
    }
  }
</script>

<svelte:window onkeydown={handleKeydown} />

{#if open}
  <div
    class="fp-pg-advanced-overlay"
    role="presentation"
    style="position:fixed;inset:0;z-index:86;display:flex;justify-content:center;align-items:center;background:rgba(0,0,0,0.45)"
    onclick={(event) => {
      if (event.target === event.currentTarget) onClose();
    }}
  >
    <div
      class="fp-pg-advanced-dialog"
      role="dialog"
      aria-modal="true"
      aria-label={t('workspaceTools.title')}
      style="width:min(900px,96vw);max-height:90vh;display:flex;flex-direction:column;background:var(--color-panel-solid,var(--gray-1));border:1px solid var(--gray-a5);border-radius:6px"
    >
      <div style="display:flex;align-items:center;gap:8px;padding:10px 14px;border-bottom:1px solid var(--gray-a5)">
        <span style="flex:1;font-weight:600">PostgreSQL</span>
        <button class="fp-icon-btn sm" onclick={onClose} aria-label={t('common.close')}>
          <Icon name="x" size={13} />
        </button>
      </div>

      <div style="display:flex;gap:4px;padding:8px 14px;border-bottom:1px solid var(--gray-a4)">
        {#each ['replication', 'partitions', 'routines'] as item (item)}
          <button
            type="button"
            class="fp-btn ghost sm"
            data-active={tab === item}
            aria-pressed={tab === item}
            onclick={() => (tab = item as Tab)}
            style="text-transform:uppercase"
          >
            {item}
          </button>
        {/each}
      </div>

      <div style="flex:1;min-height:0;overflow:auto;padding:14px">
        {#if tab === 'replication'}
          <div style="display:flex;flex-wrap:wrap;gap:8px;align-items:flex-end">
            <div class="fp-field"><label for="pub-name">{t('common.name')}</label><input id="pub-name" class="fp-input sm" bind:value={pubName} /></div>
            <div class="fp-field" style="flex:2"><label for="pub-tables">TABLE</label><input id="pub-tables" class="fp-input sm" bind:value={pubTables} /></div>
            <button class="fp-btn soft sm" onclick={publicationSql}>CREATE</button>
            <button class="fp-btn ghost sm" onclick={() => catalog('publication')}>SELECT</button>
          </div>
          <div style="display:flex;flex-wrap:wrap;gap:8px;align-items:flex-end;margin-top:10px">
            <div class="fp-field"><label for="pub-add">{t('common.name')}</label><input id="pub-add" class="fp-input sm" bind:value={pubAddName} /></div>
            <div class="fp-field" style="flex:2"><label for="pub-add-tables">TABLE</label><input id="pub-add-tables" class="fp-input sm" bind:value={pubAddTables} /></div>
            <button class="fp-btn soft sm" onclick={addTablesSql}>ALTER</button>
          </div>
          <div style="display:flex;flex-wrap:wrap;gap:8px;align-items:flex-end;margin-top:10px">
            <div class="fp-field"><label for="sub-name">{t('common.name')}</label><input id="sub-name" class="fp-input sm" bind:value={subName} /></div>
            <div class="fp-field"><label for="sub-pub">PUBLICATION</label><input id="sub-pub" class="fp-input sm" bind:value={subPublication} /></div>
            <div class="fp-field" style="flex:2"><label for="sub-conn">CONNECTION</label><input id="sub-conn" class="fp-input sm" bind:value={subConninfo} /></div>
            <div class="fp-field"><label for="sub-slot">SLOT</label><input id="sub-slot" class="fp-input sm" bind:value={subSlot} /></div>
            <button class="fp-btn soft sm" onclick={subscriptionSql}>CREATE</button>
            <button class="fp-btn ghost sm" onclick={() => catalog('subscription')}>SELECT</button>
            <button class="fp-btn ghost sm" onclick={() => catalog('replication')}>LSN</button>
          </div>
          <div class="fp-sublabel" style="margin-top:8px">{redactConninfo(subConninfo)}</div>
        {:else if tab === 'partitions'}
          <div style="display:flex;flex-wrap:wrap;gap:8px;align-items:flex-end">
            <div class="fp-field"><label for="part-schema">SCHEMA</label><input id="part-schema" class="fp-input sm" bind:value={partSchema} /></div>
            <div class="fp-field"><label for="part-parent">TABLE</label><input id="part-parent" class="fp-input sm" bind:value={partParent} /></div>
            <div class="fp-field" style="flex:2"><label for="part-cols">COLUMNS</label><input id="part-cols" class="fp-input sm" bind:value={partColumns} /></div>
            <div class="fp-field"><label for="part-keys">KEYS</label><input id="part-keys" class="fp-input sm" bind:value={partKeys} /></div>
            <div class="fp-field"><label for="part-strategy" style="text-transform:uppercase">partition</label>
              <select id="part-strategy" class="fp-select sm" bind:value={partStrategy}>
                {#each STRATEGIES as strategy (strategy)}<option value={strategy}>{strategy.toUpperCase()}</option>{/each}
              </select>
            </div>
            <button class="fp-btn soft sm" onclick={partitionedTableSql}>CREATE</button>
            <button class="fp-btn ghost sm" onclick={() => catalog('partitions')}>SELECT</button>
          </div>
          <div style="display:flex;flex-wrap:wrap;gap:8px;align-items:flex-end;margin-top:10px">
            <div class="fp-field"><label for="part-child">PARTITION</label><input id="part-child" class="fp-input sm" bind:value={partChildName} /></div>
            {#if partStrategy === 'range'}
              <div class="fp-field"><label for="part-from">FROM</label><input id="part-from" class="fp-input sm" bind:value={partFrom} /></div>
              <div class="fp-field"><label for="part-to">TO</label><input id="part-to" class="fp-input sm" bind:value={partTo} /></div>
            {:else if partStrategy === 'list'}
              <div class="fp-field" style="flex:2"><label for="part-values">IN</label><input id="part-values" class="fp-input sm" bind:value={partValues} /></div>
            {:else}
              <div class="fp-field"><label for="part-mod">MODULUS</label><input id="part-mod" class="fp-input sm" type="number" bind:value={partModulus} /></div>
              <div class="fp-field"><label for="part-rem">REMAINDER</label><input id="part-rem" class="fp-input sm" type="number" bind:value={partRemainder} /></div>
            {/if}
            <button class="fp-btn soft sm" onclick={partitionSql}>ATTACH</button>
          </div>
        {:else}
          <div style="display:flex;flex-wrap:wrap;gap:8px;align-items:flex-end">
            <div class="fp-field"><label for="routine-schema">SCHEMA</label><input id="routine-schema" class="fp-input sm" bind:value={routineSchema} /></div>
            <div class="fp-field"><label for="routine-name">ROUTINE</label><input id="routine-name" class="fp-input sm" bind:value={routineName} /></div>
            <div class="fp-field"><label for="routine-kind">KIND</label>
              <select id="routine-kind" class="fp-select sm" bind:value={routineKind}>
                {#each KINDS as kind (kind)}<option value={kind}>{kind.toUpperCase()}</option>{/each}
              </select>
            </div>
            <div class="fp-field" style="flex:2"><label for="routine-args">ARGS</label><input id="routine-args" class="fp-input sm" bind:value={routineArgs} /></div>
            <button class="fp-btn soft sm" onclick={routineSql}>CALL</button>
            <button class="fp-btn ghost sm" onclick={() => catalog('routines')}>SELECT</button>
          </div>
        {/if}

        <textarea
          class="fp-textarea"
          style="width:100%;min-height:220px;margin-top:14px;font-family:var(--font-mono,monospace)"
          value={error}
          readonly
          aria-label={t('common.sql')}
        ></textarea>
      </div>

      <div style="display:flex;justify-content:flex-end;padding:10px 14px;border-top:1px solid var(--gray-a5)">
        <button class="fp-btn ghost" onclick={onClose}>{t('common.close')}</button>
      </div>
    </div>
  </div>
{/if}
