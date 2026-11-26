<script lang="ts">
  import { onMount } from 'svelte';
  import Icon from './Icon.svelte';
  import Tip from './ui/Tip.svelte';
  import ResultView from './ResultView.svelte';
  import QueryPlanVisualizer from './QueryPlanVisualizer.svelte';
  import { bridge } from '@/lib/bridge';
  import { store } from '@/lib/store';
  import { formatSqlText, splitSqlStatements } from '@/lib/sqlFormat';
  import { formatRelativeTime } from '@/lib/format';
  import { dialectFor } from '@/lib/dialect';
  import { valueToSqlLiteral } from '@/lib/sqlBuilders';
  import { kindOf } from '@/stores/connections.svelte';
  import { t, tp, te } from '@/lib/i18n';
  import type {
    DeleteHistoryEntry,
    QueryHistoryEntry,
    QueryResult,
    QueryTabModel,
    RenameHistoryEntry,
  } from '@/types';

  let {
    tab,
    connectionId,
    onUpdateSql,
    onInsertSnippet,
  }: {
    tab: QueryTabModel;
    connectionId: string;
    onUpdateSql?: (sql: string) => void;
    onInsertSnippet?: (sql: string) => void;
  } = $props();

  let dialect = $derived(dialectFor(kindOf(connectionId)));
  let isSql = $derived(dialect.kind === 'sql');
  let emptyHint = $derived(
    isSql
      ? t('query.emptyHint')
      : dialect.kind === 'document'
        ? t('query.emptyHintMongo')
        : t('query.emptyHintRedis')
  );

  $effect(() => {
    if (!isSql && historyTab !== 'queries') historyTab = 'queries';
  });

  let sql = $state(tab.sql);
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
      history = (await store.getQueryHistory()) ?? [];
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

  async function saveHistory(text: string) {
    const entry: QueryHistoryEntry = {
      id: `h-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
      sql: text,
      ts: Date.now(),
      connectionId,
    };
    try {
      await store.pushQueryHistory(entry);
    } catch {
      // Keep the in-memory history usable even if persistence fails.
    }
    history = [entry, ...history.filter((item) => item.sql !== text)].slice(0, 100);
  }

  async function run() {
    const text = sql.trim();
    if (!text || running) return;
    const statements = isSql ? splitSqlStatements(text) : [];
    if (isSql && statements.length === 0) return;

    running = true;
    result = null;
    results = [];
    activeStatement = 0;
    explain = null;
    explainError = '';
    statementCount = isSql ? statements.length : 1;
    resultView = 'result';

    try {
      if (!isSql || statements.length === 1) {
        const res = await bridge.query.run(connectionId, text);
        result = res;
        if (res.ok) await saveHistory(text);
      } else {
        const res = await bridge.query.runBatch(connectionId, statements);
        if (res.ok) {
          results = res.results ?? [];
          activeStatement = 0;
          await saveHistory(text);
        } else {
          result = {
            ok: false,
            error: te(res.error) || t('query.unknownBatchError'),
          };
        }
      }
    } catch (error) {
      result = { ok: false, error: te(errorMessage(error)) };
    } finally {
      running = false;
    }
  }

  async function runExplain() {
    const text = sql.trim();
    if (!text || running) return;
    running = true;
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
    }
  }

  async function format() {
    const formatted = await formatSqlText(sql, dialect.formatLanguage);
    sql = formatted;
    if (editorRef) editorRef.textContent = formatted;
    onUpdateSql?.(formatted);
  }

  function clearEditor() {
    sql = '';
    if (editorRef) editorRef.textContent = '';
    onUpdateSql?.('');
  }

  function onKeyDown(event: KeyboardEvent) {
    const mod = event.metaKey || event.ctrlKey;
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
        <button class="fp-btn soft" onclick={() => onInsertSnippet?.('')}>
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
      <div
        class="fp-editor"
        style="flex:0 0 auto;max-height:42%"
        bind:this={editorRef}
        contenteditable="true"
        role="textbox"
        aria-multiline="true"
        aria-label={tab.title}
        spellcheck="false"
        onkeydown={onKeyDown}
        oninput={onInput}
      ></div>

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
