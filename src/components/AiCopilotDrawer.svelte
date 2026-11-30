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
  import {
    buildLlmRequest,
    extractTextDelta,
    maskApiKey,
    parseSseChunk,
    withTimeout,
    type LlmConfig,
    type LlmProvider,
  } from '@/lib/llmClient';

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
  const storageKey = 'flashdb:ai-copilot-provider';
  const providers: LlmProvider[] = ['openai', 'anthropic', 'ollama', 'exoroute'];
  const defaults: LlmConfig = {
    provider: 'openai',
    baseUrl: 'https://api.openai.com',
    model: 'gpt-4o-mini',
    apiKey: '',
    timeoutMs: 30000,
  };

  function loadConfig(): LlmConfig {
    if (typeof localStorage === 'undefined') return { ...defaults };
    try {
      const raw = localStorage.getItem(storageKey);
      if (!raw) return { ...defaults };
      const parsed = JSON.parse(raw) as Partial<LlmConfig>;
      const provider = providers.includes(parsed.provider as LlmProvider)
        ? (parsed.provider as LlmProvider)
        : defaults.provider;
      return { ...defaults, ...parsed, provider };
    } catch {
      return { ...defaults };
    }
  }

  let config = $state<LlmConfig>(untrack(() => loadConfig()));
  let mode = $state<CopilotMode>('generate');
  let intent = $state('');
  let result = $state<CopilotExtraction | null>(null);
  let promptText = $state('');
  let busy = $state(false);
  let source = $state<'offline' | 'live'>('offline');
  let status = $state('');

  let activeDialect = $derived<SqlDialect>(dialect ?? fallback);
  let keyPreview = $derived(maskApiKey(config.apiKey));

  let controller: AbortController | null = null;

  function saveConfig(): void {
    if (typeof localStorage === 'undefined') return;
    try {
      localStorage.setItem(storageKey, JSON.stringify(config));
    } catch {
      status = 'storage unavailable';
    }
  }

  function offline(prompt: string): void {
    const query = generateOfflineHeuristicQuery(
      activeDialect,
      schemaSummary,
      mode === 'generate' ? intent : `${prompt} ${intent} ${lastError}`
    );
    result = extractCopilotCodeBlock(
      `\`\`\`${activeDialect.kind === 'document' ? 'json' : 'sql'}\n${query}\n\`\`\``,
      activeDialect
    );
    source = 'offline';
    status = 'offline';
  }

  async function generate(): Promise<void> {
    const prompt = buildCopilotPrompt(mode, {
      dialect: activeDialect,
      schemaSummary,
      userPrompt: intent,
      currentQuery,
      errorMessage: lastError,
    });
    promptText = prompt.userMessage;
    const needsKey = config.provider !== 'ollama';
    if (!config.baseUrl.trim() || (needsKey && !(config.apiKey ?? '').trim())) {
      offline(prompt.userMessage);
      return;
    }

    busy = true;
    status = 'live';
    controller = new AbortController();
    try {
      const prepared = buildLlmRequest({
        config,
        messages: [
          { role: 'system', content: prompt.systemPrompt },
          { role: 'user', content: prompt.userMessage },
        ],
        stream: true,
      });
      const response = await fetch(prepared.url, {
        method: 'POST',
        headers: prepared.headers,
        body: prepared.body,
        signal: withTimeout(controller.signal, config.timeoutMs ?? 30000),
      });
      if (!response.ok) throw new Error('http ' + response.status);
      const reader = response.body?.getReader();
      if (!reader) throw new Error('no stream');
      const decoder = new TextDecoder();
      let buffer = '';
      let text = '';
      for (;;) {
        const chunk = await reader.read();
        if (chunk.done) break;
        buffer += decoder.decode(chunk.value, { stream: true });
        const frames = buffer.split(/\n\n+/);
        buffer = frames.pop() ?? '';
        for (const frame of frames) {
          for (const event of parseSseChunk(frame + '\n\n')) {
            text += extractTextDelta(event, config.provider);
          }
        }
      }
      for (const event of parseSseChunk(buffer)) {
        text += extractTextDelta(event, config.provider);
      }
      if (text.trim()) {
        result = extractCopilotCodeBlock(`\`\`\`sql\n${text}\n\`\`\``, activeDialect);
        source = 'live';
        status = 'ok';
      } else {
        offline(prompt.userMessage);
      }
    } catch (error) {
      status = controller.signal.aborted ? 'aborted' : 'offline';
      offline(prompt.userMessage);
    } finally {
      busy = false;
      controller = null;
    }
  }

  function stop(): void {
    controller?.abort();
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

  <div class="m49-config">
    <div class="m49-field">
      <label for="m49-provider">provider</label>
      <select id="m49-provider" class="fp-input sm" bind:value={config.provider} onchange={saveConfig}>
        {#each providers as provider (provider)}
          <option value={provider}>{provider}</option>
        {/each}
      </select>
    </div>
    <div class="m49-field">
      <label for="m49-base">url</label>
      <input id="m49-base" class="fp-input sm" bind:value={config.baseUrl} onchange={saveConfig} />
    </div>
    <div class="m49-field">
      <label for="m49-model">model</label>
      <input id="m49-model" class="fp-input sm" bind:value={config.model} onchange={saveConfig} />
    </div>
    <div class="m49-field">
      <label for="m49-key">api key</label>
      <input id="m49-key" class="fp-input sm" type="password" bind:value={config.apiKey} onchange={saveConfig} />
      <span class="m49-key-preview">{keyPreview}</span>
    </div>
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
    {#if busy}<button type="button" onclick={stop}>stop</button>{/if}
    <button type="button" disabled={busy} onclick={() => void generate()}>generate</button>
    {#if result}
      <button type="button" onclick={copy}>{t('query.copyToClipboard')}</button>
      <button type="button" onclick={insert}>insert</button>
    {/if}
    <span class="m49-status">{source} {status}</span>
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
  .m49-config {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 8px;
    padding-bottom: 8px;
    border-bottom: 1px solid var(--gray-7);
    margin-bottom: 8px;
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
  .m49-key-preview {
    font-size: 10px;
    color: var(--gray-11);
  }
  .m49-actions {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 6px;
    margin-bottom: 8px;
  }
  .m49-status {
    font-size: 10px;
    color: var(--gray-11);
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
