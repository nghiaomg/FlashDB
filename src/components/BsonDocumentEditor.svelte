<script lang="ts">
  import { untrack } from 'svelte';
  import {
    detectBsonType,
    formatExtendedJson,
    parseExtendedJson,
  } from '@/lib/mongoCompass';

  interface Props {
    value: Record<string, unknown>;
    readonly?: boolean;
    onSave?: (nextDoc: Record<string, unknown>) => void;
  }

  let { value, readonly = false, onSave }: Props = $props();

  let doc = $state<Record<string, unknown>>(untrack(() => ({ ...value })));
  let raw = $state(untrack(() => formatExtendedJson(value)));
  let mode = $state<'fields' | 'raw'>('fields');
  let error = $state('');

  let fields = $derived(Object.keys(doc).map((key) => ({
    key,
    type: detectBsonType(doc[key]),
    text: formatExtendedJson({ [key]: doc[key] }).slice(1, -1).trim(),
  })));

  let parsed = $derived.by(() => {
    try {
      return parseExtendedJson(raw);
    } catch (cause) {
      error = cause instanceof Error ? cause.message : String(cause);
      return null;
    }
  });

  function setField(key: string, text: string): void {
    if (readonly) return;
    let next: unknown = text;
    try {
      next = JSON.parse(text) as unknown;
    } catch {
      // Keep the literal text for string values.
    }
    doc = { ...doc, [key]: next };
    raw = formatExtendedJson(doc);
    error = '';
  }

  function applyRaw(): void {
    if (readonly || !parsed) return;
    doc = { ...parsed };
    raw = formatExtendedJson(doc);
    error = '';
  }

  function save(): void {
    if (readonly) return;
    const target = mode === 'raw' ? parsed : doc;
    if (!target) return;
    doc = { ...target };
    raw = formatExtendedJson(doc);
    onSave?.({ ...doc });
  }
</script>

<div class="m48-bson">
  <div class="m48-modes">
    <button type="button" class:active={mode === 'fields'} onclick={() => (mode = 'fields')}>fields</button>
    <button type="button" class:active={mode === 'raw'} onclick={() => (mode = 'raw')}>raw</button>
  </div>

  {#if mode === 'fields'}
    <div class="m48-fields">
      {#each fields as field (field.key)}
        <div class="m48-field-row">
          <span class="m48-key">{field.key}</span>
          <span class="m48-type">{field.type}</span>
          {#if readonly || field.type !== 'string'}
            <code>{field.text}</code>
          {:else}
            <input
              class="fp-input sm"
              value={field.text}
              oninput={(event) => setField(field.key, event.currentTarget.value)}
            />
          {/if}
        </div>
      {/each}
    </div>
  {:else}
    <div class="m48-field">
      <label for="m48-raw">json</label>
      <textarea id="m48-raw" class="fp-input sm" rows="10" bind:value={raw} disabled={readonly}></textarea>
    </div>
    {#if error}<div class="m48-error">{error}</div>{/if}
    {#if parsed}<div class="m48-ok">0</div>{/if}
    {#if !readonly}<button type="button" onclick={applyRaw}>apply</button>{/if}
  {/if}

  {#if !readonly}
    <div class="m48-actions">
      <button type="button" onclick={() => (raw = formatExtendedJson(doc))}>format</button>
      <button type="button" disabled={!parsed && mode === 'raw'} onclick={save}>save</button>
    </div>
  {/if}
</div>

<style>
  .m48-bson {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px;
    border: 1px solid var(--gray-7);
    background: var(--color-panel);
  }
  .m48-modes {
    display: flex;
    gap: 6px;
  }
  .m48-modes button.active {
    border-color: var(--accent-9);
    color: var(--accent-11);
  }
  .m48-fields {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .m48-field {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .m48-field label,
  .m48-key,
  .m48-type {
    font-size: 10px;
    color: var(--gray-11);
  }
  .m48-field-row {
    display: grid;
    grid-template-columns: 120px 90px 1fr;
    align-items: center;
    gap: 6px;
  }
  .m48-field-row code {
    font-size: 11px;
    color: var(--gray-12);
    overflow-wrap: anywhere;
  }
  .m48-ok {
    font-size: 10px;
    color: var(--green-9);
  }
  .m48-error {
    font-size: 10px;
    color: var(--red-11);
  }
  .m48-actions {
    display: flex;
    justify-content: flex-end;
    gap: 6px;
  }
  .m48-bson button {
    padding: 2px 8px;
    border: 1px solid var(--gray-7);
    border-radius: 3px;
    background: var(--gray-2);
    color: var(--gray-12);
    cursor: pointer;
  }
</style>
