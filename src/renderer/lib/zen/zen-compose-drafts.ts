// prd-zen-mode-v1 Z42 and prd-zen-gardens-v1 G28, G60 — the message-box
// drafts of Zen conversations (this window only, by whose they are), and the
// door the bridge
// verb `compose.draft(address, text)` uses to fill one.
//
// A draft set while the conversation is on screen shows at once (the box
// subscribes); one set before it mounts is read when it does. Setting a
// draft never sends anything.

import { scopeForHost, type ServerScope } from '@/kessel/server-scope'
import { boxDrafts } from '@/lib/composer-drafts'
import { parseHomeAddress } from '@/lib/home-address'
import { keyByNow, together, typedKey } from '@/lib/unsent-words'

const drafts = boxDrafts<string>(together)
const listeners = new Map<string, Set<(text: string) => void>>()
/** The server of a conversation; null: not an address of one. */
export const zenComposeScope = (address: string): ServerScope | null => {
  const host = parseHomeAddress(address)?.host
  return host ? scopeForHost(host) : null
}
/** Where its words are kept: whose they are there. */
export const zenComposeKey = (address: string): string => {
  const scope = zenComposeScope(address)
  return scope ? typedKey(scope, address) : address
}

/** The draft for `address` ('' when none). */
export function zenComposeDraft(address: string): string {
  return drafts.get(zenComposeKey(address)) ?? ''
}

/** The box's own typing, under the key it was drawn with: remember, tell
 *  nobody. A box that is gone by now writes to its own person's. */
export const keepZenComposeDraftAt = (key: string, text: string): void => drafts.set(keyByNow(key), text)

/** A refused send's words go back, never over words typed since. */
export function restoreZenComposeDraft(key: string, text: string): void {
  if (!drafts.get(keyByNow(key))) keepZenComposeDraftAt(key, text)
}

export const keepZenComposeDraft = (address: string, text: string): void => keepZenComposeDraftAt(zenComposeKey(address), text)

/** `compose.draft`: set the box's text from outside, and show it now. */
export function draftZenCompose(address: string, text: string): void {
  keepZenComposeDraft(address, text)
  for (const fn of [...(listeners.get(address) ?? [])]) fn(text)
}

/** The box listens for drafts set from outside. Returns the unsubscribe. */
export function onZenComposeDraft(address: string, fn: (text: string) => void): () => void {
  let set = listeners.get(address)
  if (!set) {
    set = new Set()
    listeners.set(address, set)
  }
  set.add(fn)
  return () => {
    const s = listeners.get(address)
    s?.delete(fn)
    if (s && s.size === 0) listeners.delete(address)
  }
}

/** Tests only. */
export function __resetZenComposeDraftsForTests(): void {
  drafts.reset()
  listeners.clear()
}
