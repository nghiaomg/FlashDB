<script lang="ts">
  import Dialog from './ui/Dialog.svelte';
  import Icon from './Icon.svelte';
  import Tip from './ui/Tip.svelte';
  import { bridge } from '@/lib/bridge';
  import { t } from '@/lib/i18n';
  import {
    analyzeMongoExplain,
    analyzeMongoSchema,
    buildCollModValidationCommand,
    buildCreateMongoIndexCommand,
    buildSchemaSamplePipeline,
    formatExtendedJson,
    parseExtendedJson,
    parseIndexStatsRows,
    type MongoExplainAnalysis,
    type MongoIndexStat,
    type MongoSchemaAnalysis,
  } from '@/lib/mongoCompass';

  let {
    open = false,
    connectionId,
    database = '',
    collection,
    sampleDocs = [],
    onClose,
  }: {
    open?: boolean;
    connectionId: string;
    database?: string;
    collection: string;
    sampleDocs?: Record<string, unknown>[];
    onClose: () => void;
  } = $props();

  type Tab = 'schema' | 'bson' | 'indexes' | 'explain';
  const TABS: Tab[] = ['schema', 'bson', 'indexes', 'explain'];

  let activeTab = $state<Tab>('schema');
  let docs = $state<Record<string, unknown>[]>([]);
  let schema = $state<MongoSchemaAnalysis>({ documentCount: 0, fields: [] });
  let indexes = $state<MongoIndexStat[]>([]);
  let explain = $state<MongoExplainAnalysis | null>(null);
  let bsonText = $state('{}');
  let bsonError = $state('');
  let error = $state('');
  let loading = $state(false);

  let sampleSize = $state(500);
  let indexTtl = $state(0);
  let indexUnique = $state(false);
  let validationLevel = $state<'strict' | 'moderate'>('moderate');
  let validationAction = $state<'error' | 'warn'>('warn');

  let samplePipeline = $derived(JSON.stringify(buildSchemaSamplePipeline(sampleSize), null, 2));
  let createIndexCommand = $derived(
    buildCreateMongoIndexCommand(collection, { createdAt: 1 }, {
      unique: indexUnique,
      ...(indexTtl > 0 ? { ttlSeconds: indexTtl } : {}),
    })
  );
  let validationCommand = $derived(
    buildCollModValidationCommand(collection, { required: ['_id'] }, validationLevel, validationAction)
  );

  function docsFromRows(rows: Record<string, unknown>[]): Record<string, unknown>[] {
    return rows
      .map((row) => {
        const candidate = row.doc ?? row.document ?? row;
        return candidate && typeof candidate === 'object' && !Array.isArray(candidate)
          ? (candidate as Record<string, unknown>)
          : null;
      })
      .filter((doc): doc is Record<string, unknown> => doc !== null);
  }

  async function runCommand(command: Record<string, unknown>): Promise<Record<string, unknown>[]> {
    if (!connectionId) return [];
    const res = await bridge.query.run(connectionId, JSON.stringify(command));
    if (!res.ok) throw new Error(res.error || 'query failed');
    return res.rows ?? [];
  }

  function analyze(docsToUse: Record<string, unknown>[]): void {
    docs = docsToUse;
    schema = analyzeMongoSchema(docsToUse);
  }

  async function refresh(): Promise<void> {
    loading = true;
    error = '';
    try {
      const rows = await runCommand({
        database,
        collection,
        operation: 'find',
        pipeline: buildSchemaSamplePipeline(sampleSize),
      });
      const loaded = docsFromRows(rows);
      analyze(loaded.length > 0 ? loaded : sampleDocs);
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
      analyze(sampleDocs);
    } finally {
      loading = false;
    }
  }

  async function refreshIndexes(): Promise<void> {
    loading = true;
    error = '';
    try {
      const rows = await runCommand({
        database,
        collection,
        operation: 'aggregate',
        pipeline: [{ $indexStats: {} }],
      });
      indexes = parseIndexStatsRows(rows);
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
      indexes = [];
    } finally {
      loading = false;
    }
  }

  async function refreshExplain(): Promise<void> {
    loading = true;
    error = '';
    try {
      const rows = await runCommand({
        database,
        collection,
        operation: 'find',
        filter: {},
        explain: true,
      });
      explain = rows.length > 0 ? analyzeMongoExplain(rows[0]) : null;
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
      explain = null;
    } finally {
      loading = false;
    }
  }

  function parseBson(): void {
    bsonError = '';
    try {
      bsonText = formatExtendedJson(parseExtendedJson(bsonText));
    } catch (err) {
      bsonError = err instanceof Error ? err.message : String(err);
    }
  }

  function tabLabel(tab: Tab): string {
    if (tab === 'schema') return t('snippets.folders.schema');
    if (tab === 'indexes') return t('table.indexes');
    if (tab === 'explain') return t('query.explain');
    return 'bson';
  }

  $effect(() => {
    if (!open) return;
    analyze(sampleDocs);
  });
</script>

<Dialog {open} {onClose} title={collection} width={820}>
  <div style="display:flex;flex-direction:column;gap:10px">
    <div style="display:flex;gap:4px;border-bottom:1px solid var(--gray-a5);padding-bottom:6px">
      {#each TABS as tab (tab)}
        <button
          class="fp-btn sm"
          class:soft={activeTab !== tab}
          class:solid={activeTab === tab}
          onclick={() => (activeTab = tab)}
        >
          <span style={tab === 'bson' ? 'text-transform:uppercase' : ''}>{tabLabel(tab)}</span>
        </button>
      {/each}
      <div style="margin-left:auto">
        <Tip text={t('common.refresh')}>
          <button class="fp-icon-btn sm" onclick={refresh} aria-label={t('common.refresh')}>
            <Icon name="refresh" size={13} />
          </button>
        </Tip>
      </div>
    </div>

    {#if error}
      <div class="fp-error">{error}</div>
    {/if}
    {#if loading}
      <div class="fp-result-meta">{t('common.loading')}</div>
    {/if}

    {#if activeTab === 'schema'}
      <div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap">
        <span class="fp-result-meta">{t('common.pageSize')}</span>
        <input class="fp-input sm" type="number" min="1" max="10000" bind:value={sampleSize} />
        <code class="fp-result-meta">{samplePipeline}</code>
      </div>
      <div style="overflow:auto;max-height:420px">
        <table class="fp-result-table">
          <thead>
            <tr>
              <th>{t('common.name')}</th>
              <th>%</th>
              <th>{t('common.type')}</th>
              <th><span style="text-transform:uppercase">bson</span></th>
            </tr>
          </thead>
          <tbody>
            {#each schema.fields as field (field.path)}
              <tr>
                <td title={field.path}>{field.path}</td>
                <td>{field.presencePercent}%</td>
                <td>{Object.keys(field.types).join(',')}</td>
                <td>{field.hasMixedTypes ? 'mixed' : 'single'}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {:else if activeTab === 'bson'}
      <textarea
        class="fp-input"
        style="width:100%;min-height:220px;font-family:monospace"
        spellcheck="false"
        bind:value={bsonText}
      ></textarea>
      {#if bsonError}<div class="fp-error">{bsonError}</div>{/if}
      <div style="display:flex;gap:6px">
        <button class="fp-btn sm soft" onclick={parseBson}>{t('query.format')}</button>
        <span class="fp-result-meta"><span style="text-transform:uppercase">bson</span></span>
      </div>
    {:else if activeTab === 'indexes'}
      <div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap">
        <button class="fp-btn sm soft" onclick={refreshIndexes}>{t('common.refresh')}</button>
        <label><input type="checkbox" bind:checked={indexUnique} /> unique</label>
        <input class="fp-input sm" type="number" min="0" bind:value={indexTtl} />
        <code class="fp-result-meta"><span style="text-transform:uppercase">ttl</span></code>
      </div>
      <pre class="fp-result-meta" style="white-space:pre-wrap">{createIndexCommand}</pre>
      <pre class="fp-result-meta" style="white-space:pre-wrap">{validationCommand}</pre>
      <div style="overflow:auto;max-height:300px">
        <table class="fp-result-table">
          <thead><tr><th>{t('common.name')}</th><th>ops</th><th>% unused</th></tr></thead>
          <tbody>
            {#each indexes as index (index.name)}
              <tr><td>{index.name}</td><td>{index.ops}</td><td>{index.unused ? 'yes' : 'no'}</td></tr>
            {/each}
          </tbody>
        </table>
      </div>
    {:else if activeTab === 'explain'}
      <div style="display:flex;gap:8px">
        <button class="fp-btn sm soft" onclick={refreshExplain}>{t('query.explain')}</button>
      </div>
      {#if explain}
        <div class="fp-result-meta">
          <span style="text-transform:uppercase">collscan</span> {explain.isCollectionScan ? 'yes' : 'no'} |
          ms {explain.executionTimeMillis} |
          nreturned {explain.nReturned} | totaldocsexamined {explain.totalDocsExamined} | ratio {explain.scanRatio}
        </div>
        <div class="fp-result-meta">{explain.stages.join(' > ')}</div>
      {/if}
    {/if}
  </div>
</Dialog>
