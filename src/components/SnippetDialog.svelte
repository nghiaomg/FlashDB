<script lang="ts">
  import Dialog from './ui/Dialog.svelte';
  import Icon from './Icon.svelte';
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
    tags: [],
    createdAt: 0,
    updatedAt: 0,
  });
  let tagInput = $state('');
  let nameInput = $state<HTMLInputElement | undefined>();

  $effect(() => {
    if (open) nameInput?.focus();
  });

  $effect(() => {
    if (!open) return;
    tagInput = '';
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

  function addTags() {
    const parts = tagInput
      .split(',')
      .map((part) => part.trim())
      .filter(Boolean);
    if (parts.length === 0) return;
    form.tags = [...new Set([...(form.tags ?? []), ...parts])];
    tagInput = '';
  }

  function removeTag(tag: string) {
    form.tags = (form.tags ?? []).filter((item) => item !== tag);
  }

  function handleTagKeydown(event: KeyboardEvent) {
    if (event.key === 'Enter' || event.key === ',') {
      event.preventDefault();
      addTags();
    } else if (event.key === 'Backspace' && !tagInput && form.tags?.length) {
      removeTag(form.tags[form.tags.length - 1]);
    }
  }

  function handleSave() {
    addTags();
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
          bind:this={nameInput}
          bind:value={form.name}
          placeholder={t('snippets.namePlaceholder')}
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
      <label for="snippet-tags">{t('snippets.tagsLabel')}</label>
      <div style="display:flex;flex-wrap:wrap;gap:5px;align-items:center">
        {#each form.tags ?? [] as tag (tag)}
          <button
            class="fp-badge"
            onclick={() => removeTag(tag)}
            aria-label={t('snippets.removeTag', { tag })}
          >
            {tag}
            <Icon name="x" size={10} />
          </button>
        {/each}
        <input
          id="snippet-tags"
          class="fp-input"
          style="flex:1;min-width:140px"
          bind:value={tagInput}
          onkeydown={handleTagKeydown}
          placeholder={t('snippets.tagsPlaceholder')}
        />
        <button class="fp-btn" onclick={addTags} disabled={!tagInput.trim()}>
          {t('snippets.addTag')}
        </button>
      </div>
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
