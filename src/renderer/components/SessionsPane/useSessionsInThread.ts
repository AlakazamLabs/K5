// React hooks for Sessions in the Thread's tab side (the rules are in
// `lib/sessions-in-thread.ts`). They read the room's own project list for
// the workspace's switch and keep its roster attached while the switch is on;
// with it off they return what they were given, unchanged.

import { useCallback, useEffect, useMemo, useRef } from 'react'
import { useStore } from 'zustand'
import { createStore } from 'zustand/vanilla'
import { useOptionalRoom, useRoom, useRoomProjects } from '@/components/Room/RoomContext'
import { sessionsInThreadOn } from '@/lib/sessions-in-thread-flag'
import {
  NO_HIDDEN,
  hiddenSessionsOf,
  hiddenTerminalsOf,
  installHiddenTabRedirect,
  storeReorderIndexes,
  stripTabs,
  type HiddenSessions,
} from '@/lib/sessions-in-thread'
import { attachSessionRoster, useSessionRoster } from '@/stores/session-roster'
import { setSessionsViewing } from '@/stores/sessions-in-thread-prefs'
import type { ProjectWithWorkspaces } from '@/stores/projects'
import type { Room, RoomProjectsStore } from '@/stores/room'
import type { Tab } from '@/stores/tabs-types'
import type { StatusTerminal } from '@/components/TabBar/TabStatus'

/** The workspace a tab bar or column shows, and its switch. */
export interface SessionsWorkspace {
  projectId: string
  path: string
  on: boolean
}

function projectForCwd(projects: readonly ProjectWithWorkspaces[], cwd: string): ProjectWithWorkspaces | undefined {
  return projects.find((p) => p.path === cwd || p.workspaces?.some((w) => w.worktreePath === cwd))
}

/** One string, so the selector's answer is stable between renders. */
function sig(p: ProjectWithWorkspaces | undefined): string {
  return p ? `${p.id}\n${p.path}\n${sessionsInThreadOn(p) ? 1 : 0}` : ''
}

function unsig(s: string): SessionsWorkspace | null {
  if (!s) return null
  const [projectId, path, on] = s.split('\n')
  return { projectId, path, on: on === '1' }
}

/** The room's workspace for `cwd` (null before projects load). */
export function useSessionsWorkspace(cwd: string): SessionsWorkspace | null {
  const s = useRoomProjects((projects) => sig(projectForCwd(projects, cwd)))
  return useMemo(() => unsig(s), [s])
}

/** A room's workspace by project id (null before projects load, or with no
 *  id). */
export function useSessionsWorkspaceOf(
  projects: RoomProjectsStore | null | undefined,
  projectId: string | null | undefined,
): SessionsWorkspace | null {
  const s = useStore(projects ?? NO_PROJECTS, (st) => (projectId ? sig(st.projects.find((p) => p.id === projectId)) : ''))
  return useMemo(() => unsig(s), [s])
}

/** While the workspace's switch is on, a hidden session's tab that becomes
 *  the main strip's active tab (a click in a split column's menu, a key, a
 *  notification, a focus request, or the switch or roster changing under
 *  it) lands on the Chat tab showing that session. `onLand` runs after
 *  (Desktop mode: bring the Chat window up). With `layoutKey`, only while
 *  that workspace is the room's (another workspace of the same project
 *  shares the session list, and its own layer redirects for it). */
export function useHiddenTabRedirect(
  room: Pick<Room, 'scope' | 'tabs'>,
  ws: SessionsWorkspace | null,
  hidden: HiddenSessions,
  onLand?: () => void,
  layoutKey?: string | null,
): void {
  const hiddenRef = useRef<HiddenSessions>(hidden)
  hiddenRef.current = hidden
  const landRef = useRef(onLand)
  landRef.current = onLand
  const checkRef = useRef<(() => void) | null>(null)
  const projectId = ws?.projectId ?? null
  const on = ws?.on === true
  useEffect(() => {
    if (!on || !projectId) return
    const r = installHiddenTabRedirect(room.tabs, {
      hidden: () => (layoutKey && room.tabs.getState().activeWorkspaceKey !== layoutKey ? NO_HIDDEN : hiddenRef.current),
      onView: (agentName) => {
        setSessionsViewing(room.scope, projectId, agentName)
        landRef.current?.()
      },
    })
    checkRef.current = r.check
    r.check()
    return () => {
      checkRef.current = null
      r.dispose()
    }
  }, [room.tabs, room.scope, projectId, on, layoutKey])
  // The roster changed (a session started, or the first answer arrived)
  // while a now-hidden tab is the active one.
  useEffect(() => {
    checkRef.current?.()
  }, [hidden])
}

/** The sessions whose tabs leave the strip (NO_HIDDEN with the switch off).
 *  Keeps the workspace's roster attached while the switch is on. */
export function useHiddenSessions(room: Pick<Room, 'scope'>, ws: SessionsWorkspace | null): HiddenSessions {
  const on = ws?.on === true
  const projectId = ws?.projectId ?? null
  const path = ws?.path ?? null
  useEffect(() => {
    if (!on || !projectId || path === null) return
    return attachSessionRoster(room.scope, { projectId, path })
  }, [on, room.scope, projectId, path])
  const roster = useSessionRoster(room.scope, on ? projectId : null)
  return useMemo(() => (on ? hiddenSessionsOf(roster.rows) : NO_HIDDEN), [on, roster.rows])
}

/** TabBar: the main strip's tabs without the hidden sessions. Split
 *  columns are left as the person arranged them. */
export function useSessionsStrip(tabs: readonly Tab[], groupIndex: number, cwd: string): readonly Tab[] {
  const room = useRoom()
  const ws = useSessionsWorkspace(cwd)
  const hidden = useHiddenSessions(room, groupIndex === 0 ? ws : null)
  return useMemo(() => (groupIndex === 0 ? stripTabs(tabs, hidden) : tabs), [tabs, hidden, groupIndex])
}

type Reorder = (fromIndex: number, toIndex: number, groupIndex?: number) => void

/** TabBar: a drag in the filtered strip, applied to the same tab in the
 *  store's full list (unchanged when nothing is hidden). */
export function useStripReorder(reorder: Reorder, strip: readonly Tab[]): Reorder {
  const room = useRoom()
  return useCallback(
    (from: number, to: number, groupIndex = 0) => {
      const s = room.tabs.getState()
      const full = groupIndex === 0 ? s.tabs : s.extraGroups[groupIndex - 1]?.tabs
      if (!full || groupIndex !== 0) {
        reorder(from, to, groupIndex)
        return
      }
      const mapped = storeReorderIndexes(full, strip, from, to)
      if (mapped) reorder(mapped[0], mapped[1], groupIndex)
    },
    [room, reorder, strip],
  )
}

const NO_TERMINALS: readonly StatusTerminal[] = []
const NO_PROJECTS = createStore<{ projects: ProjectWithWorkspaces[] }>(() => ({ projects: [] }))
const NO_TABS_STORE = createStore<{ tabs: Tab[] }>(() => ({ tabs: [] }))

/** LiveTabStatus (the pinned Chat tab only): the hidden sessions' terminals,
 *  so the Chat tab's dot sums every session. Empty elsewhere, outside a room
 *  and with the switch off. */
export function useHiddenSessionTerminals(chatProjectId: string | null | undefined): readonly StatusTerminal[] {
  const room = useOptionalRoom()
  const ws = useSessionsWorkspaceOf(room?.projects, chatProjectId)
  const hidden = useHiddenSessions(room ?? { scope: NULL_SCOPE }, room ? ws : null)
  const tabs = useStore((room?.tabs ?? NO_TABS_STORE) as typeof NO_TABS_STORE, (st) => st.tabs)
  return useMemo(() => {
    if (hidden === NO_HIDDEN) return NO_TERMINALS
    const out = hiddenTerminalsOf(tabs, hidden)
    return out.length === 0 ? NO_TERMINALS : out
  }, [tabs, hidden])
}

/** Never used for a request: `useHiddenSessions` with a null workspace
 *  attaches nothing. */
const NULL_SCOPE = { id: 'none' } as Room['scope']
