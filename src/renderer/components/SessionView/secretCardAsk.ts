// The secret card's words that come from data: what it asks for, by the
// vault kind, and the daemon's "saved, but" answer.

import { daemonErrorOf } from '@/lib/daemon-error'

/** What the card asks for, by the vault kind (`secretKind`): the headline's
 *  words and the field's placeholder. Any other kind asks for "a secret"
 *  ("Paste the value"); a Basic login for "a sign-in", whatever its kind. */
export const SECRET_KIND_ASK: Record<string, { noun: string; placeholder: string }> = {
  password: { noun: 'a password', placeholder: 'Type or paste the password' },
  server_login: { noun: 'a password', placeholder: 'Type or paste the password' },
  app_pass: { noun: 'a password', placeholder: 'Type or paste the password' },
  api_key: { noun: 'an API key', placeholder: 'Paste the API key' },
}
const SECRET_ASK = { noun: 'a secret', placeholder: 'Paste the value' }

/** "a password", "an API key", "a sign-in" or "a secret", with its placeholder. */
export function secretAsk(kind: string | null | undefined, basic: boolean): { noun: string; placeholder: string } {
  if (basic) return { noun: 'a sign-in', placeholder: SECRET_ASK.placeholder }
  return (kind && Object.hasOwn(SECRET_KIND_ASK, kind) ? SECRET_KIND_ASK[kind] : null) ?? SECRET_ASK
}

/** The vault saved the value but its card couldn't be marked set: the
 *  daemon's words, else null. It is saved: the card says so and never
 *  sends it again.
 *  - `card_not_marked`: servers on 0.47.7 and later, whatever the words.
 *  - `store` with "… is saved in the vault, but …": only a fallback for
 *    servers on 0.47.6 (rc.2 and the final), which sent the generic code
 *    with this sentence. Any other `store` refusal is an error. */
export function savedButUnmarked(e: unknown): string | null {
  const info = daemonErrorOf(e)
  if (!info) return null
  if (info.code === 'card_not_marked') return info.hint || 'Saved in the vault, but its card couldn’t be marked as set. Don’t send it again.'
  return info.code === 'store' && / is saved in the vault, but /.test(info.hint) ? info.hint : null
}
