// Who is signed in on a server right now, as far as this window knows.
//
//   - This computer's own server: '' (its owner; nobody signs in or out).
//   - The desktop app, another server: the saved login's username ('' for a
//     server saved with a key and no name).
//   - The web client: only what the SERVER said (`GET /cli/auth/whoami`) for
//     the session this page holds. After a reload a page has its session but
//     no name, and a browser may be shared. The connection gate asks before
//     it draws the app and notes the answer here; after a sign-in in the same
//     page `askSignedInAs` asks. null = not known.
//
// Kept in this window's memory only.

import { useSyncExternalStore } from 'react'
import { isWebClient } from '@/lib/is-web'
import { loadWhoami } from '@/lib/shared-whoami'
import { webSessionMark } from '@/web/session-token'
import type { ServerScope } from '@/kessel/server-scope'
import { useConnectHostStore } from '@/stores/connect-host'

type Scope = Pick<ServerScope, 'isRemote' | 'connectHost'>

/** Session token -> the name the server gave for it. */
const named = new Map<string, string>()
const listeners = new Set<() => void>()

/** The server's whoami answer for the session `token`. */
export function noteSignedInAs(token: string, whoami: unknown): void {
  const username = (whoami as { username?: unknown } | null)?.username
  const name = typeof username === 'string' ? username.trim().toLowerCase() : ''
  if (!token || !name || named.get(token) === name) return
  named.set(token, name)
  for (const fn of [...listeners]) fn()
}

/** The login on `scope`'s server now; null when it isn't known (above) or
 *  the server is no longer saved here. */
export function signedInAs(scope: Scope): string | null {
  if (!scope.isRemote) return ''
  const host = scope.connectHost()
  if (!host) return null
  return isWebClient() ? (named.get(host.token) ?? null) : (host.username ?? '').trim().toLowerCase()
}

/** The mark of the web session on `scope`'s server; null in the desktop app. */
export function sessionMarkOf(scope: Scope): string | null {
  return scope.isRemote && isWebClient() ? webSessionMark(scope.connectHost()?.token ?? '') : null
}

/** The login the server named for a web session, or null. */
export function nameOfSession(token: string): string | null {
  return named.get(token) ?? null
}

/** What changes when another session is here: a web session's mark, a saved
 *  login's name in the desktop app, always '' on this computer's server. */
export function sessionHere(scope: Scope): string {
  if (!scope.isRemote) return ''
  if (!isWebClient()) return `as:${signedInAs(scope) ?? ''}`
  return `in:${sessionMarkOf(scope) ?? signedInAs(scope) ?? ''}`
}

/** Ask the server, when a page doesn't know. Never throws: no answer leaves
 *  the login unknown. */
export async function askSignedInAs(scope: ServerScope): Promise<void> {
  const token = scope.connectHost()?.token
  if (!token || signedInAs(scope) !== null) return
  try {
    noteSignedInAs(token, await loadWhoami(scope))
  } catch (err) {
    console.debug('[signed-in-as] no answer:', err)
  }
}

function subscribe(fn: () => void): () => void {
  listeners.add(fn)
  const off = useConnectHostStore.subscribe(fn)
  return () => {
    listeners.delete(fn)
    off()
  }
}

/** Changes with the login or the session on `scope`'s server. */
export function useWhoIsHere(scope: Scope): string {
  const now = (): string => JSON.stringify([signedInAs(scope), sessionMarkOf(scope)])
  return useSyncExternalStore(subscribe, now, now)
}

export function useSessionHere(scope: Scope): string {
  const now = (): string => sessionHere(scope)
  return useSyncExternalStore(subscribe, now, now)
}

/** Tests: forget every name. */
export function resetSignedInAsForTests(): void {
  named.clear()
}
