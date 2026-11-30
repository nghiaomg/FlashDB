<script lang="ts">
  import { untrack } from 'svelte';
  import Dialog from './ui/Dialog.svelte';
  import Icon from './Icon.svelte';
  import { t } from '@/lib/i18n';
  import {
    applyTransformPipeline,
    BUILTIN_TRANSFORM_PRESETS,
    validateTransformExpression,
    type TransformRule,
    type TransformStepKind,
  } from '@/lib/scriptTransformer';

  let {
    open = false,
    columns = [],
    rows = [],
    onApplyRows,
    onClose,
  }: {
    open?: boolean;
    columns?: string[];
    rows?: Record<string, unknown>[];
    onApplyRows?: (nextColumns: string[], nextRows: Record<string, unknown>[]) => void;
    onClose: () => void;
  } = $props();

  const KINDS: TransformStepKind[] = [
    'trim', 'uppercase', 'lowercase', 'replace', 'coalesce', 'round',
    'multiply', 'concat', 'filter_eq', 'filter_contains', 'expr',
  ];

  let rules = $state<TransformRule[]>(untrack(() => BUILTIN_TRANSFORM_PRESETS.map((preset) => ({ ...preset.rule }))));
  let selected = $state(0);

  let result = $derived(applyTransformPipeline(columns, rows, rules));
  let activeRule = $derived(rules[selected]);
  let validation = $derived(
    activeRule?.kind === 'expr'
      ? validateTransformExpression(String(activeRule.value ?? ''))
      : { valid: true }
  );

  function addRule(): void {
    rules = [...rules, { id: `rule-${Date.now().toString(36)}`, kind: 'trim', column: columns[0] ?? '' }];
    selected = rules.length - 1;
  }

  function removeRule(index: number): void {
    rules = rules.filter((_, i) => i !== index);
    selected = Math.max(0, Math.min(selected, rules.length - 1));
  }

  function moveRule(index: number, delta: number): void {
    const target = index + delta;
    if (target < 0 || target >= rules.length) return;
    const next = [...rules];
    const item = next[index];
    next[index] = next[target];
    next[target] = item;
    rules = next;
    selected = target;
  }

  function apply(): void {
    onApplyRows?.(result.columns, result.rows);
    onClose();
  }
</script>

<Dialog {open} {onClose} title={t('common.name')} width={860}>
  <div style="display:flex;flex-direction:column;gap:10px">
    <div style="display:flex;gap:6px;flex-wrap:wrap;align-items:center">
      <button class="fp-btn sm soft" onclick={addRule}>{t('common.saveChanges')}</button>
      <span class="fp-result-meta">
        ROW {result.rows.length} | modified {result.modifiedCells} | filtered {result.filteredOut}
      </span>
      <button class="fp-btn sm solid" onclick={apply}>{t('common.saveChanges')}</button>
    </div>

    {#each rules as rule, index (rule.id)}
      <div
        style="display:flex;gap:6px;align-items:center;border:1px solid var(--gray-a4);border-radius:4px;padding:6px"
      >
        <button class="fp-icon-btn sm" onclick={() => (selected = index)} aria-label={String(index)}>
          {index + 1}
        </button>
        <select class="fp-input sm" bind:value={rule.kind}>
          {#each KINDS as kind (kind)}<option value={kind}>{kind}</option>{/each}
        </select>
        <select class="fp-input sm" bind:value={rule.column}>
          {#each columns as column (column)}<option value={column}>{column}</option>{/each}
        </select>
        <input class="fp-input sm" bind:value={rule.value} />
        <span class="fp-badge" title={validation.reason ?? ''}>
          {rule.kind === 'expr' ? (validation.valid ? 'OK' : 'ERR') : rule.kind}
        </span>
        <button class="fp-icon-btn sm" onclick={() => moveRule(index, -1)} aria-label="up">-</button>
        <button class="fp-icon-btn sm" onclick={() => moveRule(index, 1)} aria-label="down">+</button>
        <button class="fp-icon-btn sm" onclick={() => removeRule(index)} aria-label="x">
          <Icon name="x" size={11} />
        </button>
      </div>
    {/each}

    {#each result.errors as message (message)}
      <div class="fp-error">{message}</div>
    {/each}
  </div>
</Dialog>
