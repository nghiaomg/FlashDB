<script lang="ts">
  import CellText from './CellText.svelte';
  import Menu from './ui/Menu.svelte';
  import Icon from './Icon.svelte';
  import { displayText, neutralRow, neutralValue } from '@/lib/format';
  import { valueToSqlLiteral, buildSelectStatement } from '@/lib/sqlBuilders';
  import { t } from '@/lib/i18n';
  import type { SqlDialect } from '@/lib/dialect';
  import type { QueryField } from '@/types';

  interface PendingEdit {
    oldValue: unknown;
    newValue: unknown;
    dataTypeID: number;
  }

  let {
    field,
    isPk,
    pendingEdit,
    isEditing,
    value,
    canEdit,
    editDraft,
    onDraft,
    onBeginEdit,
    onCommitEdit,
    onCancelEdit,
    getCompleteRowObj,
    allFields,
    primaryKeys,
    schema,
    table,
    dialect,
    onDeleteRow,
    onOpenRichCell,
  }: {
    field: QueryField;
    isPk: boolean;
    pendingEdit?: PendingEdit;
    isEditing: boolean;
    value: unknown;
    canEdit: boolean;
    editDraft: string;
    onDraft: (value: string) => void;
    onBeginEdit: () => void;
    onCommitEdit: () => void;
    onCancelEdit: () => void;
    getCompleteRowObj: () => Record<string, unknown>;
    allFields: QueryField[];
    primaryKeys: string[];
    schema: string;
    table: string;
    dialect: SqlDialect;
    onDeleteRow?: () => void;
    onOpenRichCell?: () => void;
  } = $props();

  let menuOpen = $state(false);
  let menuX = $state(0);
  let menuY = $state(0);
  let skipBlur = $state(false);

  function openMenu(event: MouseEvent) {
    event.preventDefault();
    menuX = event.clientX;
    menuY = event.clientY;
    menuOpen = true;
  }

  function focusInput(node: HTMLInputElement) {
    node.focus();
    node.select();
  }

  function handleKeydown(event: KeyboardEvent) {
    if (event.key === 'Enter') {
      event.preventDefault();
      skipBlur = true;
      onCommitEdit();
    } else if (event.key === 'Escape') {
      event.preventDefault();
      skipBlur = true;
      onCancelEdit();
    }
  }

  function handleBlur() {
    if (skipBlur) {
      skipBlur = false;
      return;
    }
    onCommitEdit();
  }

  async function copyCell() {
    menuOpen = false;
    const neutral = neutralValue(value);
    const text =
      neutral === null || neutral === undefined
        ? t('common.null')
        : typeof neutral === 'object'
          ? JSON.stringify(neutral)
          : String(neutral);
    try {
      await navigator.clipboard.writeText(text);
    } catch {
      // Clipboard access can be denied; nothing else to do.
    }
  }

  async function copyRowJson() {
    menuOpen = false;
    try {
      await navigator.clipboard.writeText(JSON.stringify(neutralRow(getCompleteRowObj()), null, 2));
    } catch {
      // Clipboard access can be denied; nothing else to do.
    }
  }

  async function copyRowSelect() {
    menuOpen = false;
    const rowObj = getCompleteRowObj();
    const presentPks = primaryKeys.filter((key) =>
      Object.prototype.hasOwnProperty.call(rowObj, key)
    );
    const sql = buildSelectStatement(dialect, schema, table, {
      where: rowObj,
      primaryKeys: presentPks,
      fields: allFields,
      limit: 1,
    });
    try {
      await navigator.clipboard.writeText(sql);
    } catch {
      // Clipboard access can be denied; nothing else to do.
    }
  }

  function rowInsertSql(): string {
    const obj = getCompleteRowObj();
    const names = allFields.map((item) => dialect.quoteIdent(item.name)).join(', ');
    const values = allFields
      .map((item) => valueToSqlLiteral(obj[item.name], item.dataTypeID, dialect))
      .join(', ');
    return `INSERT INTO ${dialect.quoteQualified(schema, table)} (${names}) VALUES (${values});`;
  }

  async function copyRowInsert() {
    menuOpen = false;
    try {
      await navigator.clipboard.writeText(rowInsertSql());
    } catch {
      // Clipboard access can be denied; nothing else to do.
    }
  }
</script>

<td
  class="fp-explorer-cell"
  data-readonly={!canEdit || isPk}
  data-editing={isEditing}
  style={pendingEdit
    ? 'background:var(--amber-a3)'
    : isEditing
      ? 'background:var(--accent-a3)'
      : ''}
  title={pendingEdit ? t('data.originalValue', { value: displayText(pendingEdit.oldValue) }) : undefined}
  ondblclick={onBeginEdit}
  oncontextmenu={openMenu}
>
  {#if isEditing}
    <input
      use:focusInput
      value={editDraft}
      oninput={(event) => onDraft(event.currentTarget.value)}
      onblur={handleBlur}
      onkeydown={handleKeydown}
      spellcheck="false"
      style="width:100%;height:100%;min-height:28px;box-sizing:border-box;background:var(--color-panel-solid);border:1px solid var(--accent-8);border-radius:3px;color:var(--gray-12);padding:2px 6px;font:inherit;outline:none"
    />
  {:else}
    <div class="fp-cell-content">
      <CellText {value} />
    </div>
  {/if}
</td>

<Menu open={menuOpen} x={menuX} y={menuY} onClose={() => (menuOpen = false)}>
  <button class="fp-menu-item" onclick={copyCell}>
    <Icon name="copy" size={13} /> {t('data.copyCell')}
  </button>
  <button class="fp-menu-item" onclick={copyRowJson}>
    <Icon name="file-text" size={13} /> {t('data.copyRowJson')}
  </button>
  {#if onOpenRichCell}
    <button
      class="fp-menu-item"
      onclick={() => {
        menuOpen = false;
        onOpenRichCell?.();
      }}
    >
      <Icon name="eye" size={13} /> {t('data.openRichCell')}
    </button>
  {/if}
  {#if dialect.kind === 'sql'}
    <button class="fp-menu-item" onclick={copyRowSelect}>
      <Icon name="copy" size={13} /> {t('data.copyRowSelect')}
    </button>
    <button class="fp-menu-item" onclick={copyRowInsert}>
      <Icon name="code" size={13} /> {t('data.copyRowInsert')}
    </button>
  {/if}
  {#if onDeleteRow}
    <div class="fp-menu-sep"></div>
    <button
      class="fp-menu-item danger"
      onclick={() => {
        menuOpen = false;
        onDeleteRow?.();
      }}
    >
      <Icon name="trash" size={13} /> {t('data.deleteRow')}
    </button>
  {/if}
</Menu>
