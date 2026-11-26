import { store } from '@/lib/store';
import type { Snippet } from '@/types';

export const snippetsState = $state<{ items: Snippet[]; loading: boolean }>({
  items: [],
  loading: true,
});

export async function loadSnippets(): Promise<void> {
  snippetsState.loading = true;
  const list = (await store.getSnippets()) ?? [];
  snippetsState.items = list;
  snippetsState.loading = false;
}

export async function saveSnippet(snippet: Snippet): Promise<Snippet> {
  const next = await store.upsertSnippet(snippet);
  snippetsState.items = next;
  return snippet;
}

export async function deleteSnippet(id: string): Promise<void> {
  const next = await store.deleteSnippet(id);
  snippetsState.items = next;
}
