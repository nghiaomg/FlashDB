<script lang="ts">
  import { untrack } from 'svelte';
  import Dialog from './ui/Dialog.svelte';
  import { t } from '@/lib/i18n';
  import type { SqlDialect as RendererDialect } from '@/lib/dialect';
  import {
    buildCopilotPrompt,
    extractCopilotCodeBlock,
    generateOfflineHeuristicQuery,
    type CopilotExtraction,
    type CopilotMode,
    type SqlDialect,
  } from '@/lib/aiQueryCopilot';

  interface Props {
    open: boolean;
    dialect?: RendererDialect;
    schemaSummary?: string;
    currentQuery?: string;
    lastError?: string;
    onInsertQuery?: (sql: string) => void;
    onClose: () => void;
  }

  let {
    open,
    dialect,
    schemaSummary = '',
    currentQuery = '',
    lastError = '',
    onInsertQuery,
    onClose,
  }: Props = $props();

  const fallback: SqlDialect = { id: 'postgres', label: 'postgres', kind: 'sql' };

  let mode = $state<CopilotMode>('generate');
  let intent = $state('');
  let result = $state<CopilotExtraction | null>(null);
  let promptText = $state('');

  let activeDialect = $derived<SqlDialect>(dialect ?? fallback);

  function generate(): void {
    const prompt = buildCopilotPrompt(mode, {
      dialect: activeDialect,
      schemaSummary,
      userPrompt: intent,
      currentQuery,
      errorMessage: lastError,
    });
    promptText = prompt.userMessage;
    const offline = generateOfflineHeuristicQuery(
      activeDialect,
      schemaSummary,
      mode === 'generate' ? intent : `${currentQuery} ${intent} ${lastError}`
    );
    result = extractCopilotCodeBlock(`\`\`\`${activeDialect.kind === 'document' ? 'json' : 'sql'}\n${offline}\n\`\`\``, activeDialect);
  }

  function insert(): void {
    if (result) onInsertQuery?.(result.query);
  }

  function copy(): void {
    const clipboard = navigator.clipboard;
    if (result && clipboard) void clipboard.writeText(result.query).catch(() => {});
  }

  function setMode(next: CopilotMode): void {
    mode = next;
    result = null;
    promptText = '';
  }
</script>

<Dialog
  {open}
  {onClose}
  title={t('workspaceTools.title')}
  description={t('workspaceTools.description')}
  width={760}
>
  <div class="m49-tabs">
    {#each ['generate', 'optimize', 'fix'] as option (option)}
      <button type="button" class:active={mode === option} onclick={() => setMode(option as CopilotMode)}>
        {option}
      </button>
    {/each}
  </div>

  <div class="m49-field">
    <label for="m49-intent">intent</label>
    <textarea id="m49-intent" class="fp-input sm" rows="3" bind:value={intent}></textarea>
  </div>

  {#if mode === 'fix' && lastError}
    <div class="m49-error">{untrack(() => lastError)}</div>
  {/if}
  {#if mode === 'optimize' && currentQuery}
    <pre class="m49-preview">{untrack(() => currentQuery)}</pre>
  {/if}

  <div class="m49-actions">
    <button type="button" onclick={generate}>generate</button>
    {#if result}
      <button type="button" onclick={copy}>{t('query.copyToClipboard')}</button>
      <button type="button" onclick={insert}>insert</button>
    {/if}
  </div>

  {#if result}
    {#if result.isDestructive}<div class="m49-danger">danger</div>{/if}
    <div class="m49-field">
      <label for="m49-result">query</label>
      <pre id="m49-result" class="m49-preview">{result.query}</pre>
    </div>
    {#if result.explanation}<pre class="m49-preview">{result.explanation}</pre>{/if}
  {/if}
  {#if promptText}<pre class="m49-preview">{promptText}</pre>{/if}
</Dialog>

<style>
  .m49-tabs {
    display: flex;
    gap: 6px;
    margin-bottom: 8px;
  }
  .m49-tabs button.active {
    border-color: var(--accent-9);
    color: var(--accent-11);
  }
  .m49-field {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin-bottom: 8px;
  }
  .m49-field label {
    font-size: 10px;
    color: var(--gray-11);
  }
  .m49-actions {
    display: flex;
    justify-content: flex-end;
    gap: 6px;
    margin-bottom: 8px;
  }
  .m49-tabs button,
  .m49-actions button {
    padding: 2px 8px;
    border: 1px solid var(--gray-7);
    border-radius: 3px;
    background: var(--gray-2);
    color: var(--gray-12);
    cursor: pointer;
  }
  .m49-preview {
    max-height: 180px;
    overflow: auto;
    padding: 8px;
    border: 1px solid var(--gray-7);
    background: var(--gray-1);
    font-size: 11px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .m49-danger {
    padding: 2px 6px;
    border: 1px solid var(--red-9);
    border-radius: 3px;
    color: var(--red-11);
    font-size: 10px;
  }
  .m49-error {
    padding: 6px;
    border: 1px solid var(--amber-9);
    font-size: 11px;
    color: var(--amber-11);
  }
</style>
