<script lang="ts">
  import { onDestroy } from 'svelte';
  import Dialog from './ui/Dialog.svelte';
  import Icon from './Icon.svelte';
  import { environmentHint, environmentLabel, te, t } from '@/lib/i18n';
  import { ENV_COLOR, ENV_ORDER, safeHexColor } from '@/lib/env';
  import { dialectFor } from '@/lib/dialect';
  import { formatConnectionUrl, urlToConfig } from '@/lib/connectionUrl';
  import { bridge } from '@/lib/bridge';
  import type { Driver, Environment, ConnectionConfig } from '@/types';

  let {
    open,
    onOpenChange,
    initial,
    onSaved,
  }: {
    open: boolean;
    onOpenChange: (open: boolean) => void;
    initial?: ConnectionConfig | null;
    onSaved: (config: ConnectionConfig) => void | Promise<void>;
  } = $props();

  const DRIVERS: Driver[] = ['postgres', 'mysql', 'duckdb', 'mongodb', 'redis'];

  const empty: ConnectionConfig = {
    id: '',
    name: '',
    driver: 'postgres',
    host: 'localhost',
    port: 5432,
    database: 'postgres',
    user: 'postgres',
    password: '',
    ssl: false,
    env: 'local',
    envLabel: undefined,
    color: undefined,
    connectionTimeoutMillis: 5000,
    statementTimeout: 30000,
    sshEnabled: false,
    sshHost: '',
    sshPort: 22,
    sshUser: '',
    sshAuthMethod: 'password',
    sshPassword: '',
    sshPrivateKeyPath: '',
    sshPassphrase: '',
    sslMode: 'disable',
    caCertPath: '',
    clientCertPath: '',
    clientKeyPath: '',
  };

  function makeId() {
    return `conn-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`;
  }

  let form = $state<ConnectionConfig>({ ...empty });
  let mode = $state<'form' | 'url'>('form');
  let urlDraft = $state('');
  let urlError = $state<string | null>(null);
  let showPassword = $state(false);
  let testStatus = $state<'idle' | 'testing' | 'ok' | 'fail'>('idle');
  let testMessage = $state('');
  let saving = $state(false);
  let copied = $state(false);
  let copyTimer: ReturnType<typeof setTimeout> | undefined;

  const isDuckdb = $derived(form.driver === 'duckdb');
  const databaseHint = $derived(
    form.driver === 'duckdb'
      ? t('connectionDialog.duckdbDatabaseHint')
      : form.driver === 'mongodb'
        ? t('connectionDialog.mongoDatabaseHint')
        : form.driver === 'redis'
          ? t('connectionDialog.redisDatabaseHint')
          : undefined
  );
  const sslValue = $derived(
    form.ssl === 'require' ? 'require' : form.ssl === 'prefer' || form.ssl === true ? 'prefer' : 'false'
  );
  const urlPlaceholder = $derived(
    form.driver === 'mysql'
      ? t('connectionDialog.urlPlaceholderMysql')
      : form.driver === 'duckdb'
        ? t('connectionDialog.urlPlaceholderDuckdb')
        : form.driver === 'mongodb'
          ? t('connectionDialog.urlPlaceholderMongo')
          : form.driver === 'redis'
            ? t('connectionDialog.urlPlaceholderRedis')
            : t('connectionDialog.urlPlaceholderPostgres')
  );

  $effect(() => {
    if (!open) return;
    const next = initial ? { ...empty, ...initial } : { ...empty, id: makeId() };
    form = next;
    mode = 'form';
    urlDraft = formatConnectionUrl(next, false);
    urlError = null;
    showPassword = false;
    testStatus = 'idle';
    testMessage = '';
    saving = false;
    copied = false;
  });

  onDestroy(() => {
    if (copyTimer) clearTimeout(copyTimer);
  });

  function urlErrorMessage(error: { code: string }): string {
    switch (error.code) {
      case 'empty':
        return t('connectionUrl.empty');
      case 'scheme':
        return t('connectionUrl.scheme');
      default:
        return t('connectionUrl.invalid');
    }
  }

  function changeDriver(next: Driver) {
    if (next === form.driver) return;
    const prevDialect = dialectFor(form.driver);
    const nextDialect = dialectFor(next);
    const updated: ConnectionConfig = { ...form, driver: next };
    if (form.port === prevDialect.defaultPort) updated.port = nextDialect.defaultPort;
    if (next === 'duckdb') {
      updated.ssl = false;
      updated.port = 0;
      if (!updated.database || updated.database === 'postgres') updated.database = ':memory:';
    } else if (next === 'redis') {
      updated.ssl = false;
      if (!updated.database || updated.database === 'postgres' || updated.database === ':memory:') {
        updated.database = '0';
      }
    } else if (next === 'mongodb') {
      updated.ssl = false;
      if (!updated.database || updated.database === 'postgres' || updated.database === ':memory:') {
        updated.database = 'test';
      }
    } else if (form.driver === 'duckdb' && form.database === ':memory:') {
      updated.database = next === 'postgres' ? 'postgres' : '';
    }
    if (next !== 'mongodb' && next !== 'redis') updated.options = undefined;
    form = updated;
    testStatus = 'idle';
    testMessage = '';
  }

  function switchMode(next: 'form' | 'url') {
    if (next === mode) return;
    urlError = null;
    testStatus = 'idle';
    testMessage = '';
    if (next === 'url') {
      urlDraft = formatConnectionUrl(form, false);
      mode = 'url';
      return;
    }
    const parsed = urlToConfig(urlDraft, form);
    if ('error' in parsed) {
      urlError = urlErrorMessage(parsed.error);
      return;
    }
    form = parsed.config;
    mode = 'form';
  }

  function currentConfig(): ConnectionConfig | { error: string } {
    let config: ConnectionConfig;
    if (mode === 'form') {
      config = form;
    } else {
      const parsed = urlToConfig(urlDraft, form);
      if ('error' in parsed) return { error: urlErrorMessage(parsed.error) };
      config = parsed.config;
    }
    const color = safeHexColor(config.color);
    return color ? { ...config, color } : { ...config, color: undefined };
  }

  async function handleTest() {
    const config = currentConfig();
    if ('error' in config) {
      testStatus = 'fail';
      testMessage = config.error;
      return;
    }
    testStatus = 'testing';
    testMessage = '';
    try {
      const result = await bridge.connection.test(config);
      if (result.ok) {
        testStatus = 'ok';
        testMessage = result.serverVersion
          ? `${t('connectionDialog.connectionSuccessful')} · ${result.serverVersion}`
          : t('connectionDialog.connectionSuccessful');
      } else {
        testStatus = 'fail';
        testMessage = te(result.error) || t('connectionDialog.connectionFailed');
      }
    } catch (err) {
      testStatus = 'fail';
      testMessage =
        te(err instanceof Error ? err.message : null) || t('connectionDialog.connectionFailed');
    }
  }

  async function handleSave() {
    if (!form.name.trim()) return;
    const config = currentConfig();
    if ('error' in config) {
      testStatus = 'fail';
      testMessage = config.error;
      return;
    }
    saving = true;
    try {
      await onSaved(config);
    } finally {
      saving = false;
    }
  }

  async function copyUrl() {
    const url = mode === 'url' ? urlDraft : formatConnectionUrl(form, true);
    try {
      await navigator.clipboard.writeText(url);
      copied = true;
      if (copyTimer) clearTimeout(copyTimer);
      copyTimer = setTimeout(() => (copied = false), 1500);
    } catch {
      copied = false;
    }
  }
</script>

<Dialog
  {open}
  onClose={() => onOpenChange(false)}
  title={initial ? t('connectionDialog.editTitle') : t('connectionDialog.newTitle')}
  description={initial
    ? t('connectionDialog.editDescription')
    : t('connectionDialog.newDescription')}
  width={580}
>
  <div style="display:flex;flex-direction:column;gap:12px">
    <div class="fp-field">
      <label for="conn-name">{t('connectionDialog.name')}</label>
      <input
        id="conn-name"
        class="fp-input"
        placeholder={t('connectionDialog.namePlaceholder')}
        bind:value={form.name}
      />
    </div>

    <div style="display:flex;gap:12px;align-items:flex-end">
      <div class="fp-field" style="flex:1">
        <label for="conn-driver">{t('connectionDialog.driver')}</label>
        <select
          id="conn-driver"
          class="fp-select"
          value={form.driver}
          onchange={(event) => changeDriver(event.currentTarget.value as Driver)}
        >
          {#each DRIVERS as driver (driver)}
            <option value={driver}>{dialectFor(driver).label}</option>
          {/each}
        </select>
      </div>
      <div class="fp-field" style="flex:1">
        <label for="conn-env">{t('connectionDialog.environment')}</label>
        <select
          id="conn-env"
          class="fp-select"
          value={form.env}
          onchange={(event) => {
            const env = event.currentTarget.value as Environment;
            form = { ...form, env };
          }}
        >
          {#each ENV_ORDER as env (env)}
            <option value={env}>{environmentLabel(env)}</option>
          {/each}
        </select>
      </div>
      <span
        class="fp-badge"
        style={`margin-bottom:7px;color:${ENV_COLOR[form.env]};border-color:${ENV_COLOR[form.env]}`}
      >
        <span
          class="fp-dot"
          style={`background:${ENV_COLOR[form.env]};margin-right:6px`}
        ></span>
        {environmentHint(form.env)}
      </span>
    </div>

    {#if form.env === 'custom'}
      <div style="display:flex;gap:12px">
        <div class="fp-field" style="flex:1">
          <label for="conn-custom-label">{t('connectionDialog.customLabel')}</label>
          <input
            id="conn-custom-label"
            class="fp-input"
            placeholder={t('connectionDialog.customLabelPlaceholder')}
            bind:value={form.envLabel}
          />
        </div>
        <div class="fp-field" style="width:120px">
          <label for="conn-color">{t('connectionDialog.color')}</label>
          <input
            id="conn-color"
            type="color"
            value={safeHexColor(form.color) ?? '#7c8aa0'}
            oninput={(event) => (form.color = event.currentTarget.value)}
            style="height:30px;padding:2px;cursor:pointer"
          />
        </div>
      </div>
    {/if}

    <div class="fp-tabnav">
      <button
        type="button"
        data-active={mode === 'form'}
        onclick={() => switchMode('form')}
      >
        {t('connectionDialog.formTab')}
      </button>
      <button
        type="button"
        data-active={mode === 'url'}
        onclick={() => switchMode('url')}
      >
        {t('connectionDialog.urlTab')}
      </button>
    </div>

    {#if mode === 'form'}
      <div style="display:flex;flex-direction:column;gap:12px">
        {#if !isDuckdb}
          <div style="display:flex;gap:12px">
            <div class="fp-field" style="flex:2">
              <label for="conn-host">{t('connectionDialog.host')}</label>
              <input id="conn-host" class="fp-input" bind:value={form.host} />
            </div>
            <div class="fp-field" style="width:110px">
              <label for="conn-port">{t('connectionDialog.port')}</label>
              <input
                id="conn-port"
                class="fp-input"
                type="number"
                value={form.port}
                oninput={(event) => (form.port = parseInt(event.currentTarget.value, 10) || 0)}
              />
            </div>
          </div>
        {/if}

        <div class="fp-field">
          <label for="conn-database">{t('connectionDialog.database')}</label>
          <input
            id="conn-database"
            class="fp-input"
            bind:value={form.database}
            placeholder={databaseHint}
            spellcheck="false"
          />
          {#if databaseHint}
            <span class="fp-sublabel">{databaseHint}</span>
          {/if}
        </div>

        {#if !isDuckdb}
          <div style="display:flex;gap:12px">
            <div class="fp-field" style="flex:1">
              <label for="conn-user">{t('connectionDialog.user')}</label>
              <input id="conn-user" class="fp-input" bind:value={form.user} />
            </div>
            <div class="fp-field" style="flex:1">
              <label for="conn-password">{t('connectionDialog.password')}</label>
              <div style="display:flex;gap:4px">
                <input
                  id="conn-password"
                  class="fp-input"
                  type={showPassword ? 'text' : 'password'}
                  bind:value={form.password}
                  autocomplete="off"
                />
                <button
                  type="button"
                  class="fp-icon-btn"
                  aria-label={showPassword
                    ? t('connectionDialog.hidePassword')
                    : t('connectionDialog.showPassword')}
                  title={showPassword
                    ? t('connectionDialog.hidePassword')
                    : t('connectionDialog.showPassword')}
                  onclick={() => (showPassword = !showPassword)}
                >
                  <Icon name={showPassword ? 'eye-off' : 'eye'} size={14} />
                </button>
              </div>
            </div>
          </div>

          <div style="display:flex;gap:12px">
            <div class="fp-field" style="flex:1">
              <label for="conn-ssl">{t('connectionDialog.ssl')}</label>
              <select
                id="conn-ssl"
                class="fp-select"
                value={sslValue}
                onchange={(event) => {
                  const value = event.currentTarget.value;
                  form.ssl = value === 'require' ? 'require' : value === 'prefer' ? 'prefer' : false;
                }}
              >
                <option value="false">{t('connectionDialog.sslDisabled')}</option>
                <option value="prefer">{t('connectionDialog.sslPrefer')}</option>
                <option value="require">{t('connectionDialog.sslRequire')}</option>
              </select>
            </div>
            <div class="fp-field" style="flex:1">
              <label for="conn-timeout">{t('connectionDialog.timeout')}</label>
              <input
                id="conn-timeout"
                class="fp-input"
                type="number"
                value={form.connectionTimeoutMillis ?? 5000}
                oninput={(event) =>
                  (form.connectionTimeoutMillis = parseInt(event.currentTarget.value, 10) || 5000)}
              />
            </div>
          </div>

          <label class="fp-conn-sec" title="SSH">
            <input type="checkbox" bind:checked={form.sshEnabled} />
            <span>SSH</span>
          </label>
          {#if form.sshEnabled}
            <div style="display:grid;grid-template-columns:1fr 1fr;gap:10px">
              <label class="fp-field">
                <span>{t('connectionDialog.host')}</span>
                <input class="fp-input" bind:value={form.sshHost} />
              </label>
              <label class="fp-field">
                <span>{t('connectionDialog.port')}</span>
                <input class="fp-input" type="number" bind:value={form.sshPort} />
              </label>
              <label class="fp-field">
                <span>{t('connectionDialog.user')}</span>
                <input class="fp-input" bind:value={form.sshUser} />
              </label>
              <label class="fp-field">
                <span>{t('common.type')}</span>
                <select class="fp-select" bind:value={form.sshAuthMethod}>
                  <option value="password">{t('connectionDialog.password')}</option>
                  <option value="key">KEY</option>
                </select>
              </label>
              <label class="fp-field">
                <span>{t('connectionDialog.password')}</span>
                <input class="fp-input" type="password" bind:value={form.sshPassword} />
              </label>
              <label class="fp-field">
                <span>KEY</span>
                <input class="fp-input" bind:value={form.sshPrivateKeyPath} />
              </label>
              <label class="fp-field">
                <span>KEY</span>
                <input class="fp-input" type="password" bind:value={form.sshPassphrase} />
              </label>
            </div>
          {/if}

          <div style="display:grid;grid-template-columns:1fr 1fr;gap:10px">
            <label class="fp-field">
              <span>TLS</span>
              <select class="fp-select" bind:value={form.sslMode}>
                <option value="disable">{t('connectionDialog.sslDisabled')}</option>
                <option value="require">{t('connectionDialog.sslRequire')}</option>
                <option value="verify-ca">CA</option>
                <option value="verify-full">mTLS</option>
              </select>
            </label>
            <label class="fp-field">
              <span>CA</span>
              <input class="fp-input" bind:value={form.caCertPath} />
            </label>
            <label class="fp-field">
              <span>mTLS</span>
              <input class="fp-input" bind:value={form.clientCertPath} />
            </label>
            <label class="fp-field">
              <span>mTLS</span>
              <input class="fp-input" type="password" bind:value={form.clientKeyPath} />
            </label>
          </div>
        {:else}
          <div class="fp-field" style="width:180px">
            <label for="conn-timeout-duckdb">{t('connectionDialog.timeout')}</label>
            <input
              id="conn-timeout-duckdb"
              class="fp-input"
              type="number"
              value={form.connectionTimeoutMillis ?? 5000}
              oninput={(event) =>
                (form.connectionTimeoutMillis = parseInt(event.currentTarget.value, 10) || 5000)}
            />
          </div>
        {/if}
      </div>
    {:else}
      <div style="display:flex;flex-direction:column;gap:8px">
        <div class="fp-field">
          <label for="conn-url">{t('connectionDialog.urlLabel')}</label>
          <textarea
            id="conn-url"
            class="fp-textarea"
            rows="3"
            placeholder={urlPlaceholder}
            style="font-family:var(--font-mono,monospace);font-size:12px"
            bind:value={urlDraft}
            oninput={() => (urlError = null)}
            spellcheck="false"
          ></textarea>
        </div>
        <div style="display:flex;justify-content:flex-end">
          <button type="button" class="fp-btn ghost xs" onclick={copyUrl}>
            <Icon name={copied ? 'check' : 'copy'} size={12} />
            {copied ? t('common.copied') : t('connectionDialog.copyUrl')}
          </button>
        </div>
        {#if urlError}
          <div class="fp-callout red">{urlError}</div>
        {:else}
          <span class="fp-sublabel">{t('connectionDialog.urlHint')}</span>
        {/if}
      </div>
    {/if}

    {#if testStatus !== 'idle'}
      <div
        class="fp-callout"
        class:green={testStatus === 'ok'}
        class:red={testStatus === 'fail'}
      >
        {#if testStatus === 'testing'}
          <span class="fp-spinner" style="width:11px;height:11px;margin-right:6px"></span>
          {t('connectionDialog.testingCallout')}
        {:else}
          {testMessage}
        {/if}
      </div>
    {/if}
  </div>

  {#snippet footer()}
    <button
      type="button"
      class="fp-btn soft"
      style="margin-right:auto"
      onclick={handleTest}
      disabled={testStatus === 'testing'}
    >
      {testStatus === 'testing'
        ? t('connectionDialog.testingButton')
        : t('connectionDialog.testConnection')}
    </button>
    <button type="button" class="fp-btn ghost" onclick={() => onOpenChange(false)}>
      {t('common.cancel')}
    </button>
    <button
      type="button"
      class="fp-btn solid"
      onclick={handleSave}
      disabled={saving || !form.name.trim()}
    >
      {initial ? t('common.saveChanges') : t('connectionDialog.saveAndConnect')}
    </button>
  {/snippet}
</Dialog>
