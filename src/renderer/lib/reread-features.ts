// A server's `/boot-status` features, read again after a switch here changed
// what it lists: a window reads them when it connects, so a page about that
// switch would go on showing what was true then. What a row draws from
// `scope.serverSupports` follows once it holds [`useServerFeatures`].

import { create } from 'zustand'
import { isPartialBootView, type BootStatusLike } from '@/lib/boot-status-view'
import { hostBootStatus } from '@/lib/host-ops'
import { noteServerVersion, type ServerScope } from '@/kessel/server-scope'
import { useConnectHostStore } from '@/stores/connect-host'

const useReread = create<{ nonce: number }>(() => ({ nonce: 0 }))

/** Re-read `scope`'s server's `/boot-status` and note its `features`. Never
 *  throws (a failed read keeps what was known). */
export async function rereadServerFeatures(scope: ServerScope): Promise<void> {
  try {
    const creds = await scope.creds()
    const base = await scope.httpBase()
    const body = (await hostBootStatus({ base, token: scope.isRemote ? (creds.token ?? '') : '' })) as
      | (BootStatusLike & { version?: unknown; features?: unknown })
      | null
    if (!body || isPartialBootView(body) || !Array.isArray(body.features)) return
    const version = typeof body.version === 'string' ? body.version : useConnectHostStore.getState().serverVersion
    noteServerVersion(
      scope.hostKey,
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
