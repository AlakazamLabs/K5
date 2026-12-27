// Names for the agents one of Home's servers says wait that no Home row
// names: that server's agent list (`projects/list`, its working agents),
// read with the login held there as Home reads it, once per login and only
// when an id shows up that nothing names yet; a failed read is tried again
// with the next round. Kept in memory per server and login (its token's
// fingerprint, never the token); a server's session ending forgets them.

import { create } from 'zustand'
import { tokenFingerprint } from '@/lib/token-fingerprint'
import { savedHostForKey, LOCAL_HOME_HOST } from '@/lib/host-key'
import { useConnectHostStore } from '@/stores/connect-host'
import { scopeForHost } from '@/kessel/server-scope'
import { fetchServerProjects } from '@/lib/server-projects'
import { hostPool } from '@/lib/host-pool-instance'
import { workingAgents } from '@/lib/agent-retire'

type Names = Record<string, { name: string; path: string | null }>

interface StalledNamesState {
  /** By `host|login`: what its list said, and the ids already asked for. */
  lists: Record<string, { byId: Names; asked: readonly string[] }>
}

export const useStalledNamesStore = create<StalledNamesState>(() => ({ lists: {} }))

/** The login held for a server now, as a key part (never the token). */
function loginKey(hostKey: string): string | null {
  if (hostKey === LOCAL_HOME_HOST) return `${hostKey}|local`
  const token = savedHostForKey(useConnectHostStore.getState().hosts, hostKey)?.token ?? ''
  return token ? `${hostKey}|${tokenFingerprint(token)}` : null
}

/** What this server's list says, for the login held now; null if not read. */
export function stalledNames(hostKey: string): Readonly<Names> | null {
  const key = loginKey(hostKey)
  return key ? (useStalledNamesStore.getState().lists[key]?.byId ?? null) : null
}

/** Ids this server says wait that nothing names: its list is read once for
 *  them (an id already asked for under this login is not asked again, unless
 *  the read failed). */
export function noteUnknownAgents(hostKey: string, ids: readonly string[]): void {
  const key = loginKey(hostKey)
  if (!key || ids.length === 0) return
  const was = useStalledNamesStore.getState().lists[key]
  const fresh = ids.filter((id) => !was?.asked.includes(id))
  if (fresh.length === 0) return
  const asked = [...(was?.asked ?? []), ...fresh]
  useStalledNamesStore.setState((s) => ({ lists: { ...s.lists, [key]: { byId: was?.byId ?? {}, asked } } }))
  void fetchServerProjects(scopeForHost(hostKey)).then(
    (projects) => {
      // Another login since: not this one's to keep.
      if (loginKey(hostKey) !== key) return
      const byId: Names = {}
      for (const p of workingAgents(projects)) byId[p.id] = { name: p.name, path: p.path ?? null }
      useStalledNamesStore.setState((s) => ({ lists: { ...s.lists, [key]: { byId, asked: s.lists[key]?.asked ?? asked } } }))
    },
    (err: unknown) => {
      console.warn(`[needs-you] ${hostKey}: agent list failed:`, err)
      // Asked again with the next round.
      if (loginKey(hostKey) !== key) return
      useStalledNamesStore.setState((s) => {
        const now = s.lists[key]
        return now ? { lists: { ...s.lists, [key]: { byId: now.byId, asked: now.asked.filter((id) => !fresh.includes(id)) } } } : s
      })
    },
  )
}

/** A server's session ended: what its list said for that login goes. */
export function forgetStalledNames(hostKey: string): void {
  const lists = useStalledNamesStore.getState().lists
  const left = Object.fromEntries(Object.entries(lists).filter(([k]) => !k.startsWith(`${hostKey}|`)))
  if (Object.keys(left).length !== Object.keys(lists).length) useStalledNamesStore.setState({ lists: left })
}

hostPool.onSessionChange(forgetStalledNames)

/** Test seam. */
export function __resetStalledNamesForTests(): void {
  useStalledNamesStore.setState({ lists: {} })
}
