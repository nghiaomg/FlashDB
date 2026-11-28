<script lang="ts">
  import { onMount } from 'svelte';
  import Icon from './Icon.svelte';
  import Tip from './ui/Tip.svelte';
  import { bridge } from '@/lib/bridge';
  import { envColor, envLabel } from '@/lib/env';
  import { languageState, setLanguage, t } from '@/lib/i18n';
  import type { ConnectionConfig } from '@/types';
  import { APP_VERSION } from '@/version';

  let {
    activeConnection,
    onNewConnection,
    onDisconnect,
    onToggleSnippets,
    snippetsVisible,
    theme,
    onToggleTheme,
  }: {
    activeConnection: ConnectionConfig | null;
    onNewConnection: () => void;
    onDisconnect: () => void;
    onToggleSnippets: () => void;
    snippetsVisible: boolean;
    theme: 'light' | 'dark';
    onToggleTheme: () => void;
  } = $props();

  let maximized = $state(false);

  onMount(async () => {
    try {
      maximized = await bridge.window.isMaximized();
    } catch {
      maximized = false;
    }
  });

  async function toggleMaximize() {
    maximized = await bridge.window.maximize();
  }

</script>

<style>
  .fp-titlebar-conn {
    flex: 0 1 auto;
    min-width: 120px;
  }

  .fp-titlebar-conn .fp-conn-name {
    flex: 0 1 auto;
    min-width: 72px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .fp-titlebar-actions {
    flex-shrink: 0;
  }

  @media (max-width: 1100px) {
    .fp-titlebar-brand .fp-version {
      display: none;
    }

    .fp-titlebar-conn > span:not(.fp-dot):not(.fp-conn-name) {
      display: none;
    }

    .fp-titlebar-conn {
      min-width: 96px;
    }
  }
</style>

<div class="fp-titlebar" data-tauri-drag-region>
  <div class="fp-titlebar-brand" data-tauri-drag-region>
    <Icon name="zap" size={14} color="var(--accent-9)" />
    <span>FlashDB</span>
    <span class="fp-version">{t('common.version', { version: APP_VERSION })}</span>
  </div>

  {#if activeConnection}
    <div class="fp-titlebar-conn">
      <span class="fp-dot" style={`background:${envColor(activeConnection)}`}></span>
      <span class="fp-dot" style="background:var(--green-9)"></span>
      <span class="fp-conn-name">{activeConnection.name}</span>
      <span>· {activeConnection.driver === 'duckdb' ? activeConnection.database : `${activeConnection.host}:${activeConnection.port}/${activeConnection.database}`}</span>
      <span>· {envLabel(activeConnection)}</span>
    </div>
  {/if}

  <div class="fp-titlebar-actions">
    <div class="fp-language-switch" role="group" aria-label={t('language.label')} title={t('language.switchTo')}>
      <button
        type="button"
        data-active={languageState.current === 'en'}
        title={t('language.english')}
        onclick={() => setLanguage('en')}
      >
        EN
      </button>
      <button
        type="button"
        data-active={languageState.current === 'vi'}
        title={t('language.vietnamese')}
        onclick={() => setLanguage('vi')}
      >
        VI
      </button>
    </div>

    <Tip text={theme === 'dark' ? t('titlebar.switchToLight') : t('titlebar.switchToDark')}>
      <button
        class="fp-icon-btn"
        onclick={onToggleTheme}
        aria-label={t('titlebar.toggleTheme')}
      >
        <Icon name={theme === 'dark' ? 'sun' : 'moon'} size={14} />
      </button>
    </Tip>

    <button
      class="fp-btn sm"
      class:soft={snippetsVisible}
      class:ghost={!snippetsVisible}
      onclick={onToggleSnippets}
      aria-label={t('titlebar.toggleSnippets')}
    >
      <Icon name="bookmark" size={13} /> {t('titlebar.snippets')}
    </button>

    <button class="fp-btn sm soft" onclick={onNewConnection}>
      <Icon name="plus" size={13} /> {t('titlebar.newConnection')}
    </button>

    {#if activeConnection}
      <button
        class="fp-btn sm"
        class:danger={activeConnection.env === 'prod'}
        class:ghost={activeConnection.env !== 'prod'}
        onclick={onDisconnect}
      >
        <Icon name="logout" size={13} /> {t('titlebar.disconnect')}
      </button>
    {/if}

    <div class="fp-window-controls">
      <Tip text={t('titlebar.minimize')}>
        <button
          class="fp-window-btn"
          onclick={() => bridge.window.minimize()}
          aria-label={t('titlebar.minimize')}
        >
          <Icon name="minus" size={12} />
        </button>
      </Tip>
      <Tip text={maximized ? t('titlebar.restore') : t('titlebar.maximize')}>
        <button
          class="fp-window-btn"
          onclick={toggleMaximize}
          aria-label={t('titlebar.maximize')}
        >
          {#if maximized}
            <Icon name="restore" size={11} />
          {:else}
            <Icon name="square" size={11} />
          {/if}
        </button>
      </Tip>
      <Tip text={t('titlebar.close')}>
        <button
          class="fp-window-btn fp-window-btn-close"
          onclick={() => bridge.window.close()}
          aria-label={t('titlebar.close')}
        >
          <Icon name="x" size={12} />
        </button>
      </Tip>
    </div>
  </div>
</div>
