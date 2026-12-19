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
    useReread.setState((s) => ({ nonce: s.nonce + 1 }))
  }
}

/** Draw again after any [`rereadServerFeatures`]. */
export function useServerFeatures(): number {
  return useReread((s) => s.nonce)
}

/** Which server `scope` points at right now: the window's scope follows the
 *  window. Compared after anything that waits, so an answer from one server
 *  never lands on another. */
export function scopeHostNow(scope: ServerScope): string {
  return `${scope.id}|${scope.connectionKey}`
}

/** [`scopeHostNow`], drawn again when the window moves to another server. */
export function useScopeHost(scope: ServerScope): string {
  useConnectHostStore((s) => s.activeHost)
  return scopeHostNow(scope)
}
