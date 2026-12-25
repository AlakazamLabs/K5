// Desktop mode: what a person does to windows (the title bar, the dock and
// the keys all come here). Shared structure goes to the daemon as ops;
// stacking and focus stay on this client (`stores/desktop-stacking.ts`).
//
//   - A tab's window takes focus through the tabs store's own setters, so
//     keyboard, unread and the active viewer follow the focused window.
//   - A window this person opens gets a place beside their focused window
//     (never on top of it), goes on top here, and takes focus.
//   - Nothing an agent does comes through here: agents never move, raise
//     or focus windows.
//
// The dock's `activate`, `showWindow` and `minimiseAll` have the dock's
// action shape, so the bottom bar can use these in place of its defaults.

import type { Room } from '@/stores/room'
import type { TabsState } from '@/stores/tabs'
import { useDesktopModeStore } from '@/stores/desktop-mode'
import { useDesktopStackingStore } from '@/stores/desktop-stacking'
import { desktopWindowOf } from './apply-ops'
import type { DockApp } from './dock-model'
import { cascadePx, pxToRect, windowPx, type Px } from './geometry'
import { slotForKey, type DesktopKeyAction } from './snap'
import { redirectHiddenSession } from './desktop-sessions'
import { emptyDesktopState, type DesktopOp, type DesktopRect, type DesktopSlot, type DesktopState } from './types'

export interface WindowActionContext {
  room: Room
  /** The store key (`desktopKey(scope.id, layoutKey)`). */
  key: string
  /** The last word on what is sent (narrow: no geometry, `withoutGeometry`). */
  keep?: (ops: DesktopOp[]) => DesktopOp[]
}

/** The ops that change where a window sits or how big it is. */
const GEOMETRY_OPS: ReadonlySet<DesktopOp['op']> = new Set(['place', 'move', 'slot'])

/** Everything but geometry: narrow mode's gate, so a window drawn full size
 *  there never writes that size (or a slot) into the shared layout. */
export function withoutGeometry(ops: DesktopOp[]): DesktopOp[] {
  return ops.filter((o) => !GEOMETRY_OPS.has(o.op))
}

/** The work area's size per store key, as the canvas last measured it. */
const areas = new Map<string, { w: number; h: number }>()

export function setDesktopArea(key: string, w: number, h: number): void {
  areas.set(key, { w, h })
}

export function desktopArea(key: string): { w: number; h: number } | null {
  const a = areas.get(key)
  return a && a.w > 0 && a.h > 0 ? a : null
}

function stateOf(key: string): DesktopState {
  return useDesktopModeStore.getState().desktops[key]?.state ?? emptyDesktopState()
}

function send(ctx: WindowActionContext, ops: DesktopOp[]): void {
  const out = ctx.keep ? ctx.keep(ops) : ops
  if (out.length) void useDesktopModeStore.getState().apply(ctx.key, out).catch(() => {})
}

/** Which column holds a tab: 0 for the main strip, 1.. for split columns,
 *  -1 when none. */
export function columnOf(s: Pick<TabsState, 'tabs' | 'extraGroups'>, id: string): number {
  if (s.tabs.some((t) => t.id === id)) return 0
  const i = s.extraGroups.findIndex((g) => g.tabs.some((t) => t.id === id))
  return i < 0 ? -1 : i + 1
}

/** Make a tab the active tab of its column and that column the active one. */
export function focusTab(room: Room, id: string): void {
  const s = room.tabs.getState()
  const col = columnOf(s, id)
  if (col < 0) return
  if (s.activeGroupIndex !== col) s.setActiveGroup(col)
  if (col === 0) s.setActiveTab(id)
  else s.setActiveTabInGroup(col, id)
}

/** The focused window's pixels on this screen (null when none shows). */
function focusedPx(key: string): Px | null {
  const area = desktopArea(key)
  const focused = useDesktopStackingStore.getState().get(key).focused
  const entry = focused ? desktopWindowOf(stateOf(key), focused) : undefined
  if (!area || !entry || entry.min) return null
  return windowPx(entry, area.w, area.h)
}

/** The ops that put a window up: a place beside the focused window for a
 *  new one, `min` off for a minimised one, nothing for one already up. */
export function openOps(key: string, id: string): DesktopOp[] {
  const entry = desktopWindowOf(stateOf(key), id)
  if (entry) return entry.min ? [{ op: 'min', id, on: false }] : []
  const area = desktopArea(key) ?? { w: 1200, h: 800 }
  return [{ op: 'place', id, r: pxToRect(cascadePx(focusedPx(key), area.w, area.h), area.w, area.h) }]
}

/** Bring one window up for this person: placed or restored as needed, on
 *  top here, focused. A session that lives in the Chat window (both
 *  switches on) brings the Chat window up showing it instead, and its own
 *  saved window is left as it is (`desktop-sessions.ts`). */
export function showWindow(ctx: WindowActionContext, id: string): void {
  if (redirectHiddenSession(ctx.key, id)) return
  send(ctx, openOps(ctx.key, id))
  useDesktopStackingStore.getState().openOnTop(ctx.key, id)
  if (!id.startsWith('app:')) focusTab(ctx.room, id)
}

/** A click on a window: on top here and focused (no op: stacking is
 *  this client's). */
export function focusWindow(ctx: WindowActionContext, id: string): void {
  const stack = useDesktopStackingStore.getState()
  const cur = stack.get(ctx.key)
  if (cur.focused !== id || cur.order[cur.order.length - 1] !== id) stack.raise(ctx.key, id)
  if (!id.startsWith('app:')) focusTab(ctx.room, id)
}

/** The topmost window still up, other than `except`. */
function topmostUp(key: string, except: string): string | null {
  const state = stateOf(key)
  const order = useDesktopStackingStore.getState().get(key).order
  for (let i = order.length - 1; i >= 0; i--) {
    const e = desktopWindowOf(state, order[i])
    if (order[i] !== except && e && !e.min) return order[i]
  }
  return null
}

/** Focus moves to the next window up after `id` leaves the desktop. */
function passFocus(ctx: WindowActionContext, id: string): void {
  const stack = useDesktopStackingStore.getState()
  if (stack.get(ctx.key).focused !== id) return
  const next = topmostUp(ctx.key, id)
  if (next) focusWindow(ctx, next)
  else stack.blur(ctx.key)
}

export function minimiseWindow(ctx: WindowActionContext, id: string): void {
  // The copy updates before the send resolves, so focus passes to a window
  // that is still up.
  send(ctx, [{ op: 'min', id, on: true }])
  passFocus(ctx, id)
}

/** Fill the work area, or back to the free rect. */
export function toggleFill(ctx: WindowActionContext, id: string): void {
  const entry = desktopWindowOf(stateOf(ctx.key), id)
  if (!entry) return
  send(ctx, [{ op: 'slot', id, slot: entry.slot === 'max' ? null : 'max' }])
}

/** Snap into a slot, or back to the free size with `null`. */
export function snapWindow(ctx: WindowActionContext, id: string, slot: DesktopSlot | null): void {
  const entry = desktopWindowOf(stateOf(ctx.key), id)
  if (!entry || (entry.slot ?? null) === slot) return
  send(ctx, [{ op: 'slot', id, slot }])
}

/** A snap key on the focused window: the slot (again: its free size), or
 *  `restore`: back to its free size, or minimised when already free. */
export function snapFocused(ctx: WindowActionContext, action: DesktopKeyAction): boolean {
  const id = useDesktopStackingStore.getState().get(ctx.key).focused
  const entry = id ? desktopWindowOf(stateOf(ctx.key), id) : undefined
  if (!id || !entry || entry.min) return false
  if (action === 'restore') {
    if (entry.slot) snapWindow(ctx, id, null)
    else minimiseWindow(ctx, id)
  } else {
    snapWindow(ctx, id, slotForKey(action, entry.slot))
  }
  return true
}

/** A drag or a resize ended: the window's new free rect. */
export function placeWindow(ctx: WindowActionContext, id: string, r: DesktopRect): void {
  send(ctx, [{ op: 'move', id, r }])
}

/** Close a tab's window: the tab closes as from its strip, and the layout
 *  forgets the window. */
export function closeWindow(ctx: WindowActionContext, id: string): void {
  send(ctx, [{ op: 'forget', id }])
  passFocus(ctx, id)
  const s = ctx.room.tabs.getState()
  const col = columnOf(s, id)
  if (col === 0) s.removeTab(id)
  else if (col > 0) s.removeTabFromGroup(col, id)
}

/** The dock's click: the app's window highest in this client's stack comes
 *  forward; else its most recent minimised one comes back; else one waiting
 *  in the background opens. */
export function activate(ctx: WindowActionContext, app: DockApp): void {
  const order = useDesktopStackingStore.getState().get(ctx.key).order
  const rank = (id: string): number => order.indexOf(id)
  const byRank = (a: { id: string }, b: { id: string }): number => rank(b.id) - rank(a.id)
  const open = app.windows.filter((w) => w.placed && !w.minimised).sort(byRank)
  const mins = app.windows.filter((w) => w.minimised).sort(byRank)
  const id = open[0]?.id ?? mins[0]?.id ?? app.windows.find((w) => !w.placed)?.id
  if (id) showWindow(ctx, id)
}

/** Every open window of the app goes into its dock icon. */
export function minimiseAll(ctx: WindowActionContext, app: DockApp): void {
  const ids = app.windows.filter((w) => w.placed && !w.minimised).map((w) => w.id)
  send(ctx, ids.map((id) => ({ op: 'min' as const, id, on: true })))
  for (const id of ids) passFocus(ctx, id)
}

/** The dock's actions, in the dock's shape. */
export const windowDockActions = { activate, showWindow, minimiseAll }
