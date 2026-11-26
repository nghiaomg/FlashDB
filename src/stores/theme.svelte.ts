import { bridge } from '@/lib/bridge';
import { store } from '@/lib/store';

export type ThemeMode = 'light' | 'dark';

const LIGHT_BG = '#ffffff';
const DARK_BG = '#0f1115';

export const themeState = $state<{ mode: ThemeMode; loaded: boolean }>({
  mode: 'light',
  loaded: false,
});

function applyTheme(mode: ThemeMode): void {
  document.documentElement.classList.toggle('dark', mode === 'dark');
  document.documentElement.classList.toggle('light', mode === 'light');
}

export async function initTheme(): Promise<void> {
  const initial = await bridge.window.getInitialTheme();
  const mode: ThemeMode = initial === 'dark' ? 'dark' : 'light';
  themeState.mode = mode;
  applyTheme(mode);
  themeState.loaded = true;
}

export async function setTheme(next: ThemeMode): Promise<void> {
  themeState.mode = next;
  applyTheme(next);
  await store.setTheme(next);
  try {
    await bridge.window.setBackground(next === 'dark' ? DARK_BG : LIGHT_BG);
  } catch {
    // Browser fallback has no native window background to sync.
  }
}

export function toggleTheme(): Promise<void> {
  return setTheme(themeState.mode === 'dark' ? 'light' : 'dark');
}
