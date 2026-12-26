// Is there a login for the window's own server right now? This computer
// always has one; a server needs a non-empty token that isn't a temporary
// password's restricted session. What that server's stores still hold
// (agents, activity, cards waiting) after its session ended was read by the
// login that ended: nothing counts it for needs-you until a login is back.

import type { ActiveHost } from '@/stores/connect-host'

export function connectedLoginHeld(c: { activeHost: ActiveHost; restrictedHosts?: readonly string[] }): boolean {
  const a = c.activeHost
  return a === 'local' || (a.token.length > 0 && !(c.restrictedHosts ?? []).includes(a.id))
}
