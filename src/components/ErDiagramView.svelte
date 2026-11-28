<script lang="ts">
  import { onMount } from 'svelte';
  import { buildErDiagram, type ErDiagram, type ErTableInput } from '@/lib/erDiagram';
  import {
    ensureSchemaMetadata,
    ensureTableColumns,
  } from '@/stores/schema.svelte';

  interface Props {
    connectionId: string;
    onSelectTable?: (schema: string, table: string) => void;
  }

  let { connectionId, onSelectTable }: Props = $props();

  let diagram = $state<ErDiagram>(buildErDiagram([]));
  let loading = $state(false);
  let pan = $state<{ x: number; y: number }>({ x: 0, y: 0 });
  let zoom = $state(1);
  let hovered = $state<string | null>(null);
  let selected = $state<string | null>(null);
  let dragging = $state(false);
  let origin = $state<{ x: number; y: number }>({ x: 0, y: 0 });

  const fkColumns = $derived.by(
    () => new Set(diagram.edges.map((edge) => `${edge.fromKey}:${edge.fromColumn}`))
  );
  const zoomLabel = $derived(`${Math.round(zoom * 100)}%`);

  async function load(): Promise<void> {
    loading = true;
    const context = await ensureSchemaMetadata(connectionId);
    const inputs: ErTableInput[] = [];
    for (const entry of context.tables ?? []) {
      const separator = entry.lastIndexOf('.');
      const schema = separator === -1 ? '' : entry.slice(0, separator);
      const table = separator === -1 ? entry : entry.slice(separator + 1);
      const names = await ensureTableColumns(connectionId, schema || null, table);
      inputs.push({
        schema,
        table,
        columns: names.map((name) => ({ name, isPk: name.toLowerCase() === 'id' })),
      });
    }
    diagram = buildErDiagram(inputs);
    loading = false;
  }

  onMount(() => {
    void load();
  });

  function setZoom(next: number): void {
    zoom = Math.max(0.25, Math.min(4, next));
  }

  function zoomBy(delta: number): void {
    setZoom(zoom + delta);
  }

  function resetView(): void {
    zoom = 1;
    pan = { x: 0, y: 0 };
  }

  function onWheel(event: WheelEvent): void {
    event.preventDefault();
    setZoom(zoom * (event.deltaY < 0 ? 1.1 : 0.9));
  }

  function onPointerDown(event: PointerEvent): void {
    dragging = true;
    origin = { x: event.clientX, y: event.clientY };
    if (event.currentTarget instanceof Element) {
      event.currentTarget.setPointerCapture(event.pointerId);
    }
  }

  function onPointerMove(event: PointerEvent): void {
    if (!dragging) return;
    pan = {
      x: pan.x + event.clientX - origin.x,
      y: pan.y + event.clientY - origin.y,
    };
    origin = { x: event.clientX, y: event.clientY };
  }

  function onPointerUp(): void {
    dragging = false;
  }

  function select(nodeKey: string, schema: string, table: string): void {
    selected = nodeKey;
    onSelectTable?.(schema, table);
  }
</script>

<div class="er-root">
  <div class="er-toolbar">
    <button type="button" title="+" onclick={() => zoomBy(0.25)}>+</button>
    <button type="button" title="-" onclick={() => zoomBy(-0.25)}>-</button>
    <button type="button" title="1:1" onclick={resetView}>1:1</button>
    <span class="er-zoom">{zoomLabel}</span>
    {#if diagram.truncated}<span class="er-zoom">40</span>{/if}
    {#if loading}<span class="er-zoom">0</span>{/if}
  </div>

  <div
    class="er-viewport"
    role="presentation"
    onpointerdown={onPointerDown}
    onpointermove={onPointerMove}
    onpointerup={onPointerUp}
    onpointerleave={onPointerUp}
    onwheel={onWheel}
  >
    <svg
      viewBox={`0 0 ${diagram.width} ${diagram.height}`}
      preserveAspectRatio="xMidYMin meet"
      aria-hidden="true"
    >
      <g transform={`translate(${pan.x} ${pan.y}) scale(${zoom})`}>
        {#each diagram.edges as edge (edge.id)}
          <path
            d={edge.path}
            class="er-edge"
            class:inferred={edge.inferred}
          />
        {/each}
        {#each diagram.nodes as node (node.key)}
          <g
            role="button"
            tabindex="0"
            class="er-node"
            class:hovered={hovered === node.key}
            class:selected={selected === node.key}
            onpointerenter={() => (hovered = node.key)}
            onpointerleave={() => (hovered = null)}
            onclick={() => select(node.key, node.schema, node.table)}
            onkeydown={(event) => {
              if (event.key === 'Enter') select(node.key, node.schema, node.table);
            }}
          >
            <rect
              class="er-node-box"
              x={node.x}
              y={node.y}
              width={node.width}
              height={node.height}
            />
            <text class="er-node-title" x={node.x + 10} y={node.y + 23}>{node.key}</text>
            {#each node.columns as column, index (column.name)}
              <text
                class="er-column"
                x={node.x + 10}
                y={node.y + 58 + index * 22}
              >{column.name}</text>
              <text
                class="er-badge"
                x={node.x + node.width - 34}
                y={node.y + 58 + index * 22}
              >{column.isPk ? 'PK' : fkColumns.has(`${node.key}:${column.name}`) ? 'FK' : ''}</text>
            {/each}
          </g>
        {/each}
      </g>
    </svg>
  </div>
</div>

<style>
  .er-root {
    display: flex;
    flex-direction: column;
    min-height: 0;
    height: 100%;
    background: var(--gray-1);
  }
  .er-toolbar {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 6px 8px;
    border-bottom: 1px solid var(--gray-7);
  }
  .er-toolbar button {
    min-width: 26px;
    height: 24px;
    padding: 0 6px;
    border: 1px solid var(--gray-7);
    border-radius: 4px;
    background: var(--gray-2);
    color: var(--gray-12);
    cursor: pointer;
  }
  .er-toolbar button:hover {
    border-color: var(--accent-8);
    color: var(--accent-11);
  }
  .er-zoom {
    font-size: 11px;
    color: var(--gray-11);
    font-variant-numeric: tabular-nums;
  }
  .er-viewport {
    flex: 1;
    min-height: 0;
    overflow: hidden;
    cursor: grab;
    background: var(--color-panel);
  }
  .er-viewport svg {
    display: block;
    width: 100%;
    height: 100%;
  }
  .er-edge {
    fill: none;
    stroke: var(--gray-8);
    stroke-width: 1.5;
  }
  .er-edge.inferred {
    stroke-dasharray: 4 3;
    stroke: var(--gray-9);
  }
  .er-node-box {
    fill: var(--color-panel-solid);
    stroke: var(--gray-7);
    stroke-width: 1;
  }
  .er-node.hovered .er-node-box,
  .er-node.selected .er-node-box {
    stroke: var(--accent-9);
    stroke-width: 2;
  }
  .er-node {
    cursor: pointer;
  }
  .er-node-title {
    fill: var(--gray-12);
    font-size: 12px;
    font-weight: 600;
  }
  .er-column {
    fill: var(--gray-11);
    font-size: 11px;
  }
  .er-badge {
    fill: var(--accent-11);
    font-size: 9px;
    text-anchor: end;
  }
</style>
