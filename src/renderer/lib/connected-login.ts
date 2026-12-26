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
