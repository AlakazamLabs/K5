// Which session a server elsewhere runs for each agent's Primary chat, as it last said: its list of live sessions (read
// on every connect), `session_added` and `session_removed`, and the answer of `ensure-pinned-chat`.
//
// Only ever a guess for a head start (kessel-term/earlyGrid.ts): the spawn's answer decides, and a wrong one costs a
// socket that is closed unseen. On this computer a trip is a few ms and there is nothing to gain.
import { daemonCliGet } from '@/lib/daemon-cli'
import type { ServerScope } from '@/kessel/server-scope'
import { onActiveHostChange } from '@/stores/connect-host'
import { onAppHello, onSessionAddedApp, onSessionRemovedApp } from '@/stores/session-events'

/** By the workspace's id, which is the session's `agent_name` for its Primary chat. */
const live = new Map<string, string>()

export function liveChatSession(scope: ServerScope, projectId: string): string | undefined {
  return scope.isRemote && scope.isWindowHost() ? live.get(projectId) : undefined
}

export function noteLiveChatSession(projectId: string, sessionId: string): void {
  if (projectId && sessionId) live.set(projectId, sessionId)
}

/** For an answer that is being asked for now: it is not noted once the window is on another server. */
export function liveChatSessionNoter(scope: ServerScope, projectId: string): (sessionId: string) => void {
  const host = scope.hostKey
  return (sessionId) => { if (scope.hostKey === host) noteLiveChatSession(projectId, sessionId) }
}

/** Follow the window's server, whichever it is. Once, as the app starts. Returns the stop. */
export function followLiveChatSessions(scope: ServerScope): () => void {
  const read = async (): Promise<void> => {
    if (!scope.isRemote) return
    const host = scope.hostKey
    try {
      const rows = await daemonCliGet<Array<{ agentName?: unknown; sessionId?: unknown } | null>>(scope, 'sessions/list-for-workspace', { path: '/' })
      if (!Array.isArray(rows) || scope.hostKey !== host) return
      live.clear()
      for (const row of rows) if (typeof row?.agentName === 'string' && typeof row.sessionId === 'string') noteLiveChatSession(row.agentName, row.sessionId)
    } catch (err) {
      console.warn('[live-chat-sessions] list failed:', err)
    }
  }
  const stops = [
    onSessionAddedApp(scope, (e) => noteLiveChatSession(e.agent_name, e.session_id)),
    onSessionRemovedApp(scope, (e) => void live.delete(e.agent_name)),
    onAppHello(scope, () => void read()),
    onActiveHostChange(() => live.clear()),
  ]
  void read()
  return () => stops.forEach((stop) => stop())
}
