// A server's `/boot-status` features, read again after a switch here changed
// what it lists: a window reads them when it connects, so a page about that
// switch would go on showing what was true then. What a row draws from
// `scope.serverSupports` follows once it holds [`useServerFeatures`].

import { create } from 'zustand'
import { isPartialBootView, type BootStatusLike } from '@/lib/boot-status-view'
import { hostBootStatus } from '@/lib/host-ops'
import { knownServerVersion, noteServerVersion, type ServerScope } from '@/kessel/server-scope'
import { useConnectHostStore } from '@/stores/connect-host'

const useReread = create<{ nonce: number }>(() => ({ nonce: 0 }))

/** Re-read `scope`'s server's `/boot-status` and note its `features`. Never
 *  throws (a failed read keeps what was known). */
export async function rereadServerFeatures(scope: ServerScope): Promise<void> {
  try {
    // Which server this is, before anything waits: the window's scope moves
    // with the window.
    const started = scopeHostNow(scope)
    const hostKey = scope.hostKey
    const isRemote = scope.isRemote
    const isWindow = scope.isWindowHost?.() ?? scope.isPrimary === true
    const creds = await scope.creds()
    const base = await scope.httpBase()
    // One server's token never goes to another.
    if (scopeHostNow(scope) !== started) return
    const body = (await hostBootStatus({ base, token: isRemote ? (creds.token ?? '') : '' })) as
      | (BootStatusLike & { version?: unknown; features?: unknown })
      | null
    if (!body || isPartialBootView(body) || !Array.isArray(body.features)) return
    // The window moved meanwhile: it isn't sure which server answered.
    if (scopeHostNow(scope) !== started) return
    // Only the window's own server falls back to the window's version.
    const version =
      typeof body.version === 'string' ? body.version : isWindow ? useConnectHostStore.getState().serverVersion : knownServerVersion(hostKey)
    noteServerVersion(
      hostKey,
      version,
      body.features.filter((f): f is string => typeof f === 'string'),
    )
  } catch (err) {
    console.warn('[features] boot-status re-read failed', err)
  } finally {
    noteSwitchChanged()
  }
}

/** A switch here changed what the server does, not what it lists: whoever
 *  holds [`useServerFeatures`] draws again, and nothing is asked. */
export function noteSwitchChanged(): void {
  useReread.setState((s) => ({ nonce: s.nonce + 1 }))
}

/** Draw again after any [`rereadServerFeatures`] or [`noteSwitchChanged`]. */
export function useServerFeatures(): number {
  return useReread((s) => s.nonce)
}

/** Which server `scope` points at right now, and which sign-in there: the
 *  window's scope follows the window, and somebody else can sign in on the
 *  same server. Compared after anything that waits, so an answer for one
 *  never lands on another. `sessionEpoch` only goes up, so there and back
 *  again reads as moved too. */
export function scopeHostNow(scope: ServerScope): string {
  const server = `${scope.id}|${scope.connectionKey}`
  return scope.isPrimary ? `${server}|${useConnectHostStore.getState().sessionEpoch}` : server
}

/** [`scopeHostNow`], drawn again when the window moves to another server or
 *  somebody signs in or out on this one. */
export function useScopeHost(scope: ServerScope): string {
  useConnectHostStore((s) => s.activeHost)
  useConnectHostStore((s) => s.sessionEpoch)
  return scopeHostNow(scope)
}
