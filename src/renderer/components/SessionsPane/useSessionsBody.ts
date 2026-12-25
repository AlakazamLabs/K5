// TerminalArea's main column: which tab body is shown (`sessionsBodyOf`), the
// swap the shown sidecar's header reads ("Back to <agent name>"), and the
// workspace agent's own name (the Thread header's, `useAgentDisplayName`),
// which names the primary session in the pane, the title bar and Back. The choice
// is this computer's, per workspace (`sessions-in-thread-prefs`); it is a
// view choice only and never changes which session is the primary.

import { useEffect, useMemo } from 'react'
import type { Room } from '@/stores/room'
import type { Tab } from '@/stores/tabs-types'
import { sessionsBodyOf, sessionOfHiddenTab, type HiddenSessions } from '@/lib/sessions-in-thread'
import { setSessionsViewing, useSessionsViewing } from '@/stores/sessions-in-thread-prefs'
import { useSessionRoster } from '@/stores/session-roster'
import { useHiddenSessions, useSessionsWorkspace } from '@/components/SessionsPane/useSessionsInThread'
import type { SessionsSwap } from '@/components/SessionsPane/sessionsSwap'
import { useAgentDisplayName } from '@/components/AgentPane/useAgentDisplayName'

export function useSessionsBody(
  room: Pick<Room, 'scope' | 'localCommands'>,
  groupIndex: number,
  cwd: string,
  tabs: readonly Tab[],
  activeTabId: string | null,
  /** Desktop mode's Chat window: the sessions it swaps between, which can
   *  include one just started that the list doesn't show yet. Absent: the
   *  list's own (the tab view). */
  sessions?: HiddenSessions,
): { bodyTabId: string | null; swappedTabId: string | null; swap: SessionsSwap | null; primaryName: string | null } {
  const ws = useSessionsWorkspace(cwd)
  const main = groupIndex === 0 ? ws : null
  const listed = useHiddenSessions(room, main)
  const hidden = sessions ?? listed
  const projectId = main?.on ? main.projectId : null
  const viewing = useSessionsViewing(room.scope, projectId)
  const roster = useSessionRoster(room.scope, projectId)
  // Asked only with the switch on, in the main column, by the workspace's
  // own path (a worktree's cwd differs, and a rename event names the
  // workspace's path).
  const primaryName = useAgentDisplayName(room, main?.on ? main.path : null)

  const body = useMemo(
    () => sessionsBodyOf({ tabs, activeTabId, hidden, viewing: projectId ? viewing : null }),
    [tabs, activeTabId, hidden, viewing, projectId],
  )

  // The session shown has ended (the server no longer lists it): back to
  // Primary, so it doesn't come back by surprise. One just started that
  // the list doesn't show yet hasn't.
  useEffect(() => {
    if (!projectId || !viewing || !roster.loaded) return
    if (roster.rows.some((r) => r.agentName === viewing) || (hidden !== listed && hidden.agentNames.has(viewing))) return
    setSessionsViewing(room.scope, projectId, null)
  }, [room.scope, projectId, viewing, roster, hidden, listed])

  const swappedTab = body.swappedTabId ? tabs.find((t) => t.id === body.swappedTabId) : undefined
  const swappedAgent = swappedTab ? sessionOfHiddenTab(swappedTab, hidden)?.agentName ?? null : null
  const name = swappedAgent ? roster.rows.find((r) => r.agentName === swappedAgent)?.handle ?? swappedTab?.title ?? '' : ''
  const swap = useMemo<SessionsSwap | null>(
    () =>
      projectId && body.swappedTabId
        ? { back: () => setSessionsViewing(room.scope, projectId, null), name, projectId, primaryName }
        : null,
    [room.scope, projectId, body.swappedTabId, name, primaryName],
  )
  return { bodyTabId: body.bodyTabId, swappedTabId: body.swappedTabId, swap, primaryName }
}
