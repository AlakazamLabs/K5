// Is there a login for the window's own server right now? This computer
// always has one; a server needs a non-empty token that isn't a temporary
// password's restricted session. What that server's stores still hold
// (agents, activity, cards waiting) after its session ended was read by the
// login that ended: nothing counts it for needs-you until a login is back.

import type { ActiveHost } from '@/stores/connect-host'
import { tokenFingerprint } from '@/lib/token-fingerprint'

export function connectedLoginHeld(c: { activeHost: ActiveHost; restrictedHosts?: readonly string[] }): boolean {
  const a = c.activeHost
  return a === 'local' || (a.token.length > 0 && !(c.restrictedHosts ?? []).includes(a.id))
}

/** Whose login that is, or null while there is none: the server and the name
 *  signed in with (a login saved before names: its token's fingerprint). A token refreshed
 *  for the same person is the same login. What a view remembers of who needs
 *  you belongs to one of these, and ends with it. */
export function connectedLogin(c: { activeHost: ActiveHost; restrictedHosts?: readonly string[] }): string | null {
  if (!connectedLoginHeld(c)) return null
  const a = c.activeHost
  return a === 'local' ? 'local' : `${a.id}\n${a.hostname}:${a.port}\n${a.username ? `name ${a.username}` : `token ${tokenFingerprint(a.token)}`}`
}

/** Sessions this page held before it knew their name: as `connectedLogin`
 *  told them then -> as it tells them now. This window's memory only. */
const namedLate = new Map<string, string>()

/** The server said whose session `token` is, and the entry had no name. */
export function noteNamedLate(token: string, name: string): void {
  namedLate.set(`token ${tokenFingerprint(token)}`, `name ${name}`)
}

/** Two readings of `connectedLogin`, one of them kept from before: the same
 *  login? The name learned for the very same token makes nobody another.
 *  `anyCase`: a name typed with a capital is the same name. */
export function sameLogin(a: string | null, b: string | null, anyCase = false): boolean {
  const now = (login: string | null): string | null => {
    if (login === null) return null
    let read = login
    for (const [before, name] of namedLate) read = read.replaceAll(before, name)
    return anyCase ? read.toLowerCase() : read
  }
  return a === b || now(a) === now(b)
}
