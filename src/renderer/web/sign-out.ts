// "Sign out" in the hosted web client (the last item of the profile panel's
// list): what it asks about first, and what it clears once the server has
// ended the session.
//
// - Asked about first: a running call, and text typed and not sent. In this
//   page's memory (Zen and the agent's Thread, Home chat, project chat, a
//   ticket's box and its waiting files) any server's is lost by the reload;
//   in this browser's storage (a terminal's box) only the server signed out
//   of is cleared, so only its own counts.
// - Cleared after "ended": that server's `k2:composer:draft` keys and
//   nothing else. Saved drafts (the stash) and unsaved document edits stay.

import { hostScopedKey } from '@/lib/host-scoped-storage'
import { unsentComposerDrafts } from '@/lib/composer-drafts'
import { zenComposeDraftsWithText } from '@/lib/zen/zen-compose-drafts'

const DRAFT_KEY = 'k2:composer:draft:'

/** This server's terminal drafts' keys in `storage`. */
function serverDraftKeys(hostKey: string, storage: Storage): string[] {
  const prefix = hostScopedKey(hostKey, DRAFT_KEY)
  const keys: string[] = []
  for (let i = 0; i < storage.length; i++) {
    const key = storage.key(i)
    if (key !== null && key.startsWith(prefix)) keys.push(key)
  }
  return keys
}

/** A stored draft with something in it (text, or files waiting). */
function holds(value: string | null): boolean {
  const v = (value ?? '').trim()
  return v.length > 0 && v !== '[]'
}

export interface SignOutStakes {
  call: boolean
  /** Places with text not sent. */
  unsent: number
}

/** What would be lost by signing out of the server `hostKey` now. The call
 *  store is read only here, when asked: loading it starts the voice side. */
export async function signOutStakes(hostKey: string, storage: Storage | undefined = typeof localStorage !== 'undefined' ? localStorage : undefined): Promise<SignOutStakes> {
  let stored = 0
  try {
    if (storage) for (const key of serverDraftKeys(hostKey, storage)) if (holds(storage.getItem(key))) stored += 1
  } catch {
    /* storage off: nothing stored to lose */
  }
  const { voice } = await import('@/stores/voice')
  return { call: voice.store.getState().call !== null, unsent: unsentComposerDrafts() + zenComposeDraftsWithText() + stored }
}

/** After "ended": forget the server's terminal drafts, nothing else. */
export function clearServerComposerDrafts(hostKey: string, storage: Storage | undefined = typeof localStorage !== 'undefined' ? localStorage : undefined): void {
  if (!storage) return
  try {
    for (const key of serverDraftKeys(hostKey, storage)) storage.removeItem(key)
  } catch {
    /* storage off */
  }
}

/** Loading the page anew after "ended" (a seam for tests). */
export const signOutPage = {
  reload: (): void => window.location.reload(),
}
