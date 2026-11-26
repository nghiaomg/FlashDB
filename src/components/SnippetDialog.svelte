<script lang="ts">
  import Dialog from './ui/Dialog.svelte';
  import { folderLabel, localizeSnippet, t } from '@/lib/i18n';
  import type { Snippet } from '@/types';

  const FOLDER_OPTIONS = ['schema', 'monitor', 'debug', 'migration', 'data', 'general'];

  let {
    open,
    onOpenChange,
    initial,
    defaultSql = '',
    onSave,
  }: {
    open: boolean;
    onOpenChange: (open: boolean) => void;
    initial?: Snippet | null;
    defaultSql?: string;
    onSave: (snippet: Snippet) => void;
  } = $props();

  let form = $state<Snippet>({
    id: '',
    name: '',
    folder: 'general',
    sql: '',
    description: '',
    createdAt: 0,
    updatedAt: 0,
  });

  $effect(() => {
    if (!open) return;
    if (initial) {
      form = { ...localizeSnippet(initial) };
    } else {
      const now = Date.now();
      form = {
        id: `snip-${now.toString(36)}-${Math.random().toString(36).slice(2, 7)}`,
        name: '',
        folder: 'general',
        sql: defaultSql ?? '',
        description: '',
        createdAt: now,
        updatedAt: now,
      };
    }
  });

  function handleSave() {
    if (!form.name.trim()) return;
    onSave({ ...form, updatedAt: Date.now() });
    onOpenChange(false);
  }
</script>

<Dialog
  {open}
  onClose={() => onOpenChange(false)}
  title={initial ? t('snippets.editTitle') : t('snippets.newTitle')}
  description={t('snippets.descriptionText')}
  width={540}
>
  <div style="display:flex;flex-direction:column;gap:12px">
    <div style="display:flex;gap:12px">
      <div class="fp-field" style="flex:2">
        <label for="snippet-name">{t('common.name')}</label>
        <input
          id="snippet-name"
          class="fp-input"
          bind:value={form.name}
          placeholder={t('snippets.namePlaceholder')}
          autofocus
        />
      </div>
      <div class="fp-field" style="flex:1">
        <label for="snippet-folder">{t('common.folder')}</label>
        <select id="snippet-folder" class="fp-select" bind:value={form.folder}>
          {#each FOLDER_OPTIONS as folder (folder)}
            <option value={folder}>{folderLabel(folder)}</option>
          {/each}
        </select>
      </div>
    </div>

    <div class="fp-field">
      <label for="snippet-desc">{t('snippets.descriptionLabel')}</label>
      <input
        id="snippet-desc"
        class="fp-input"
        bind:value={form.description}
        placeholder={t('snippets.descriptionPlaceholder')}
      />
    </div>

    <div class="fp-field">
      <label for="snippet-sql">{t('common.sql')}</label>
      <textarea
        id="snippet-sql"
        class="fp-textarea"
        style="min-height:200px"
        bind:value={form.sql}
        spellcheck="false"
      ></textarea>
    </div>
  </div>

  {#snippet footer()}
    <button class="fp-btn ghost" onclick={() => onOpenChange(false)}>{t('common.cancel')}</button>
    <button class="fp-btn solid" onclick={handleSave} disabled={!form.name.trim()}>
      {t('snippets.saveButton')}
    </button>
  {/snippet}
</Dialog>
