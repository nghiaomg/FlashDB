<script lang="ts">
  import Icon from './Icon.svelte';
  import Menu from './ui/Menu.svelte';
  import { environmentLabel, te, t } from '@/lib/i18n';
  import { ENV_COLOR, ENV_ORDER, envLabel } from '@/lib/env';
  import type { ConnectionConfig, Environment } from '@/types';

  let {
    connections,
    activeId,
    onConnect,
    onSelect,
    onEdit,
    onAddNew,
    onOpenMonitor,
  }: {
    connections: ConnectionConfig[];
    activeId: string | null;
    onConnect: (id: string) => Promise<{ ok: boolean; error?: string }>;
    onSelect?: (id: string | null) => void | Promise<void>;
    onEdit: (config: ConnectionConfig) => void;
    onAddNew?: () => void;
    onOpenMonitor?: () => void;
  } = $props();
  let connectingId = $state<string | null>(null);
  let error = $state<string | null>(null);
  let filter = $state('');
  let collapsed = $state<Record<string, boolean>>({});
  let menuOpen = $state(false);
  let menuX = $state(0);
  let menuY = $state(0);
  let menuConfig = $state<ConnectionConfig | null>(null);

  let grouped = $derived.by(() => {
    const query = filter.trim().toLowerCase();
    const matches = (config: ConnectionConfig) =>
      !query ||
      config.name.toLowerCase().includes(query) ||
      config.host.toLowerCase().includes(query) ||
      config.database.toLowerCase().includes(query) ||
      config.user.toLowerCase().includes(query);
    const out: Partial<Record<Environment, ConnectionConfig[]>> = {};
    for (const config of connections.filter(matches)) {
      const key = config.env;
      (out[key] ??= []).push(config);
    }
    return out;
  });

  let orderedEnvs = $derived(ENV_ORDER.filter((env) => grouped[env]?.length));

  async function handleActivate(config: ConnectionConfig) {
    if (config.id === activeId) return;
    if (connectingId) return;
    connectingId = config.id;
    error = null;
    try {
      const result = await onConnect(config.id);
      if (!result.ok) error = te(result.error) || t('connectionList.connectionFailed');
    } finally {
      connectingId = null;
    }
  }

  async function handleLiveQueryMonitor(config: ConnectionConfig) {
    if (connectingId) return;
    error = null;
    try {
      if (config.id !== activeId) {
        connectingId = config.id;
        const result = await onConnect(config.id);
        if (!result.ok) {
          error = te(result.error) || t('connectionList.connectionFailed');
          return;
        }
      }
      onOpenMonitor?.();
    } catch (err) {
      error = err instanceof Error ? err.message : t('connectionList.monitorFailed');
    } finally {
      connectingId = null;
    }
  }

  function openMenu(event: MouseEvent, config: ConnectionConfig) {
    event.preventDefault();
    menuConfig = config;
    menuX = event.clientX;
    menuY = event.clientY;
    menuOpen = true;
  }

  function menuBusy(): boolean {
    return connectingId !== null && connectingId !== menuConfig?.id;
  }
</script>

{#if connections.length === 0}
  <div class="fp-empty-state">
    <div style="margin-bottom:8px">{t('connectionList.noConnections')}</div>
    {#if onAddNew}
      <button class="fp-btn sm soft" onclick={onAddNew}>
        <Icon name="plus" size={12} /> {t('connectionList.newConnection')}
      </button>
    {/if}
  </div>
{:else}
  <div class="fp-conn-list">
    <div class="fp-explorer-search" style="flex:none">
      <span class="fp-search-icon"><Icon name="search" size={13} /></span>
      <input
        class="fp-input sm"
        placeholder={t('connectionList.filterPlaceholder')}
        bind:value={filter}
      />
    </div>

    {#if error}
      <div class="fp-error">{error}</div>
    {/if}

    {#if orderedEnvs.length === 0}
      <div class="fp-sublabel" style="padding:2px 6px">{t('connectionList.noMatches')}</div>
    {/if}

    {#each orderedEnvs as env (env)}
      {@const items = grouped[env] ?? []}
      <div>
        <div
          class="fp-conn-group-head"
          role="button"
          tabindex="0"
          onclick={() => (collapsed[env] = !collapsed[env])}
          onkeydown={(event) => {
            if (event.key === 'Enter' || event.key === ' ') collapsed[env] = !collapsed[env];
          }}
        >
          <Icon name={collapsed[env] ? 'chevron-right' : 'chevron-down'} size={12} />
          <span class="fp-dot" style={`background:${ENV_COLOR[env]}`}></span>
          <span>{environmentLabel(env)}</span>
          <span class="fp-badge" style="margin-left:auto">{items.length}</span>
        </div>

        {#if !collapsed[env]}
          <div style="display:flex;flex-direction:column;gap:2px">
            {#each items as config (config.id)}
              {@const isActive = config.id === activeId}
              {@const isConnecting = config.id === connectingId}
              {@const isBusy = connectingId !== null && !isConnecting}
              <div
                class="fp-conn-item"
                data-active={isActive}
                data-busy={isBusy}
                data-connecting={isConnecting}
                role="button"
                tabindex="0"
                onclick={() => handleActivate(config)}
                onkeydown={(event) => {
                  if (event.key === 'Enter') handleActivate(config);
                }}
                oncontextmenu={(event) => openMenu(event, config)}
                ondblclick={(event) => {
                  event.stopPropagation();
                  onSelect?.(config.id);
                }}
              >
                {#if isConnecting}
                  <span class="fp-spinner" style="width:10px;height:10px"></span>
                {:else}
                  <span
                    class="fp-dot"
                    style={`background:${isActive ? 'var(--green-9)' : 'var(--gray-8)'}`}
                  ></span>
                {/if}
                <div class="fp-conn-meta">
                  <span class="fp-conn-name" style={isActive ? 'font-weight:600' : ''}>{config.name}</span>
                  <span class="fp-conn-sub">
                    {config.driver === 'duckdb'
                      ? config.database
                      : `${config.host}:${config.port}/${config.database}`}
                  </span>
                </div>
                {#if isConnecting}
                  <span class="fp-sublabel">{t('connectionList.connecting')}</span>
                {:else if !isActive}
                  <button
                    class="fp-btn ghost xs"
                    disabled={isBusy}
                    onclick={(event) => {
                      event.stopPropagation();
                      handleActivate(config);
                    }}
                    title={t('connectionList.connectHint')}
                  >
                    {t('connectionList.connect')}
                  </button>
                {:else}
                  <span class="fp-badge green">{envLabel(config)}</span>
                {/if}
              </div>
            {/each}
          </div>
        {/if}
      </div>
    {/each}
  </div>
{/if}

<Menu open={menuOpen} x={menuX} y={menuY} onClose={() => (menuOpen = false)}>
  {#if menuConfig}
    <button
      class="fp-menu-item"
      disabled={menuBusy()}
      onclick={() => {
        const config = menuConfig;
        menuOpen = false;
        if (config) handleLiveQueryMonitor(config);
      }}
    >
      <Icon name="activity" size={13} /> {t('connectionList.liveMonitor')}
    </button>
    <div class="fp-menu-sep"></div>
    {#if menuConfig.id !== activeId}
      <button
        class="fp-menu-item"
        disabled={menuBusy()}
        onclick={() => {
          const config = menuConfig;
          menuOpen = false;
          if (config) handleActivate(config);
        }}
      >
        <Icon name="link" size={13} /> {t('connectionList.connect')}
      </button>
    {/if}
    <button
      class="fp-menu-item"
      disabled={menuBusy()}
      onclick={() => {
        const config = menuConfig;
        menuOpen = false;
        if (config) onEdit(config);
      }}
    >
      <Icon name="edit" size={13} /> {t('connectionList.editConnection')}
    </button>
  {/if}
</Menu>
