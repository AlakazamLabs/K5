// A mark of a saved server's key in the desktop app, for what is kept on this
// computer: it says that two things were written with one key, after a restart
// too, and nothing else. SHA-256 under a prefix of its own for each store, so
// what one store keeps can't be matched with what another does. Nobody signs
// in without a key, so there is no mark of an empty one. (In a browser a
// session has a random mark: web/session-token.ts.)

import { sha256Bytes } from '@/lib/sha256'

export type MarkedStore = 'message-boxes' | 'waiting-posts'

const marks = new Map<string, string>()

/** `name`: the one saved with the key, '' for none. */
export function keyMark(store: MarkedStore, name: string, key: string): string | null {
  if (!key) return null
  const of = JSON.stringify([`k5.${store}.v1`, name.trim().toLowerCase(), key])
  let mark = marks.get(of)
  // Asked for at every draw; only the few in use are held.
  if (mark === undefined && marks.size >= 32) marks.clear()
  if (mark === undefined) marks.set(of, (mark = sha256Bytes(new TextEncoder().encode(of)).slice(0, 32)))
  return mark
}
