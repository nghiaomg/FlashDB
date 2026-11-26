import { en } from './en';
import { vi } from './vi';
import { languageState, setLanguage, initLanguage } from './language.svelte';
import type { Environment, Language, Snippet } from '@/types';

export { getLanguage, languageState, setLanguage, initLanguage } from './language.svelte';

const catalogs = { en, vi } as const;

type Vars = Record<string, string | number>;

function lookup(catalog: unknown, key: string): unknown {
  let node = catalog;
  for (const part of key.split('.')) {
    if (node === null || typeof node !== 'object') return undefined;
    node = (node as Record<string, unknown>)[part];
  }
  return node;
}

function fallbackFromEnglish(key: string): unknown {
  return lookup(en, key);
}

function interpolate(template: string, vars?: Vars): string {
  if (!vars) return template;
  return template.replace(/\{(\w+)\}/g, (match, name: string) =>
    name in vars ? String(vars[name]) : match
  );
}

export function t(key: string, vars?: Vars): string {
  const current = lookup(catalogs[languageState.current], key);
  const value = typeof current === 'string' ? current : fallbackFromEnglish(key);
  if (typeof value !== 'string') {
    if (import.meta.env.DEV) console.warn(`[i18n] missing key: ${key}`);
    return key;
  }
  return interpolate(value, vars);
}

export function tp(key: string, count: number, vars?: Vars): string {
  const plural = new Intl.PluralRules(languageState.current).select(count);
  const branch = plural === 'one' ? 'one' : 'other';
  const current = lookup(catalogs[languageState.current], `${key}.${branch}`);
  const value =
    typeof current === 'string' ? current : fallbackFromEnglish(`${key}.${branch}`);
  if (typeof value !== 'string') {
    if (import.meta.env.DEV) console.warn(`[i18n] missing plural key: ${key}`);
    return key;
  }
  return interpolate(value, { ...vars, count });
}

/** Maps canonical backend sentences onto catalog keys; real DB errors pass through. */
export function te(message: string | null | undefined): string {
  if (!message) return '';
  switch (message) {
    case 'Database layer is only available in the desktop app.':
      return t('messages.desktopOnly');
    case 'No active connection. Connect first.':
      return t('messages.noActiveConnection');
    case 'Connection profile not found':
      return t('messages.profileNotFound');
    case 'Connection failed':
      return t('messages.connectionFailed');
    default:
      return message;
  }
}

const folderKeys = [
  'schema',
  'monitor',
  'debug',
  'migration',
  'data',
  'general',
] as const;

export type SnippetFolder = (typeof folderKeys)[number];

export function folderLabel(folder: string): string {
  const key = (folderKeys as readonly string[]).includes(folder) ? folder : 'general';
  return t(`snippets.folders.${key}`);
}

type StarterId =
  | 'snip-default-tables-size'
  | 'snip-default-active-queries'
  | 'snip-default-kill'
  | 'snip-default-explain'
  | 'snip-default-locks';

const starterMeta: Record<StarterId, { key: string; comments: string[] }> = {
  'snip-default-tables-size': { key: 'tablesSize', comments: ['comment'] },
  'snip-default-active-queries': { key: 'activeQueries', comments: ['comment'] },
  'snip-default-kill': { key: 'killQuery', comments: ['comment1', 'comment2'] },
  'snip-default-explain': { key: 'explainAnalyze', comments: ['comment'] },
  'snip-default-locks': { key: 'activeLocks', comments: ['comment'] },
};

function englishStarter(key: string, field: string): string | undefined {
  const node = lookup(en.snippets.starters, key);
  if (!node || typeof node !== 'object') return undefined;
  const value = (node as Record<string, unknown>)[field];
  return typeof value === 'string' ? value : undefined;
}

/** Translates a built-in starter's prose while leaving its SQL untouched. */
export function localizeSnippet(snippet: Snippet): Snippet {
  const meta = starterMeta[snippet.id as StarterId];
  if (!meta) return snippet;
  const base = `snippets.starters.${meta.key}`;
  let sql = snippet.sql;
  for (const field of meta.comments) {
    const source = englishStarter(meta.key, field);
    if (!source) continue;
    sql = sql.split(`-- ${source}`).join(`-- ${t(`${base}.${field}`)}`);
  }
  return {
    ...snippet,
    name: t(`${base}.name`),
    description: t(`${base}.description`),
    sql,
  };
}

export function localeForLanguage(language: Language = languageState.current): string {
  return language === 'vi' ? 'vi-VN' : 'en-US';
}

const environmentKeys = ['prod', 'staging', 'dev', 'local', 'custom'] as const;

export function environmentLabel(env: Environment): string {
  const key = (environmentKeys as readonly string[]).includes(env) ? env : 'custom';
  return t(`env.${key}`);
}

export function environmentHint(env: Environment): string {
  const key = (environmentKeys as readonly string[]).includes(env) ? env : 'custom';
  return t(`envHints.${key}`);
}
