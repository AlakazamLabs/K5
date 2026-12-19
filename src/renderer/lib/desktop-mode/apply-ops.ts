// Desktop mode: the rules for applying ops to the shared layout, pure. The
// client runs them for its optimistic copy (and, until the daemon's store
// lands, as the in-memory backend); the daemon applies the same rules, so
// both agree on the result.
//
// - A bad op (a bad id, a rect that isn't four finite numbers with a
//   positive width and height, an unknown slot) is dropped, never half
//   applied. The daemon refuses the whole request with 400 instead.
// - Rects are clamped: w and h into [minFraction, 1], then x into [0, 1 - w]
//   and y into [0, 1 - h].
// - `move`, `slot` and `min` on a window with no entry do nothing: only
//   `place` creates one (a window an agent opened stays in the background).
//   `place` on a window that has one moves only its free rect.
// - A new window past the cap is dropped.

import {
  DESKTOP_LIMITS,
  DESKTOP_SLOTS,
  type DesktopOp,
  type DesktopRect,
  type DesktopSlot,
  type DesktopState,
  type DesktopWindow,
} from './types'

// eslint-disable-next-line no-control-regex -- control characters are what it refuses
const CONTROL = /[\u0000-\u001f\u007f]/

/** Names an object's own lookups could mistake for a window (the daemon
 *  refuses them too). */
const RESERVED_IDS: ReadonlySet<string> = new Set(['__proto__', 'constructor', 'prototype'])

/** A window id the daemon accepts. */
export function isDesktopWindowId(id: unknown): id is string {
  if (typeof id !== 'string' || id.length === 0 || CONTROL.test(id) || RESERVED_IDS.has(id)) return false
  return new TextEncoder().encode(id).length <= DESKTOP_LIMITS.idBytes
}

/** The window's own entry; never something from the object's prototype
 *  (`toString`, …). */
export function desktopWindowOf(state: DesktopState, id: string): DesktopWindow | undefined {
  return Object.hasOwn(state.windows, id) ? state.windows[id] : undefined
}

function clamp(v: number, lo: number, hi: number): number {
  return Math.min(hi, Math.max(lo, v))
}

/** Four finite numbers with a positive width and height, clamped (as the
 *  daemon's `clean_rect`): w and h into [min, 1], then x into [0, 1 - w]
 *  and y into [0, 1 - h], so the top-left stays inside; never -0. Else
 *  null. */
export function cleanDesktopRect(r: unknown): DesktopRect | null {
  if (!Array.isArray(r) || r.length !== 4) return null
  const [x, y, w, h] = r as unknown[]
  if (![x, y, w, h].every((n) => typeof n === 'number' && Number.isFinite(n))) return null
  if ((w as number) <= 0 || (h as number) <= 0) return null
  const min = DESKTOP_LIMITS.minFraction
  const cw = clamp(w as number, min, 1)
  const ch = clamp(h as number, min, 1)
  // `+ 0` turns -0 into 0.
  return [clamp(x as number, 0, 1 - cw) + 0, clamp(y as number, 0, 1 - ch) + 0, cw, ch]
}

function isSlot(s: unknown): s is DesktopSlot {
  return typeof s === 'string' && (DESKTOP_SLOTS as readonly string[]).includes(s)
}

/** `win` without `key` (no unused bindings for the dropped field). */
function without(win: DesktopWindow, key: 'slot' | 'min'): DesktopWindow {
  const out: DesktopWindow = { ...win }
  delete (out as { slot?: unknown; min?: unknown })[key]
  return out
}

function withWindow(state: DesktopState, id: string, win: DesktopWindow): DesktopState {
  return { ...state, windows: { ...state.windows, [id]: win } }
}

/** One op on `state`; the same object back when the op changes nothing. */
export function applyDesktopOp(state: DesktopState, op: DesktopOp): DesktopState {
  if (op.op === 'pin') {
    const on = op.on === true
    return state.dockPinned === on ? state : { ...state, dockPinned: on }
  }
  if (!isDesktopWindowId(op.id)) return state
  const cur = desktopWindowOf(state, op.id)
  switch (op.op) {
    case 'place': {
      const r = cleanDesktopRect(op.r)
      if (!r) return state
      if (!cur && Object.keys(state.windows).length >= DESKTOP_LIMITS.windows) return state
      // On a window that has one, only the free rect moves (its snap and
      // minimise stay), as the daemon.
      return withWindow(state, op.id, cur ? { ...cur, r } : { r })
    }
    case 'move': {
      const r = cleanDesktopRect(op.r)
      if (!cur || !r) return state
      return withWindow(state, op.id, { ...without(cur, 'slot'), r })
    }
    case 'slot': {
      if (!cur) return state
      if (op.slot === null) {
        if (!cur.slot) return state
        return withWindow(state, op.id, without(cur, 'slot'))
      }
      if (!isSlot(op.slot) || cur.slot === op.slot) return state
      return withWindow(state, op.id, { ...cur, slot: op.slot })
    }
    case 'min': {
      if (!cur) return state
      const on = op.on === true
      if (!!cur.min === on) return state
      if (on) return withWindow(state, op.id, { ...cur, min: true })
      return withWindow(state, op.id, without(cur, 'min'))
    }
    case 'forget': {
      if (!cur) return state
      const windows = { ...state.windows }
      delete windows[op.id]
      return { ...state, windows }
    }
    default:
      return state
  }
}

/** A list of ops in order. At most `DESKTOP_LIMITS.ops` are applied. */
export function applyDesktopOps(state: DesktopState, ops: readonly DesktopOp[]): DesktopState {
  let next = state
  for (const op of ops.slice(0, DESKTOP_LIMITS.ops)) next = applyDesktopOp(next, op)
  return next
}
