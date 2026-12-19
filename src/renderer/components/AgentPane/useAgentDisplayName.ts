// The workspace agent's display name (AGENT.md `display_name:`), as its
// server reports it: the name the Thread header shows under the agent's
// picture. One source for every surface that names the workspace's agent
// (the Thread header, and the Sessions pane's Primary row, its title bar
// and "Back to …"). Null until the server answers with a name, or with no
// path.
//
// It follows a rename live: this computer's `sync:projects` (only in a room
// that may use local commands) and every viewer's agent-identity event.

import { useEffect, useRef, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import type { Room } from '@/stores/room'
import { agentDisplayName } from '@/lib/workspace-agent'
import { onAgentIdentityChanged } from '@/stores/session-events'
import { agentIdentityDisplayName, agentIdentityMatchesPath } from '@/lib/agent-identity'
import { activeHostKey, useConnectHostStore } from '@/stores/connect-host'

export function useAgentDisplayName(room: Pick<Room, 'scope' | 'localCommands'>, projectPath: string | null): string | null {
  // Kept with its server and path, so another workspace's name (or the same
  // path on another server) never shows for this one.
  const [found, setFound] = useState<{ scope: string; path: string; name: string } | null>(null)
  // By its id: a room hands out the same server under a new object at times.
  const scopeRef = useRef(room.scope)
  scopeRef.current = room.scope
  // (A test's stand-in room may carry no scope at all.)
  const scopeId: string | undefined = (room.scope as { id?: string } | undefined)?.id
  // The server the answer came from: a pinned scope's id names it, but the
  // primary scope is the same object (and id) across a server switch; its
  // connection key is what changes. So a primary room follows the window's
  // server from the store (a re-render on a switch even when nothing above
  // re-renders). A pinned scope's key is fixed.
  const windowKey = useConnectHostStore((s) => activeHostKey(s.activeHost))
  const scopeInfo = room.scope as { isPrimary?: boolean; connectionKey?: string } | undefined
  const connectionKey: string = scopeInfo?.isPrimary ? windowKey : (scopeInfo?.connectionKey ?? '')
  const scopeKey = `${scopeId ?? ''}|${connectionKey}`
  useEffect(() => {
    if (projectPath === null) return
    let cancelled = false
    agentDisplayName(scopeRef.current, projectPath)
      .then((n) => { if (!cancelled && n) setFound({ scope: scopeKey, path: projectPath, name: n }) })
      .catch(() => { /* keep the fallback */ })
    return () => { cancelled = true }
  }, [scopeKey, projectPath])
  useEffect(() => {
    // `sync:projects` is THIS computer's daemon (MS14): only a room that may
    // use local commands hears it.
    if (projectPath === null || !room.localCommands) return
    let unlisten: (() => void) | null = null
    let cancelled = false
    listen('sync:projects', () => {
      agentDisplayName(scopeRef.current, projectPath)
        .then((n) => { if (!cancelled && n) setFound({ scope: scopeKey, path: projectPath, name: n }) })
        .catch(() => {})
    }).then((u) => { if (cancelled) u(); else unlisten = u })
    return () => { cancelled = true; unlisten?.() }
  }, [scopeKey, room.localCommands, projectPath])
  // Agent rename live update: every viewer of this room (other windows,
  // Connect users, a Home room on another server) repaints on its server's
  // event, not only this computer's `sync:projects`.
  useEffect(() => {
    if (projectPath === null) return
    return onAgentIdentityChanged(scopeRef.current, (e) => {
      if (!agentIdentityMatchesPath(e, projectPath)) return
      const n = agentIdentityDisplayName(e)
      if (n) setFound({ scope: scopeKey, path: projectPath, name: n })
    })
  }, [scopeKey, projectPath])
  return found && found.scope === scopeKey && found.path === projectPath ? found.name : null
}
