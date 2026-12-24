// Who sees Retire and Bring back: on a server that has them (0.47.7), a
// person who may do them, the owner or an admin. A Member sees neither.

import { useEffect, useState } from 'react'
import { fetchViewerRole } from '@/components/Presence/PresenceKickButton'
import { primaryScope } from '@/kessel/server-scope'
import { useConnectHostStore } from '@/stores/connect-host'

/** The roles that retire an agent and bring one back. */
export function mayRetire(role: string | null): boolean {
  return role === 'owner' || role === 'admin'
}

/** Has this server the retired state at all? */
export function serverRetires(): boolean {
  return primaryScope().serverSupports('agent-retire-v1')
}

/** For a menu built on a click: may this person retire here? */
export async function canRetireNow(): Promise<boolean> {
  return serverRetires() && mayRetire(await fetchViewerRole())
}

/** `supported`: the server has it (follows a server switch and its version
 *  arriving); `may`: and this person may (false until the role is known);
 *  `known`: the role was asked of this server and it answered. */
export function useRetireRights(): { supported: boolean; may: boolean; known: boolean } {
  const host = useConnectHostStore((s) => s.activeHost)
  useConnectHostStore((s) => s.serverVersion)
  // Asked again once the server answers (a role not read while it was out).
  const status = useConnectHostStore((s) => s.connectionStatus)
  const [role, setRole] = useState<string | null>(null)
  const [known, setKnown] = useState(false)
  useEffect(() => {
    let live = true
    setRole(null)
    setKnown(false)
    void fetchViewerRole().then((r) => {
      if (!live) return
      setRole(r)
      setKnown(true)
    })
    return () => {
      live = false
    }
  }, [host, status])
  const supported = serverRetires()
  return { supported, may: supported && mayRetire(role), known }
}
