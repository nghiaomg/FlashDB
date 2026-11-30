<script lang="ts">
  import { onMount } from 'svelte';
  import Icon from './Icon.svelte';
  import Tip from './ui/Tip.svelte';
  import ResultView from './ResultView.svelte';
  import QueryPlanVisualizer from './QueryPlanVisualizer.svelte';
  import { bridge } from '@/lib/bridge';  import { store } from '@/lib/store';
  import { formatSqlText, splitSqlStatements } from '@/lib/sqlFormat';
  import { formatRelativeTime } from '@/lib/format';
  import { dialectFor } from '@/lib/dialect';
  import { valueToSqlLiteral } from '@/lib/sqlBuilders';
  import {
    getCompletions,
    qualifierBefore,
    schemaContextFromSql,
    type CompletionItem,
  } from '@/lib/sqlAutocomplete';
  import {
    ensureSchemaMetadata,
    ensureTableColumns,
    getSchemaContext,
    schemaForTable,
  } from '@/stores/schema.svelte';
  import { connectionsState, kindOf } from '@/stores/connections.svelte';
  import QueryGuardBar from './QueryGuardBar.svelte';
  import AiCopilotDrawer from './AiCopilotDrawer.svelte';
  import VisualQueryBuilderDialog from './VisualQueryBuilderDialog.svelte';
  import SnippetErDrawer from './SnippetErDrawer.svelte';
  import {
    normalizeLegacyHistory,
    recordQueryHistory,
    type HistoryEntry,
  } from '@/stores/history.svelte';
  import { t, tp, te } from '@/lib/i18n';
  import type {
    DeleteHistoryEntry,
    QueryHistoryEntry,
    QueryResult,
    QueryTabModel,
    RenameHistoryEntry,
  } from '@/types';

  type ActiveResultPayload = {
    columns: string[];
    rows: Record<string, unknown>[];
    connectionId: string;
    sql: string;
    executedAt: number;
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

  // The shared store is created in parallel (M64). Load it lazily so this component
  // stays type-safe whether or not the module has landed yet.
  const activeResultLoaders = import.meta.glob<ActiveResultModule>(
    '/src/lib/stores/activeResult.svelte.ts'
  );
  const ACTIVE_RESULT_PATH = '/src/lib/stores/activeResult.svelte.ts';

  function newQueryId(): string {
    return `query-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
  }

  let {
    tab,
    connectionId,
    onUpdateSql,
    onInsertSnippet,
  }: {
    tab: QueryTabModel;
    connectionId: string;
    onUpdateSql?: (sql: string) => void;
    onInsertSnippet?: () => void;
  } = $props();

  let dialect = $derived(dialectFor(kindOf(connectionId)));
  let isSql = $derived(dialect.kind === 'sql');
  let liveSchema = $derived(getSchemaContext(connectionId));
  let emptyHint = $derived(
    isSql
      ? t('query.emptyHint')
      : dialect.kind === 'document'
        ? t('query.emptyHintMongo')
        : t('query.emptyHintRedis')
  );

  $effect(() => {
    if (!isSql && historyTab !== 'queries') historyTab = 'queries';
    if (!isSql) suggestionsOpen = false;
  });

  $effect(() => {
    if (!isSql || !connectionId?.trim()) return;
    void ensureSchemaMetadata(connectionId).then(() => loadReferencedColumns());
  });

  let sql = $state('');
  let running = $state(false);
  let result = $state<QueryResult | null>(null);
  let results = $state<QueryResult[]>([]);
  let activeStatement = $state(0);
  let statementCount = $state(0);
  let explain = $state<unknown>(null);
  let explainError = $state('');
  let explainTab = $state<'visual' | 'json'>('visual');
  let resultView = $state<'result' | 'plan'>('result');

  let history = $state<QueryHistoryEntry[]>([]);
  let deleteHistory = $state<DeleteHistoryEntry[]>([]);
  let renameHistory = $state<RenameHistoryEntry[]>([]);
  let historyOpen = $state(false);
  let historySearch = $state('');
  let historyTab = $state<'queries' | 'deletions' | 'renames'>('queries');
  let copiedId = $state('');

  let editorRef = $state<HTMLDivElement | null>(null);
  let suggestions = $state<CompletionItem[]>([]);
  let suggestionIndex = $state(0);
  let suggestionsOpen = $state(false);
  let completionRange = $state({ start: 0, end: 0 });
  let aiOpen = $state(false);
  let visualOpen = $state(false);
  let snippetErOpen = $state(false);
  let lastError = $state('');
  let activeQueryId = $state<string | null>(null);
  let canceling = $state(false);

  async function registerRunningQuery(queryId: string): Promise<void> {
    try {
      await bridge.query.registerRunning(queryId, connectionId);
    } catch {
      // Registration is best-effort; the query itself must still run.
    }
  }

  async function releaseRunningQuery(queryId: string): Promise<void> {
    try {
      await bridge.query.cancelRunning(queryId);
    } catch {
      // Cleanup is best-effort; the backend registry also expires on process exit.
    }
  }

  async function cancelActiveQuery(): Promise<void> {
    const queryId = activeQueryId;
    if (!queryId || canceling) return;
    canceling = true;
    try {
      await bridge.query.cancelRunning(queryId);
    } catch {
      // A failed cancel request must not break the editor.
    } finally {
      canceling = false;
    }
  }

  async function publishActiveResult(source: QueryResult | null): Promise<void> {
    if (!source?.ok) return;
    const loader = activeResultLoaders[ACTIVE_RESULT_PATH];
    if (!loader) return;
    const payload: ActiveResultPayload = {
      columns: source.fields.map((field) => field.name),
      rows: source.rows,
      connectionId,
      sql,
      executedAt: Date.now(),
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
      // The shared store is optional while M64 is being landed.
    }
  }

  function caretOffset(root: HTMLElement): number {
    const selection = window.getSelection();
    if (!selection || selection.rangeCount === 0) {
      return root.textContent?.length ?? 0;
    }
    const range = selection.getRangeAt(0);
    if (!root.contains(range.endContainer)) return root.textContent?.length ?? 0;
    const before = range.cloneRange();
    before.selectNodeContents(root);
    before.setEnd(range.endContainer, range.endOffset);
    return before.toString().length;
  }

  function setCaret(root: HTMLElement, offset: number): void {
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    let remaining = Math.max(0, offset);
    let node = walker.nextNode();
    let target: Text | null = null;
    let targetOffset = 0;
    while (node) {
      const length = node.textContent?.length ?? 0;
      if (remaining <= length) {
        target = node as Text;
        targetOffset = remaining;
        break;
      }
      remaining -= length;
      node = walker.nextNode();
    }
    if (!target) {
      target = root.appendChild(document.createTextNode(''));
      targetOffset = 0;
    }
    const selection = window.getSelection();
    if (!selection) return;
    const range = document.createRange();
    range.setStart(target, targetOffset);
    range.collapse(true);
    selection.removeAllRanges();
    selection.addRange(range);
  }

  function refreshCompletions(force = false): void {
    if (!isSql || !editorRef) {
      suggestionsOpen = false;
      return;
    }
    const editor = editorRef;
    const text = editor.innerText ?? editor.textContent ?? '';
    const result = getCompletions(text, caretOffset(editor), liveSchema);
    completionRange = { start: result.start, end: result.end };
    suggestions = result.items;
    suggestionIndex = 0;
    suggestionsOpen = force || (result.token.length >= 2 && result.items.length > 0);
  }

  function loadReferencedColumns(): void {
    if (!isSql || !connectionId?.trim() || !editorRef) return;
    const editor = editorRef;
    const text = editor.innerText ?? editor.textContent ?? '';
    const qualifier = qualifierBefore(text, caretOffset(editor));
    if (!qualifier) return;
    const parsed = schemaContextFromSql(text);
    const table = parsed.aliases?.[qualifier.toLowerCase()] ?? qualifier;
    const schema = schemaForTable(connectionId, table);
    if (!schema) return;
    void ensureTableColumns(connectionId, schema, table).then(() => refreshCompletions());
  }

  function acceptSuggestion(item: CompletionItem): void {
    const text = sql;
    const next =
      text.slice(0, completionRange.start) + item.insertText + text.slice(completionRange.end);
    applySql(next);
    suggestionsOpen = false;
    if (editorRef) {
      editorRef.textContent = next;
      setCaret(editorRef, completionRange.start + item.insertText.length);
    }
  }

  function dismissCompletions(): void {
    if (!suggestionsOpen) return;
    suggestionsOpen = false;
  }

  $effect(() => {
    const incoming = tab.sql;
    void tab.id;
    sql = incoming;
    if (editorRef) {
      const current = editorRef.innerText ?? editorRef.textContent ?? '';
      if (current !== incoming) editorRef.textContent = incoming;
    }
  });

  onMount(() => {
    void loadHistories();
  });

  async function loadHistories() {
    try {
      history = normalizeLegacyHistory(await store.getQueryHistory()).map(toHistoryView);
      deleteHistory = (await store.getDeleteHistory()) ?? [];
      renameHistory = (await store.getRenameHistory()) ?? [];
    } catch {
      // Histories are best-effort; a failed store read must not break the editor.
    }
  }

  function errorMessage(error: unknown): string {
    if (error instanceof Error) return error.message;
    if (typeof error === 'string') return error;
    return t('common.unknownError');
  }

  function toHistoryView(entry: HistoryEntry): QueryHistoryEntry {
    return {
      id: entry.id,
      sql: entry.sql,
      ts: entry.executedAt,
      connectionId: entry.connectionId ?? '',
    };
  }

  interface HistoryDetails {
    durationMs?: number;
    rowCount?: number;
    status: 'ok' | 'error';
    error?: string;
  }

  async function saveHistory(text: string, details: HistoryDetails) {
    let previous: HistoryEntry[] = [];
    try {
      previous = normalizeLegacyHistory(await store.getQueryHistory());
    } catch {
      // Best-effort read: the entry stays usable in memory.
    }
    const next = recordQueryHistory(previous, {
      sql: text,
      connectionId,
      engine: kindOf(connectionId),
      executedAt: Date.now(),
      durationMs: details.durationMs,
      rowCount: details.rowCount,
      status: details.status,
      error: details.error,
      pinned: false,
    });
    void bridge.store.set('preferences.queryHistory', next).catch(() => {});
    history = next.map(toHistoryView);
  }

  async function run() {
    const text = sql.trim();
    if (!text || running) return;
    const statements = isSql ? splitSqlStatements(text) : [];
    if (isSql && statements.length === 0) return;

    running = true;
    const queryId = newQueryId();
    activeQueryId = queryId;
    await registerRunningQuery(queryId);
    result = null;
    results = [];
    activeStatement = 0;
    explain = null;
    explainError = '';
    statementCount = isSql ? statements.length : 1;
    resultView = 'result';
    const startedAt = performance.now();

    try {
      if (!isSql || statements.length === 1) {
        const res = await bridge.query.run(connectionId, text);
        result = res;
        void publishActiveResult(res);
        await saveHistory(text, {
          durationMs: performance.now() - startedAt,
          rowCount: res.ok ? res.rowCount : undefined,
          status: res.ok ? 'ok' : 'error',
          error: res.ok ? undefined : te(res.error),
        });
      } else {
        const res = await bridge.query.runBatch(connectionId, statements);
        if (res.ok) {
          results = res.results ?? [];
          activeStatement = 0;
          void publishActiveResult(results[0] ?? null);
          await saveHistory(text, {
            durationMs: performance.now() - startedAt,
            rowCount: results.reduce((total, item) => total + (item.ok ? item.rowCount : 0), 0),
            status: 'ok',
          });
        } else {
          const message = te(res.error) || t('query.unknownBatchError');
          result = { ok: false, error: message };
          await saveHistory(text, {
            durationMs: performance.now() - startedAt,
            status: 'error',
            error: message,
          });
        }
      }
    } catch (error) {
      const message = te(errorMessage(error));
      result = { ok: false, error: message };
      await saveHistory(text, {
        durationMs: performance.now() - startedAt,
        status: 'error',
        error: message,
      });
    } finally {
      running = false;
      activeQueryId = null;
      void releaseRunningQuery(queryId);
    }
  }

  async function runExplain() {
    const text = sql.trim();
    if (!text || running) return;
    running = true;
    const queryId = newQueryId();
    activeQueryId = queryId;
    await registerRunningQuery(queryId);
    explainError = '';
    try {
      const res = await bridge.query.explain(connectionId, text);
      if (res.ok) {
        explain = res.plan ?? null;
        explainTab = 'visual';
        resultView = 'plan';
      } else {
        explain = null;
        explainError = te(res.error) || t('common.unknownError');
      }
    } catch (error) {
      explainError = te(errorMessage(error));
    } finally {
      running = false;
      activeQueryId = null;
      void releaseRunningQuery(queryId);
    }
  }

  async function format() {
    const formatted = await formatSqlText(sql, dialect.formatLanguage);
    sql = formatted;
    if (editorRef) editorRef.textContent = formatted;
    onUpdateSql?.(formatted);
    dismissCompletions();
  }

  function insertGeneratedSql(next: string): void {
    if (!next.trim()) return;
    applySql(`${sql.trimEnd()}\n\n${next.trim()}`);
    aiOpen = false;
    visualOpen = false;
    snippetErOpen = false;
  }

  let isProduction = $derived(
    connectionsState.items.find((item) => item.id === connectionId)?.env === 'prod'
  );

  function clearEditor() {
    sql = '';
    if (editorRef) editorRef.textContent = '';
    onUpdateSql?.('');
    dismissCompletions();
  }

  function onKeyDown(event: KeyboardEvent) {
    const mod = event.metaKey || event.ctrlKey;
    if (isSql && suggestionsOpen && suggestions.length > 0) {
      if (event.key === 'ArrowDown') {
        event.preventDefault();
        suggestionIndex = (suggestionIndex + 1) % suggestions.length;
        return;
      }
      if (event.key === 'ArrowUp') {
        event.preventDefault();
        suggestionIndex = (suggestionIndex - 1 + suggestions.length) % suggestions.length;
        return;
      }
      if (event.key === 'Escape') {
        event.preventDefault();
        dismissCompletions();
        return;
      }
      if (event.key === 'Tab' || event.key === 'Enter') {
        event.preventDefault();
        acceptSuggestion(suggestions[suggestionIndex]);
        return;
      }
    }
    if (isSql && mod && (event.key === ' ' || event.code === 'Space')) {
      event.preventDefault();
      refreshCompletions(true);
      return;
    }
    if (event.key === 'F5' || (mod && event.key === 'Enter')) {
      event.preventDefault();
      void run();
    } else if (isSql && mod && event.shiftKey && event.key.toLowerCase() === 'f') {
      event.preventDefault();
      void format();
    } else if (isSql && mod && event.key.toLowerCase() === 'e') {
      event.preventDefault();
      void runExplain();
    } else if (event.key === 'Tab') {
      event.preventDefault();
      document.execCommand('insertText', false, '  ');
    }
  }

  function onInput(event: Event) {
    const editor = event.currentTarget as HTMLDivElement;
    const next = editor.innerText ?? editor.textContent ?? '';
    sql = next;
    onUpdateSql?.(next);
    refreshCompletions();
    loadReferencedColumns();
  }

  async function toggleHistory() {
    historyOpen = !historyOpen;
    if (historyOpen) await loadHistories();
  }

  function applySql(next: string) {
    sql = next;
    if (editorRef) editorRef.textContent = next;
    onUpdateSql?.(next);
    historyOpen = false;
    dismissCompletions();
  }

  function rollbackInsert(entry: DeleteHistoryEntry): string {
    const columns =
      entry.fields.length > 0
        ? entry.fields.map((field) => ({ name: field.name, oid: field.dataTypeID as number | undefined }))
        : Object.keys(entry.row).map((name) => ({ name, oid: undefined }));
    const names = columns.map((column) => dialect.quoteIdent(column.name)).join(', ');
    const values = columns
      .map((column) => valueToSqlLiteral(entry.row[column.name], column.oid, dialect))
      .join(', ');
    const target = dialect.quoteQualified(entry.schema, entry.table);
    const comment = t('sqlComments.rollbackDelete', {
      table: `${entry.schema}.${entry.table}`,
    });
    return `-- ${comment}\nBEGIN;\nINSERT INTO ${target} (${names}) VALUES (${values});\nCOMMIT;`;
  }

  function rollbackRename(entry: RenameHistoryEntry): string {
    if (entry.kind === 'table') {
      const comment = t('sqlComments.rollbackRenameTable', {
        from: `${entry.schema}.${entry.newName}`,
        to: entry.oldName,
      });
      return `-- ${comment}\nBEGIN;\nALTER TABLE ${dialect.quoteQualified(entry.schema, entry.newName)} RENAME TO ${dialect.quoteIdent(entry.oldName)};\nCOMMIT;`;
    }
    const comment = t('sqlComments.rollbackRenameColumn', {
      from: entry.newName,
      to: entry.oldName,
      table: `${entry.schema}.${entry.table}`,
    });
    return `-- ${comment}\nBEGIN;\nALTER TABLE ${dialect.quoteQualified(entry.schema, entry.table)} RENAME COLUMN ${dialect.quoteIdent(entry.newName)} TO ${dialect.quoteIdent(entry.oldName)};\nCOMMIT;`;
  }

  async function removeQueryEntry(id: string) {
    try {
      await store.deleteHistoryEntry(id);
    } catch {
      // Leave the entry visible when the store write fails.
      return;
    }
    history = history.filter((item) => item.id !== id);
  }

  async function removeDeleteEntry(id: string) {
    try {
      await store.deleteDeleteHistoryEntry(id);
    } catch {
      return;
    }
    deleteHistory = deleteHistory.filter((item) => item.id !== id);
  }

  async function removeRenameEntry(id: string) {
    try {
      await store.deleteRenameHistoryEntry(id);
    } catch {
      return;
    }
    renameHistory = renameHistory.filter((item) => item.id !== id);
  }

  async function copyText(text: string, id: string) {
    try {
      await navigator.clipboard.writeText(text);
      copiedId = id;
      setTimeout(() => {
        if (copiedId === id) copiedId = '';
      }, 1500);
    } catch {
      // Clipboard access can be denied; nothing else to do.
    }
  }

  let search = $derived(historySearch.trim().toLowerCase());
  let filteredQueries = $derived(
    search ? history.filter((item) => item.sql.toLowerCase().includes(search)) : history
  );
  let filteredDeletions = $derived(
    search
      ? deleteHistory.filter(
          (item) =>
            item.table.toLowerCase().includes(search) ||
            item.schema.toLowerCase().includes(search)
        )
      : deleteHistory
  );
  let filteredRenames = $derived(
    search
      ? renameHistory.filter(
          (item) =>
            item.table.toLowerCase().includes(search) ||
            item.schema.toLowerCase().includes(search) ||
            item.oldName.toLowerCase().includes(search) ||
            item.newName.toLowerCase().includes(search)
        )
      : renameHistory
  );
  let searchPlaceholder = $derived(
    historyTab === 'queries'
      ? t('query.searchQueries')
      : historyTab === 'deletions'
        ? t('query.searchDeleted')
        : t('query.searchRenames')
  );

  function primaryKeySummary(entry: DeleteHistoryEntry): string {
    if (entry.primaryKeys.length === 0) return t('query.noPk');
    return entry.primaryKeys.map((pk) => `${pk}=${String(entry.row[pk])}`).join(', ');
  }

  function openHistoryEntry(text: string) {
    applySql(text);
  }

  let activeResult = $derived(results[activeStatement] ?? null);

  $effect(() => {
    const selected = results[activeStatement] ?? null;
    if (selected) void publishActiveResult(selected);
  });
</script>

<div class="fp-query">
  <div class="fp-query-toolbar">
    <Tip text={t('query.runTooltip')}>
      <button class="fp-btn solid" onclick={run} disabled={running}>
        {#if running}
          <span class="fp-spinner"></span>
        {:else}
          <Icon name="play" size={13} />
        {/if}
        {t('query.run')}
      </button>
    </Tip>
    {#if running && activeQueryId}
      <Tip text={t('query.running')}>
        <button
          class="fp-btn soft"
          onclick={cancelActiveQuery}
          disabled={canceling}
          aria-label={t('common.cancel')}
        >
          <Icon name="square" size={13} />
          {t('common.cancel')}
        </button>
      </Tip>
    {/if}
    {#if isSql}
      <Tip text={t('query.explainTooltip')}>
        <button class="fp-btn soft" onclick={runExplain} disabled={running}>
          <Icon name="activity" size={13} />
          {t('query.explain')}
        </button>
      </Tip>
      <Tip text={t('query.formatTooltip')}>
        <button class="fp-btn soft" onclick={format} disabled={running}>
          <Icon name="wand" size={13} />
          {t('query.format')}
        </button>
      </Tip>
    {/if}
    <Tip text={t('query.clearEditor')}>
      <button class="fp-icon-btn" onclick={clearEditor} aria-label={t('query.clearEditor')}>
        <Icon name="x" size={14} />
      </button>
    </Tip>

    {#if onInsertSnippet && isSql}
      <Tip text={t('query.insertSnippetTooltip')}>
        <button class="fp-btn soft" onclick={() => onInsertSnippet?.()}>
          <Icon name="bookmark" size={13} />
          {t('query.insertSnippet')}
        </button>
      </Tip>
    {/if}

    <div style="margin-left:auto;display:flex;align-items:center;gap:6px">
      {#if statementCount > 1}
        <span class="fp-badge blue">{tp('query.statementBadge', statementCount)}</span>
      {/if}
      <button
        class="fp-btn"
        class:soft={historyOpen}
        onclick={toggleHistory}
        aria-expanded={historyOpen}
      >
        <Icon name="clock" size={13} />
        {t('query.history')}
      </button>
    </div>
  </div>

  {#if explainError}
    <div style="padding:8px 12px 0">
      <div class="fp-error">{explainError}</div>
    </div>
  {/if}

  <div class="fp-query-body">
    <div class="fp-query-editor-col">
      <QueryGuardBar
        {sql}
        {dialect}
        {isProduction}
        onFormat={applySql}
        onExecute={applySql}
      />
      <div style="display:flex;gap:4px;flex-wrap:wrap;padding:4px 0">
        <button class="fp-btn xs ghost" onclick={() => (aiOpen = true)}>AI</button>
        <button class="fp-btn xs ghost" onclick={() => (visualOpen = true)}>Visual</button>
        <button class="fp-btn xs ghost" onclick={() => (snippetErOpen = true)}>Snippets</button>
      </div>
      <div
        class="fp-editor"
        style="flex:0 0 auto;max-height:42%"
        bind:this={editorRef}
        contenteditable="true"
        role="textbox"
        tabindex="0"
        aria-multiline="true"
        aria-label={tab.title}
        spellcheck="false"
        onkeydown={onKeyDown}
        oninput={onInput}
        onblur={dismissCompletions}
      ></div>

      {#if isSql && suggestionsOpen && suggestions.length > 0}
        <div
          style="flex:none;max-height:164px;overflow:auto;border:1px solid var(--gray-a5);border-radius:6px;background:var(--color-panel-solid);padding:3px;display:flex;flex-direction:column;gap:1px"
        >
          {#each suggestions as item, index (item.kind + ':' + item.label.toLowerCase())}
            <button
              type="button"
              style="display:flex;align-items:center;gap:6px;width:100%;text-align:left;border:0;border-radius:4px;background:{index ===
              suggestionIndex
                ? 'var(--accent-a3)'
                : 'transparent'};color:var(--gray-12);padding:4px 6px;font:inherit;font-size:12px;cursor:pointer"
              onmousedown={(event) => event.preventDefault()}
              onclick={() => acceptSuggestion(item)}
            >
              <Icon
                name={item.kind === 'keyword'
                  ? 'code'
                  : item.kind === 'table'
                    ? 'table'
                    : 'columns'}
                size={11}
              />
              <span style="font-family:var(--font-mono,monospace)">{item.label}</span>
            </button>
          {/each}
        </div>
      {/if}

      <div
        style="flex:1;min-height:0;display:flex;flex-direction:column;overflow:hidden;border-top:1px solid var(--gray-a4)"
      >
        {#if running}
          <div style="display:flex;align-items:center;gap:8px;padding:14px;color:var(--gray-11)">
            <span class="fp-spinner"></span>
            <span>{t('query.running')}</span>
          </div>
        {:else if results.length > 0}
          <div style="display:flex;align-items:center;padding:6px 0;flex-shrink:0">
            <div class="fp-tabnav">
              {#each results as item, index (index)}
                <button
                  data-active={activeStatement === index}
                  onclick={() => (activeStatement = index)}
                >
                  {`#${index + 1}`}
                  {item.ok ? `✓ ${item.rowCount ?? 0}` : '✗'}
                </button>
              {/each}
            </div>
          </div>
          <div style="flex:1;min-height:0;display:flex;flex-direction:column;overflow:hidden">
            {#if activeResult}
              <ResultView result={activeResult} />
            {/if}
          </div>
        {:else if result || explain}
          <div style="display:flex;align-items:center;padding:6px 0;flex-shrink:0">
            <div class="fp-tabnav">
              <button
                data-active={resultView === 'result'}
                onclick={() => (resultView = 'result')}
              >
                {t('query.resultTab')}
              </button>
              {#if isSql}
                <button
                  data-active={resultView === 'plan'}
                  disabled={!explain}
                  onclick={() => (resultView = 'plan')}
                >
                  {t('query.planTab')}
                </button>
              {/if}
            </div>
          </div>
          <div style="flex:1;min-height:0;display:flex;flex-direction:column;overflow:hidden">
            {#if resultView === 'plan' && explain}
              <div class="fp-tabnav" style="align-self:flex-start;margin-bottom:6px">
                <button
                  data-active={explainTab === 'visual'}
                  onclick={() => (explainTab = 'visual')}
                >
                  {t('query.visualPlan')}
                </button>
                <button data-active={explainTab === 'json'} onclick={() => (explainTab = 'json')}>
                  {t('query.rawJson')}
                </button>
              </div>
              {#if explainTab === 'visual'}
                <QueryPlanVisualizer plan={explain} />
              {:else}
                <pre
                  class="fp-codeblock"
                  style="flex:1;max-height:none;overflow:auto;margin:0">{JSON.stringify(explain, null, 2)}</pre>
              {/if}
            {:else if result}
              <ResultView result={result} />
            {:else}
              <div style="display:flex;align-items:center;gap:6px;padding:10px;color:var(--gray-9)">
                <Icon name="info" size={14} />
                {emptyHint}
              </div>
            {/if}
          </div>
        {:else}
          <div
            style="flex:1;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:8px;padding:24px;color:var(--gray-9);text-align:center"
          >
            <Icon name="code" size={22} color="var(--gray-9)" />
            <span style="font-size:12.5px;max-width:420px">{emptyHint}</span>
          </div>
        {/if}
      </div>
    </div>

    {#if historyOpen}
      <aside class="fp-query-side">
        <div class="fp-query-side-head">
          <Icon name="clock" size={14} color="var(--gray-10)" />
          <span style="font-size:12.5px;font-weight:600;color:var(--gray-12)">{t('query.history')}</span>
          <button
            class="fp-icon-btn sm"
            style="margin-left:auto"
            onclick={() => (historyOpen = false)}
            aria-label={t('common.close')}
          >
            <Icon name="x" size={13} />
          </button>
        </div>

        <div style="padding:8px;display:flex;flex-direction:column;gap:6px;flex-shrink:0">
          <div class="fp-tabnav" style="flex-wrap:wrap">
            <button
              data-active={historyTab === 'queries'}
              onclick={() => (historyTab = 'queries')}
            >
              {t('query.historyQueries')}
            </button>
            {#if isSql}
              <button
                data-active={historyTab === 'deletions'}
                onclick={() => (historyTab = 'deletions')}
              >
                {t('query.historyDeletions')}
              </button>
              <button
                data-active={historyTab === 'renames'}
                onclick={() => (historyTab = 'renames')}
              >
                {t('query.historyRenames')}
              </button>
            {/if}
          </div>
          <input
            class="fp-input sm"
            type="search"
            placeholder={searchPlaceholder}
            bind:value={historySearch}
          />
        </div>

        <div class="fp-query-side-body">
          {#if historyTab === 'queries'}
            {#if filteredQueries.length === 0}
              <div class="fp-sublabel" style="padding:8px 2px">{t('query.noMatchingQueries')}</div>
            {:else}
              <div style="display:flex;flex-direction:column;gap:6px">
                {#each filteredQueries as entry (entry.id)}
                  <div
                    class="fp-history-row"
                    role="button"
                    tabindex="0"
                    onclick={() => openHistoryEntry(entry.sql)}
                    onkeydown={(event) => {
                      if (event.key === 'Enter' || event.key === ' ') {
                        event.preventDefault();
                        openHistoryEntry(entry.sql);
                      }
                    }}
                  >
                    <div class="fp-history-sql">
                      {entry.sql.length > 160 ? `${entry.sql.slice(0, 160)}…` : entry.sql}
                    </div>
                    <div class="fp-history-meta">
                      <span>{formatRelativeTime(entry.ts)}</span>
                      <div class="fp-history-actions">
                        <button
                          class="fp-icon-btn sm"
                          title={t('query.copyToClipboard')}
                          aria-label={t('query.copyToClipboard')}
                          onclick={(event) => {
                            event.stopPropagation();
                            void copyText(entry.sql, entry.id);
                          }}
                        >
                          <Icon name={copiedId === entry.id ? 'check' : 'copy'} size={12} />
                        </button>
                        <button
                          class="fp-icon-btn sm danger"
                          title={t('query.deleteFromHistory')}
                          aria-label={t('query.deleteFromHistory')}
                          onclick={(event) => {
                            event.stopPropagation();
                            void removeQueryEntry(entry.id);
                          }}
                        >
                          <Icon name="trash" size={12} />
                        </button>
                      </div>
                    </div>
                  </div>
                {/each}
              </div>
            {/if}
          {:else if historyTab === 'deletions'}
            {#if filteredDeletions.length === 0}
              <div class="fp-sublabel" style="padding:8px 2px">
                {t('query.noMatchingDeletedRows')}
              </div>
            {:else}
              <div style="display:flex;flex-direction:column;gap:6px">
                {#each filteredDeletions as entry (entry.id)}
                  <div class="fp-history-row">
                    <div style="font-size:11.5px;font-weight:600;color:var(--gray-12)">
                      {t('query.deletedTable', { table: `${entry.schema}.${entry.table}` })}
                    </div>
                    <div class="fp-history-sql">
                      {t('query.keyLabel', { keys: primaryKeySummary(entry) })}
                    </div>
                    <div class="fp-history-meta">
                      <span>{formatRelativeTime(entry.deletedAt)}</span>
                      <div class="fp-history-actions">
                        <button
                          class="fp-btn xs soft"
                          title={t('query.rollbackInsertTitle')}
                          onclick={() => applySql(rollbackInsert(entry))}
                        >
                          {t('query.rollback')}
                        </button>
                        <button
                          class="fp-icon-btn sm danger"
                          title={t('query.deleteHistoryEntry')}
                          aria-label={t('query.deleteHistoryEntry')}
                          onclick={() => void removeDeleteEntry(entry.id)}
                        >
                          <Icon name="trash" size={12} />
                        </button>
                      </div>
                    </div>
                  </div>
                {/each}
              </div>
            {/if}
          {:else}
            {#if filteredRenames.length === 0}
              <div class="fp-sublabel" style="padding:8px 2px">{t('query.noMatchingRenames')}</div>
            {:else}
              <div style="display:flex;flex-direction:column;gap:6px">
                {#each filteredRenames as entry (entry.id)}
                  <div class="fp-history-row">
                    <div style="font-size:11.5px;font-weight:600;color:var(--gray-12);word-break:break-word">
                      {#if entry.kind === 'table'}
                        {t('query.renameTableLabel', {
                          from: `${entry.schema}.${entry.oldName}`,
                          to: entry.newName,
                        })}
                      {:else}
                        {t('query.renameColumnLabel', {
                          from: `${entry.schema}.${entry.table}.${entry.oldName}`,
                          to: entry.newName,
                        })}
                      {/if}
                    </div>
                    <div class="fp-history-meta">
                      <span>{formatRelativeTime(entry.renamedAt)}</span>
                      <div class="fp-history-actions">
                        <button
                          class="fp-btn xs soft"
                          title={t('query.rollbackRenameTitle')}
                          onclick={() => applySql(rollbackRename(entry))}
                        >
                          {t('query.rollback')}
                        </button>
                        <button
                          class="fp-icon-btn sm danger"
                          title={t('query.deleteHistoryEntry')}
                          aria-label={t('query.deleteHistoryEntry')}
                          onclick={() => void removeRenameEntry(entry.id)}
                        >
                          <Icon name="trash" size={12} />
                        </button>
                      </div>
                    </div>
                  </div>
                {/each}
              </div>
            {/if}
          {/if}
        </div>
      </aside>
    {/if}
  </div>
</div>

<AiCopilotDrawer
  open={aiOpen}
  {dialect}
  currentQuery={sql}
  lastError={lastError}
  onInsertQuery={insertGeneratedSql}
  onClose={() => (aiOpen = false)}
/>

<VisualQueryBuilderDialog
  open={visualOpen}
  {dialect}
  tables={[]}
  onInsertQuery={insertGeneratedSql}
  onClose={() => (visualOpen = false)}
/>

<SnippetErDrawer
  open={snippetErOpen}
  {dialect}
  initialAfterSql={sql}
  tables={[]}
  relations={[]}
  onInsertQuery={insertGeneratedSql}
  onClose={() => (snippetErOpen = false)}
/>
