<script lang="ts">
  import { t } from '@/lib/i18n';
  import Icon from './Icon.svelte';

  type Mode = 'json' | 'text' | 'hex' | 'datetime';

  interface TreeRow {
    key: string;
    path: string[];
    depth: number;
    preview: string;
    hasChildren: boolean;
  }

  let {
    open,
    columnName,
    columnType = '',
    value,
    readonly = false,
    onSave,
    onClose,
  }: {
    open: boolean;
    columnName: string;
    columnType?: string;
    value: unknown;
    readonly?: boolean;
    onSave?: (nextValue: unknown) => void;
    onClose: () => void;
  } = $props();

  const MODES: Mode[] = ['json', 'text', 'hex', 'datetime'];
  const LABELS: Record<Mode, string> = {
    json: 'json',
    text: 'text',
    hex: 'hex',
    datetime: 'datetime',
  };
  const TOKEN = {
    base64: 'base64',
    utf8: 'utf-8',
    iso: 'iso-8601',
    utc: 'utc',
    bytes: 'bytes',
    pretty: 'pretty',
    minify: 'minify',
    valid: 'valid',
    image: 'image',
  } as const;

  let mode = $state<Mode>('text');
  let jsonText = $state('');
  let textValue = $state('');
  let hexText = $state('');
  let dateValue = $state('');
  let isNullValue = $state(false);
  let expanded = $state<Set<string>>(new Set());
  let editDrafts = $state<Record<string, string>>({});
  let previewUrl = $state<string | null>(null);

  const isByte = (item: unknown): item is number =>
    Number.isInteger(item) && (item as number) >= 0 && (item as number) <= 255;

  function hexToBytes(input: string): Uint8Array | null {
    const text = input.trim();
    let body = '';
    if (text.startsWith('\\x')) body = text.slice(2);
    else if (/^0x/i.test(text)) body = text.slice(2);
    else return null;
    if (!body || body.length % 2 !== 0 || !/^[0-9a-f]+$/i.test(body)) return null;
    const out = new Uint8Array(body.length / 2);
    for (let index = 0; index < out.length; index += 1) {
      out[index] = Number.parseInt(body.slice(index * 2, index * 2 + 2), 16);
    }
    return out;
  }

  function base64ToBytes(input: string): Uint8Array | null {
    if (typeof atob !== 'function') return null;
    const text = input.trim();
    const dataUrl = /^data:image\/[a-z0-9.+-]+;base64,(.+)$/i.exec(text);
    const raw = dataUrl ? dataUrl[1] : /^[A-Za-z0-9+/=\s]+$/.test(text) ? text : null;
    if (!raw) return null;
    try {
      const binary = atob(raw.replace(/\s/g, ''));
      const out = new Uint8Array(binary.length);
      for (let index = 0; index < binary.length; index += 1) out[index] = binary.charCodeAt(index);
      return out;
    } catch {
      return null;
    }
  }

  function valueToBytes(input: unknown): Uint8Array | null {
    if (input instanceof Uint8Array) return input;
    if (Array.isArray(input) && input.length > 0 && input.every(isByte)) {
      return Uint8Array.from(input as number[]);
    }
    if (typeof input === 'string') return hexToBytes(input) ?? base64ToBytes(input);
    return null;
  }

  function imageMime(bytes: Uint8Array): string | null {
    if (
      bytes.length > 8 &&
      bytes[0] === 0x89 && bytes[1] === 0x50 && bytes[2] === 0x4e && bytes[3] === 0x47 &&
      bytes[4] === 0x0d && bytes[5] === 0x0a && bytes[6] === 0x1a && bytes[7] === 0x0a
    ) {
      return 'image/png';
    }
    if (bytes.length > 3 && bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) {
      return 'image/jpeg';
    }
    if (
      bytes.length > 5 && bytes[0] === 0x47 && bytes[1] === 0x49 && bytes[2] === 0x46 &&
      bytes[3] === 0x38 && (bytes[4] === 0x37 || bytes[4] === 0x39) && bytes[5] === 0x61
    ) {
      return 'image/gif';
    }
    if (
      bytes.length > 12 && bytes[0] === 0x52 && bytes[1] === 0x49 && bytes[2] === 0x46 &&
      bytes[3] === 0x46 && bytes[8] === 0x57 && bytes[9] === 0x45 && bytes[10] === 0x42 &&
      bytes[11] === 0x50
    ) {
      return 'image/webp';
    }
    return null;
  }

  function isIsoDate(text: string): boolean {
    return /^\d{4}-\d{2}-\d{2}([T ]\d{2}:\d{2}(:\d{2}(\.\d+)?)?(Z|[+-]\d{2}:\d{2})?)?$/.test(text);
  }

  function looksLikeJson(text: string): boolean {
    if (!/^[{[]/.test(text)) return false;
    try {
      const parsed: unknown = JSON.parse(text);
      return parsed !== null && typeof parsed === 'object';
    } catch {
      return false;
    }
  }

  function detectMode(input: unknown, type: string): Mode {
    const hint = type.toLowerCase();
    if (input instanceof Date) return 'datetime';
    if (typeof input === 'string') {
      if (isIsoDate(input.trim()) || /date|time|timestamp/i.test(hint)) return 'datetime';
      if (hexToBytes(input) || base64ToBytes(input)) return 'hex';
      if (looksLikeJson(input)) return 'json';
      return 'text';
    }
    if (input instanceof Uint8Array) return 'hex';
    if (Array.isArray(input) && input.length > 0 && input.every(isByte)) return 'hex';
    if (input !== null && typeof input === 'object') return 'json';
    if (/date|time|timestamp/i.test(hint)) return 'datetime';
    return 'text';
  }

  function isoToInput(iso: string): string {
    const parsed = new Date(iso);
    if (Number.isNaN(parsed.getTime())) return '';
    return dateOnly ? parsed.toISOString().slice(0, 10) : parsed.toISOString().slice(0, 16);
  }

  function inputToIso(): string | null {
    if (isNullValue || !dateValue) return null;
    if (dateOnly) return `${dateValue}T00:00:00.000Z`;
    const parsed = new Date(dateValue);
    return Number.isNaN(parsed.getTime()) ? null : parsed.toISOString();
  }

  let dateOnly = $derived(/date/i.test(columnType) && !/time|timestamp/i.test(columnType));

  $effect(() => {
    if (!open) return;
    const incoming = value;
    const incomingType = columnType;
    mode = detectMode(incoming, incomingType);
    isNullValue = incoming === null || incoming === undefined;
    expanded = new Set();
    editDrafts = {};
    if (typeof incoming === 'string') {
      jsonText = incoming;
      textValue = incoming;
      hexText = incoming;
    } else if (incoming instanceof Uint8Array) {
      jsonText = JSON.stringify([...incoming]);
      textValue = '';
      hexText = `0x${[...incoming].map((byte) => byte.toString(16).padStart(2, '0')).join('')}`;
    } else {
      jsonText = incoming === undefined ? '' : JSON.stringify(incoming, null, 2);
      textValue = incoming === null || incoming === undefined ? '' : String(incoming);
      hexText = '';
    }
    dateValue =
      incoming instanceof Date
        ? isoToInput(incoming.toISOString())
        : typeof incoming === 'string' && isIsoDate(incoming.trim())
          ? isoToInput(incoming.trim())
          : '';
  });

  function safeParse(): { ok: boolean; value?: unknown } {
    try {
      return { ok: true, value: JSON.parse(jsonText) as unknown };
    } catch {
      return { ok: false };
    }
  }

  let parsedJson = $derived.by(safeParse);

  function leafPreview(input: unknown): string {
    if (typeof input === 'string') return input.length > 40 ? `${input.slice(0, 40)}…` : input;
    const text = JSON.stringify(input);
    return text.length > 40 ? `${text.slice(0, 40)}…` : text;
  }

  function buildRows(root: unknown): TreeRow[] {
    const rows: TreeRow[] = [];
    const walk = (current: unknown, path: string[], depth: number): void => {
      if (current === null || typeof current !== 'object') return;
      const entries: [string, unknown][] = Array.isArray(current)
        ? current.map((item, index) => [String(index), item])
        : Object.entries(current as Record<string, unknown>);
      for (const [key, child] of entries) {
        const childPath = [...path, key];
        const hasChildren = child !== null && typeof child === 'object';
        rows.push({
          key,
          path: childPath,
          depth,
          preview: hasChildren
            ? Array.isArray(child)
              ? '[…]'
              : '{…}'
            : leafPreview(child),
          hasChildren,
        });
        if (hasChildren && expanded.has(childPath.join('\u0000'))) walk(child, childPath, depth + 1);
      }
    };
    walk(root, [], 0);
    return rows;
  }

  let treeRows = $derived(parsedJson.ok ? buildRows(parsedJson.value) : []);

  function pathKey(path: string[]): string {
    return path.join('\u0000');
  }

  function togglePath(path: string[]): void {
    const key = pathKey(path);
    const next = new Set(expanded);
    if (next.has(key)) next.delete(key);
    else next.add(key);
    expanded = next;
  }

  function setAtPath(root: unknown, path: string[], nextValue: unknown): unknown {
    const clone: unknown = JSON.parse(JSON.stringify(root ?? {})) as unknown;
    let cursor: Record<string, unknown> | unknown[] = clone as Record<string, unknown>;
    for (let index = 0; index < path.length - 1; index += 1) {
      const step = (cursor as Record<string, unknown>)[path[index]];
      if (step === null || typeof step !== 'object') return clone;
      cursor = step as Record<string, unknown>;
    }
    (cursor as Record<string, unknown>)[path[path.length - 1]] = nextValue;
    return clone;
  }

  function commitEdit(row: TreeRow): void {
    if (readonly || !parsedJson.ok) return;
    const raw = editDrafts[pathKey(row.path)] ?? row.preview;
    let nextValue: unknown = raw;
    try {
      nextValue = JSON.parse(raw) as unknown;
    } catch {
      nextValue = raw;
    }
    jsonText = JSON.stringify(setAtPath(parsedJson.value, row.path, nextValue), null, 2);
  }

  let bytes = $derived.by(() => (mode === 'hex' ? valueToBytes(hexText) ?? valueToBytes(value) : null));

  function hexDump(input: Uint8Array): string {
    const lines: string[] = [];
    for (let offset = 0; offset < input.length; offset += 16) {
      const chunk = input.slice(offset, offset + 16);
      const hex = [...chunk]
        .map((byte, index) => `${byte.toString(16).padStart(2, '0')}${index === 7 ? ' ' : ''}`)
        .join(' ')
        .padEnd(41, ' ');
      const ascii = [...chunk]
        .map((byte) => (byte >= 32 && byte <= 126 ? String.fromCharCode(byte) : '.'))
        .join('');
      lines.push(`${offset.toString(16).padStart(8, '0')}  ${hex}  ${ascii}`);
    }
    return lines.join('\n');
  }

  let mime = $derived(bytes ? imageMime(bytes) : null);

  $effect(() => {
    if (!open || mode !== 'hex' || !bytes || !mime) {
      previewUrl = null;
      return;
    }
    const blob = new Blob([new Uint8Array(bytes)], { type: mime });
    const url = URL.createObjectURL(blob);
    previewUrl = url;
    return () => URL.revokeObjectURL(url);
  });

  function handleWindowKeydown(event: KeyboardEvent): void {
    if (open && event.key === 'Escape') {
      event.stopPropagation();
      onClose();
    }
  }

  function save(): void {
    if (readonly || !onSave) return;
    if (mode === 'json') {
      if (!parsedJson.ok) return;
      onSave(parsedJson.value);
    } else if (mode === 'text') {
      onSave(textValue);
    } else if (mode === 'hex') {
      onSave(bytes ?? hexText);
    } else {
      onSave(inputToIso());
    }
    onClose();
  }

  let canSave = $derived(!readonly && (mode !== 'json' || parsedJson.ok));
</script>

<svelte:window onkeydown={handleWindowKeydown} />

{#if open}
  <div
    class="fp-rich-overlay"
    role="presentation"
    style="position:fixed;inset:0;z-index:80;display:flex;justify-content:flex-end;background:rgba(0,0,0,0.45)"
    onclick={(event) => {
      if (event.target === event.currentTarget) onClose();
    }}
  >
    <div
      class="fp-rich-drawer"
      role="dialog"
      aria-modal="true"
      aria-label={columnName}
      style="width:min(640px,100vw);height:100%;display:flex;flex-direction:column;background:var(--color-panel-solid,var(--gray-1));border-left:1px solid var(--gray-a5)"
    >
      <div style="display:flex;align-items:center;gap:8px;padding:10px 14px;border-bottom:1px solid var(--gray-a5)">
        <span style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;font-weight:600">{columnName}</span>
        {#if columnType}
          <span class="fp-sublabel" style="text-transform:uppercase">{columnType}</span>
        {/if}
        <button class="fp-icon-btn sm" onclick={onClose} aria-label={t('common.close')}>
          <Icon name="x" size={13} />
        </button>
      </div>

      <div style="display:flex;gap:4px;padding:8px 14px;border-bottom:1px solid var(--gray-a4);flex:0 0 auto">
        {#each MODES as item (item)}
          <button
            type="button"
            class="fp-btn ghost sm"
            data-active={mode === item}
            aria-pressed={mode === item}
            onclick={() => (mode = item)}
            style="text-transform:uppercase"
          >
            {LABELS[item]}
          </button>
        {/each}
      </div>

      <div style="flex:1;min-height:0;overflow:auto;padding:14px">
        {#if mode === 'json'}
          <div style="display:flex;align-items:center;gap:6px;margin-bottom:10px">
            <button
              type="button"
              class="fp-btn ghost sm"
              disabled={readonly || !parsedJson.ok}
              onclick={() => {
                if (parsedJson.ok) jsonText = JSON.stringify(parsedJson.value, null, 2);
              }}
            >
              {TOKEN.pretty}
            </button>
            <button
              type="button"
              class="fp-btn ghost sm"
              disabled={readonly || !parsedJson.ok}
              onclick={() => {
                if (parsedJson.ok) jsonText = JSON.stringify(parsedJson.value);
              }}
            >
              {TOKEN.minify}
            </button>
            <span
              class="fp-sublabel"
              data-invalid={!parsedJson.ok}
              style={parsedJson.ok ? 'text-transform:uppercase' : 'color:var(--red-9)'}
            >
              {parsedJson.ok ? TOKEN.valid : t('addRow.invalidJson')}
            </span>
          </div>
          <textarea
            class="fp-textarea"
            style="width:100%;min-height:110px;font-family:var(--font-mono,monospace)"
            bind:value={jsonText}
            readonly={readonly}
            spellcheck="false"
            aria-label={columnName}
          ></textarea>
          <div style="margin-top:10px;border:1px solid var(--gray-a4);border-radius:5px;overflow:hidden">
            {#each treeRows as row (pathKey(row.path))}
              <div style={`display:flex;align-items:center;gap:6px;padding-left:${row.depth * 14 + 8}px;padding-top:3px;padding-bottom:3px`}>
                {#if row.hasChildren}
                  <button
                    type="button"
                    class="fp-icon-btn sm"
                    onclick={() => togglePath(row.path)}
                    aria-label={row.key}
                  >
                    <Icon name={expanded.has(pathKey(row.path)) ? 'chevron-down' : 'chevron-right'} size={11} />
                  </button>
                {:else}
                  <span style="width:20px"></span>
                {/if}
                <span class="fp-sublabel" style="min-width:70px;overflow:hidden;text-overflow:ellipsis">{row.key}</span>
                {#if row.hasChildren}
                  <span class="fp-sublabel">{row.preview}</span>
                {:else}
                  <input
                    class="fp-input sm"
                    style="flex:1;min-width:0;font-family:var(--font-mono,monospace)"
                    value={editDrafts[pathKey(row.path)] ?? row.preview}
                    readonly={readonly}
                    aria-label={row.key}
                    oninput={(event) => {
                      editDrafts = { ...editDrafts, [pathKey(row.path)]: event.currentTarget.value };
                    }}
                    onblur={() => commitEdit(row)}
                    onkeydown={(event) => {
                      if (event.key === 'Enter') commitEdit(row);
                    }}
                  />
                {/if}
              </div>
            {/each}
          </div>
        {:else if mode === 'text'}
          <textarea
            class="fp-textarea"
            style="width:100%;min-height:240px;font-family:var(--font-mono,monospace)"
            bind:value={textValue}
            readonly={readonly}
            spellcheck="false"
            aria-label={columnName}
          ></textarea>
          <div class="fp-sublabel" style="margin-top:8px;text-transform:uppercase">{TOKEN.utf8}</div>
        {:else if mode === 'hex'}
          <div style="display:flex;align-items:center;gap:10px;margin-bottom:8px">
            <span class="fp-sublabel" style="text-transform:uppercase">{TOKEN.bytes}</span>
            <span>{bytes ? bytes.length : 0}</span>
            {#if mime}
              <span class="fp-sublabel" style="text-transform:uppercase">{TOKEN.image}</span>
            {/if}
          </div>
          <input
            class="fp-input"
            style="width:100%;font-family:var(--font-mono,monospace)"
            bind:value={hexText}
            readonly={readonly}
            spellcheck="false"
            aria-label={columnName}
          />
          {#if previewUrl}
            <div style="margin-top:10px;max-height:220px;overflow:auto;border:1px solid var(--gray-a4);border-radius:5px">
              <img src={previewUrl} alt={columnName} style="display:block;max-width:100%" />
            </div>
          {/if}
          {#if bytes}
            <pre style="margin:10px 0;padding:8px;overflow:auto;border:1px solid var(--gray-a4);border-radius:5px;font-family:var(--font-mono,monospace);font-size:11px">{hexDump(bytes)}</pre>
          {/if}
        {:else}
          <div style="display:flex;align-items:center;gap:8px;margin-bottom:10px">
            <button
              type="button"
              class="fp-btn ghost sm"
              disabled={readonly}
              data-active={isNullValue}
              onclick={() => (isNullValue = !isNullValue)}
            >
              {t('common.null')}
            </button>
            <span class="fp-sublabel" style="text-transform:uppercase">{TOKEN.iso}</span>
            <span class="fp-sublabel" style="text-transform:uppercase">{TOKEN.utc}</span>
          </div>
          <input
            class="fp-input"
            style="width:100%"
            type={dateOnly ? 'date' : 'datetime-local'}
            bind:value={dateValue}
            disabled={readonly || isNullValue}
            aria-label={columnName}
          />
          <div class="fp-sublabel" style="margin-top:10px;font-family:var(--font-mono,monospace)">
            {isNullValue ? t('common.null') : inputToIso() ?? ''}
          </div>
        {/if}
      </div>

      <div style="display:flex;justify-content:flex-end;gap:8px;padding:10px 14px;border-top:1px solid var(--gray-a5)">
        <button type="button" class="fp-btn ghost" onclick={onClose}>{t('common.cancel')}</button>
        <button type="button" class="fp-btn solid" disabled={!canSave} onclick={save}>
          {t('common.saveChanges')}
        </button>
      </div>
    </div>
  </div>
{/if}
