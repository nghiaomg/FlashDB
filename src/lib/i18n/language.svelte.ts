import type { Language } from '@/types';
import { store } from '@/lib/store';

export const languageState = $state<{ current: Language }>({ current: 'en' });

export function getLanguage(): Language {
  return languageState.current;
}

export function applyLanguage(next: Language): void {
  languageState.current = next === 'vi' ? 'vi' : 'en';
  if (typeof document !== 'undefined') {
    document.documentElement.lang = next;
  }
}

export async function initLanguage(): Promise<void> {
  let saved: Language = 'en';
  try {
    saved = await store.getLanguage();
  } catch {
    saved = 'en';
  }
  applyLanguage(saved);
}

export async function setLanguage(next: Language): Promise<void> {
  applyLanguage(next);
  try {
    await store.setLanguage(next);
  } catch {
    // Persistence is best-effort; the live preference still applies.
  }
}
