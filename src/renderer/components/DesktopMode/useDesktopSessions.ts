// Desktop mode's side of Sessions in the Thread (the rule is
// `belongsInChat` in `lib/desktop-mode/desktop-sessions.ts`): which of the
// room's tabs live in the Chat window, for the window layer, the dock, the
// narrow strip and the gate alike. The room is passed in, so the bottom bar
// (outside the room's provider) asks the same thing. With the workspace's
// switch off nothing goes into the Chat window and nothing is attached.

import { useEffect, useMemo, useRef, useState } from 'react'
import type { Room } from '@/stores/room'
import type { Tab } from '@/stores/tabs-types'
import { chatTabIdOf, type HiddenSessions } from '@/lib/sessions-in-thread'
import {
  NEW_SESSION_GRACE_MS,
  ROSTER_WAIT_MS,
  chatWindowIds,
  chatWindowSessions,
  rosterPhase,
  sessionOfChatTab,
  setDesktopSessionRedirect,
  type RosterPhase,
} from '@/lib/desktop-mode/desktop-sessions'
import { focusTab, showWindow, type WindowActionContext } from '@/lib/desktop-mode/window-actions'
import { useSessionRoster } from '@/stores/session-roster'
import { setSessionsViewing, useSessionsViewing } from '@/stores/sessions-in-thread-prefs'
import { onActiveHostChange } from '@/stores/connect-host'
import {
  useHiddenSessions,
  useHiddenTabRedirect,
  useSessionsWorkspaceOf,
  type SessionsWorkspace,
} from '@/components/SessionsPane/useSessionsInThread'

export interface DesktopSessions {
  /** The workspace's "Sessions in the Thread" switch. */
  on: boolean
  ws: SessionsWorkspace | null
  /** The sessions the session list names (the tab strip's rule). */
  hidden: HiddenSessions
  /** Those, and the Chat window's tabs the list doesn't show yet: what the
   *  Chat window swaps between. */
  chatSessions: HiddenSessions
  /** The main strip's tabs that live in the Chat window. */
  hiddenIds: ReadonlySet<string>
  /** The pinned Chat tab (null with the switch off). */
  chatTabId: string | null
  phase: RosterPhase
}

/** The project id of a layout key (`projectId:workspaceId`). */
export function projectIdOfLayoutKey(layoutKey: string | null | undefined): string | null {
  const i = layoutKey ? layoutKey.indexOf(':') : -1
  return layoutKey && i > 0 ? layoutKey.slice(0, i) : null
}

/** Per workspace on this window: when each main strip tab was first seen
 *  (a pass number, for the order, and the time, for the grace) and in which
 *  pass the session list first answered, so a tab opened since then counts
 *  as a session the list doesn't show yet. One record for every reader:
 *  the windows, the dock and the strip agree. */
interface Seen {
  pass: number
  answeredPass: number | null
  first: Map<string, { pass: number; at: number }>
}
const seenByKey = new Map<string, Seen>()

function seenFor(key: string): Seen {
  let s = seenByKey.get(key)
  if (!s) {
    s = { pass: 0, answeredPass: null, first: new Map() }
    seenByKey.set(key, s)
  }
  return s
}

/** Test seam: forget every record. */
export function __resetDesktopSessionsForTests(): void {
  seenByKey.clear()
}

// Another server: its workspaces start over.
onActiveHostChange(() => seenByKey.clear())

export function useDesktopSessions(
  room: Pick<Room, 'scope'> & { projects?: Room['projects'] },
  layoutKey: string | null | undefined,
  mainTabs: readonly Tab[],
): DesktopSessions {
  const ws = useSessionsWorkspaceOf(room.projects, projectIdOfLayoutKey(layoutKey))
  const hidden = useHiddenSessions(room, ws)
  const on = ws?.on === true
  const projectId = on && ws ? ws.projectId : null
  const roster = useSessionRoster(room.scope, projectId)
  // The wait for a first answer has a cap, per workspace.
  const [waitedFor, setWaitedFor] = useState<string | null>(null)
  const answered = !projectId || roster.loaded || roster.error !== null
  useEffect(() => {
    if (answered || !projectId) return
    const t = setTimeout(() => setWaitedFor(projectId), ROSTER_WAIT_MS)
    return () => clearTimeout(t)
  }, [answered, projectId])
  const phase = rosterPhase(roster, waitedFor === projectId)
  const chatTabId = useMemo(() => (on ? chatTabIdOf(mainTabs) : null), [on, mainTabs])

  // A tab's grace ends: draw again.
  const [tick, setTick] = useState(0)
  const seenKey = `${room.scope.id}|${layoutKey ?? ''}`
  const { hiddenIds, nextExpiry } = useMemo(() => {
    const now = Date.now()
    const seen = seenFor(seenKey)
    const pass = ++seen.pass
    for (const t of mainTabs) if (!seen.first.has(t.id)) seen.first.set(t.id, { pass, at: now })
    // The first answer counts only once the workspace's tabs are there
    // (they load after it, or it was kept from an earlier visit): else every
    // restored tab would count as opened since.
    if (phase === 'answered' && seen.answeredPass === null && mainTabs.length > 0) seen.answeredPass = pass
    let next = Infinity
    const isNew = (id: string): boolean => {
      const first = seen.first.get(id)
      if (first === undefined || seen.answeredPass === null || first.pass <= seen.answeredPass) return false
      const left = first.at + NEW_SESSION_GRACE_MS - now
      if (left <= 0) return false
      next = Math.min(next, left)
      return true
    }
    return { hiddenIds: chatWindowIds(mainTabs, { chatTabId, hidden, phase, isNew }), nextExpiry: next }
    // `tick` re-reads the clock when a grace ends.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [seenKey, mainTabs, chatTabId, hidden, phase, tick])
  useEffect(() => {
    if (!Number.isFinite(nextExpiry)) return
    const t = setTimeout(() => setTick((n) => n + 1), nextExpiry + 1)
    return () => clearTimeout(t)
  }, [nextExpiry])
  const chatSessions = useMemo(() => chatWindowSessions(mainTabs, hiddenIds, hidden), [mainTabs, hiddenIds, hidden])
  return { on, ws, hidden, chatSessions, hiddenIds, chatTabId, phase }
}

/** The window layer's half (renders nothing): while the switch is on, a
 *  session's tab made active lands on the Chat window showing it (the tab
 *  view's own redirect, then the Chat window brought up), and anything that
 *  asks for its window gets the Chat window showing it instead
 *  (`setDesktopSessionRedirect`). Its saved window is never written, and
 *  nothing is shown before this desktop's saved layout is there (`canShow`):
 *  the Chat tab is made active, and the active tab effect brings its window
 *  up once it is. Only for the workspace on screen (`layoutKey`). */
export function useDesktopSessionGate(
  ctx: WindowActionContext,
  sessions: DesktopSessions,
  layoutKey: string | null,
  canShow: boolean,
): void {
  const ref = useRef({ sessions, canShow, layoutKey })
  ref.current = { sessions, canShow, layoutKey }
  const current = (): boolean => {
    const key = ref.current.layoutKey
    return !!key && ctx.room.tabs.getState().activeWorkspaceKey === key
  }
  const bringUpChat = (): void => {
    const chat = chatTabIdOf(ctx.room.tabs.getState().tabs)
    if (!chat || !current()) return
    if (ref.current.canShow) showWindow(ctx, chat)
    else focusTab(ctx.room, chat)
  }
  useHiddenTabRedirect(ctx.room, sessions.ws, sessions.chatSessions, bringUpChat, layoutKey)
  const on = sessions.on

  // The tab the person is looking at in the Chat window leaves it while
  // still open (its grace ended unlisted, or the list gave up): it comes
  // up as a window, never out of sight.
  const viewing = useSessionsViewing(ctx.room.scope, sessions.ws?.projectId ?? null)
  const viewedTab = useMemo(() => {
    if (!viewing) return null
    const tabs = ctx.room.tabs.getState().tabs
    return tabs.find((t) => sessions.hiddenIds.has(t.id) && sessionOfChatTab(t, sessions.chatSessions)?.agentName === viewing)?.id ?? null
  }, [ctx.room, viewing, sessions.hiddenIds, sessions.chatSessions])
  const lastViewed = useRef<string | null>(null)
  useEffect(() => {
    const was = lastViewed.current
    lastViewed.current = viewedTab
    if (!was || viewedTab || !on || sessions.hiddenIds.has(was) || !current()) return
    if (!ctx.room.tabs.getState().tabs.some((t) => t.id === was)) return
    if (ref.current.canShow) showWindow(ctx, was)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [viewedTab, sessions.hiddenIds, on])

  useEffect(() => {
    if (!on) return
    const fn = (id: string): boolean => {
      const { sessions: cur } = ref.current
      if (!cur.hiddenIds.has(id) || !cur.ws) return false
      // A layer for a workspace no longer on screen takes it and does nothing.
      if (!current()) return true
      const tab = ctx.room.tabs.getState().tabs.find((t) => t.id === id)
      const session = tab ? sessionOfChatTab(tab, cur.hidden) : null
      if (session) setSessionsViewing(ctx.room.scope, cur.ws.projectId, session.agentName)
      bringUpChat()
      return true
    }
    setDesktopSessionRedirect(ctx.key, fn)
    return () => setDesktopSessionRedirect(ctx.key, null, fn)
    // `bringUpChat` and `current` read refs only.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [ctx, on])
}
