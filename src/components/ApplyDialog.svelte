<script lang="ts">
  import Dialog from './ui/Dialog.svelte';
  import { t } from '@/lib/i18n';

  let {
    open,
    statements,
    applying,
    result,
    onApply,
    onClose,
  }: {
    open: boolean;
    statements: string[];
    applying: boolean;
    result: { ok: boolean; message: string } | null;
    onApply: () => void;
    onClose: () => void;
  } = $props();
</script>

<Dialog
  {open}
  onClose={onClose}
  title={t('apply.title')}
  description={t('apply.description')}
  width={640}
>
  {#if result}
    <div class="fp-callout" class:green={result.ok} class:red={!result.ok}>
      {result.message}
    </div>
  {:else}
    <pre class="fp-codeblock" style="max-height:300px;margin:0">BEGIN;
{statements.join(';\n')}{statements.length > 0 ? ';' : ''}
COMMIT;</pre>
  {/if}

  {#snippet footer()}
    <button class="fp-btn ghost" onclick={onClose} disabled={applying}>
      {result ? t('apply.close') : t('common.cancel')}
    </button>
    {#if !result}
      <button class="fp-btn solid" onclick={onApply} disabled={applying || statements.length === 0}>
        {#if applying}
          <span class="fp-spinner"></span>
        {/if}
        {t('apply.runTransaction')}
      </button>
    {/if}
  {/snippet}
</Dialog>
