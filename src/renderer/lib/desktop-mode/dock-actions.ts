// Desktop mode: what the dock does when it's used. The bottom bar calls these;
// the windows (another slice) can swap in their own with
// `setDesktopDockActions` (to use each client's stacking for "most recent"
// and the focused window's cascade), and the dock stays as it is.
//
// The defaults keep the shared layout's rules: a window the person opens gets
// a place (`place`); a minimised one comes back (`min` off); a tab's window
// takes focus through the tabs store's own setters, so keyboard, unread and
// the active viewer follow it. Nothing here raises: stacking is per client.

import type { Room } from '@/stores/room'
import type { TabsState } from '@/stores/tabs'
import { useDesktopModeStore } from '@/stores/desktop-mode'
import type { DockApp } from './dock-model'
import { desktopWindowOf } from './apply-ops'
import { emptyDesktopState, type DesktopOp, type DesktopRect, type DesktopState } from './types'

export interface DockActionContext {
  room: Room
  /** The store key (`desktopKey(scope.id, layoutKey)`). */
  key: string
}

export interface DesktopDockActions {
  /** A click on a dock app: its most recent window comes forward; else a
   *  minimised one comes back; else one waiting in the background opens. */
  activate(ctx: DockActionContext, app: DockApp): void
  /** One window, from the app's menu (or the launcher's drawer apps). */
  showWindow(ctx: DockActionContext, id: string): void
  /** Every open window of the app goes into its dock icon. */
  minimiseAll(ctx: DockActionContext, app: DockApp): void
}

/** The tab that has focus now: the active tab of the active column. */
export function focusedTabId(s: Pick<TabsState, 'activeTabId' | 'activeGroupIndex' | 'extraGroups'>): string | null {
  if (s.activeGroupIndex === 0) return s.activeTabId
  return s.extraGroups[s.activeGroupIndex - 1]?.activeTabId ?? null
}

/** A plain cascade spot for a window that has none yet, stepping with the
 *  number of windows so two never land exactly on top of each other. The
 *  windows slice places beside the focused window instead. */
export function defaultCascadeRect(state: DesktopState): DesktopRect {
  const step = (Object.keys(state.windows).length % 6) * 0.04
  return [0.06 + step, 0.06 + step, 0.55, 0.65]
}

/** The ops that bring one window up: a place for a new one, `min` off for a
 *  minimised one, nothing for one already showing. */
export function showWindowOps(state: DesktopState, id: string): DesktopOp[] {
  const entry = desktopWindowOf(state, id)
  if (!entry) return [{ op: 'place', id, r: defaultCascadeRect(state) }]
  if (entry.min) return [{ op: 'min', id, on: false }]
  return []
}

/** Which of an app's windows a click brings up (see `activate`). */
export function windowToActivate(app: DockApp, focused: string | null): string | null {
  const open = app.windows.filter((w) => w.placed && !w.minimised)
  if (open.length) return open.some((w) => w.id === focused) ? focused : open[open.length - 1].id
  return (app.windows.find((w) => w.minimised) ?? app.windows.find((w) => !w.placed))?.id ?? null
}

function focusTab(room: Room, id: string): void {
  const s = room.tabs.getState()
  if (s.tabs.some((t) => t.id === id)) {
    if (s.activeGroupIndex !== 0) s.setActiveGroup(0)
    s.setActiveTab(id)
    return
  }
  const i = s.extraGroups.findIndex((g) => g.tabs.some((t) => t.id === id))
  if (i < 0) return
  s.setActiveGroup(i + 1)
  s.setActiveTabInGroup(i + 1, id)
}

function stateOf(key: string): DesktopState {
  return useDesktopModeStore.getState().desktops[key]?.state ?? emptyDesktopState()
}

export const defaultDockActions: DesktopDockActions = {
  activate(ctx, app) {
    const id = windowToActivate(app, focusedTabId(ctx.room.tabs.getState()))
    if (id) desktopDockActions().showWindow(ctx, id)
  },
  showWindow(ctx, id) {
    const ops = showWindowOps(stateOf(ctx.key), id)
    if (ops.length) void useDesktopModeStore.getState().apply(ctx.key, ops).catch(() => {})
    if (!id.startsWith('app:')) focusTab(ctx.room, id)
  },
  minimiseAll(ctx, app) {
    const ops: DesktopOp[] = app.windows.filter((w) => w.placed && !w.minimised).map((w) => ({ op: 'min', id: w.id, on: true }))
    if (ops.length) void useDesktopModeStore.getState().apply(ctx.key, ops).catch(() => {})
  },
}

let current: DesktopDockActions = defaultDockActions

/** The windows slice's own actions (tests: a fake). */
export function setDesktopDockActions(next: DesktopDockActions | null): void {
  current = next ?? defaultDockActions
}

export function desktopDockActions(): DesktopDockActions {
  return current
}
