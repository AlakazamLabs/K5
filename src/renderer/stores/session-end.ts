// A server's session ended for the person it was (a sign-out, an expiry,
// another person's login; a silent sign-in of the same person keeps
// everything): what this window kept for that login goes. That server's
// Home rooms (saving nothing), its activity, what this window asked it to
// mark read, its Grok Bots and an open chat with one; and for the window's
// own server, its activity and unread (the rows' rings, the bar, the
// badges and the edge read them).
//
// When a login stands again, what it needs is read once more for it. A socket that
// reconnected, or a summary that was asked for, before this ran says
// nothing new afterwards, so the rings and badges would stay empty until
// the next reconnect.
//
// Booted from the app (boot-app-stores.ts), not at import: the modules that
// import these stores (the top bar, the sidebar) don't take the listener
// along.

import { hostPool } from '@/lib/host-pool-instance'
import { savedHostForKey } from '@/lib/host-key'
import { activeHomeHostKey } from '@/lib/home-address'
import { useConnectHostStore } from '@/stores/connect-host'
import { homeRooms } from '@/stores/home-rooms'
import { refreshActivity, resetActivity } from '@/stores/activity'
import { clearWindowSessionFacts, forgetOtherServerRead, readWindowSessionFacts } from '@/stores/unread'
import { useGrokBotsStore } from '@/stores/grokbots'

/** A login this window may read with now: a token, not a temporary
 *  password's (restricted), and not one the pool knows is signed out,
 *  kicked or must change its password. A sign-out from another window, a
 *  kick or a temporary password leaves the token in memory, but nothing of
 *  it may be read again. */
function usableLogin(hostKey: string): boolean {
  const c = useConnectHostStore.getState()
  const saved = savedHostForKey(c.hosts, hostKey)
  if (!saved || saved.token.length === 0 || c.restrictedHosts.includes(saved.id)) return false
  const auth = hostPool.entry(hostKey)?.auth
  const ended = auth === 'signin-required' || auth === 'kicked' || auth === 'rotate-required'
  // The pool's word counts only for the token it saw: a token since (a
  // sign-in again, a new password) is a login of its own.
  return !(ended && hostPool.authIsForLogin(hostKey))
}
const isWindowServer = (hostKey: string): boolean => hostKey === activeHomeHostKey(useConnectHostStore.getState().activeHost)

/** Session changes heard per server: a read-again waits only for a newer
 *  one (which schedules its own), never for a token renewed silently. */
const changes = new Map<string, number>()

function sessionEnded(hostKey: string): void {
  const change = (changes.get(hostKey) ?? 0) + 1
  changes.set(hostKey, change)
  void homeRooms.onSessionEnded(hostKey)
  resetActivity({ id: `host:${hostKey}` })
  forgetOtherServerRead(hostKey)
  useGrokBotsStore.getState().forgetHost(hostKey)
  if (isWindowServer(hostKey)) clearWindowSessionFacts()
  // Nobody usable signed in after it: nothing to read, nothing sent. (A
  // later sign-in, a new password or a token renewed by hand is a session
  // change of its own, and reads again then.)
  if (!usableLogin(hostKey)) return
  // After the change's other listeners (a reset of its own, a socket's),
  // and only if the login is still usable then.
  setTimeout(() => {
    if (changes.get(hostKey) !== change || !usableLogin(hostKey)) return
    if (isWindowServer(hostKey)) {
      readWindowSessionFacts()
    } else {
      // Its Home rows read the pool's summary; an open room, its feed.
      void hostPool.check(hostKey)
      refreshActivity({ id: `host:${hostKey}` })
    }
  }, 0)
}

let booted = false

/** Listen for ended sessions, once per window. */
export function bootSessionEnd(): void {
  if (booted) return
  booted = true
  hostPool.onSessionChange(sessionEnded)
}
