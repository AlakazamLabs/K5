// The collapsed sidebar's opening and closing, in every view (Home and the
// Server view). Hidden (EdgePeek.tsx), nothing is drawn at the left and the
// zone is a strip at the window's left edge; as pictures (PicturesRail.tsx),
// the zone is the whole slim rail. The pointer resting in the zone slides the
// open sidebar over the page, and it goes again a moment after the pointer
// leaves it. This file is the rules, pure and on injected timers
// (peek-hooks.ts wires them to the DOM):
//
//   - Opening: the pointer rests in the edge zone for EDGE_DWELL_MS. Passing
//     through (in and out before that), or moving fast inside it, doesn't
//     open it. An entry from outside the window doesn't start the wait: the
//     pointer has to move slowly in the zone first, so a pointer that comes
//     in fast from another screen or app and stops there doesn't open it. A
//     drag and drop touching the edge (an agent, a file) opens it whatever
//     its entry. A pointer with a button held (a window or a split being
//     dragged, text being selected) never reaches these rules (EdgePeek).
//   - Staying: open while the pointer is over the zone or the panel, or
//     while something of it holds it (a menu of it, focus in it, a drag);
//     EDGE_CLOSE_MS after the last of those ends it closes, unless `busy`
//     (a resize of its edge, a press that started in it) says to wait.
//     Opened by hand (`show`: the touch handle, a click on the zone) it
//     stays until the pointer leaves it, or one of the below.
//   - A pick (an agent, a person, a Grok Bot: `picked`) with the pointer over
//     it leaves it open, so several can be looked at in turn; it goes when the
//     pointer does. Focus left on what was clicked doesn't keep it, and focus
//     going to the room neither keeps nor closes it. With the pointer
//     elsewhere (a key, ⌘K, a finger or pen, or it has left meanwhile) a pick
//     closes it at once.
//   - Esc and a click into the page close it at once (`close`; Esc not while a
//     menu of it is open: `dismiss`).

/** The zone's left edge, in from the window's: macOS's own resize edge takes
 *  the outermost pixels. Where the window's left edge is its screen's (in
 *  fullscreen, or put against that edge) the pointer stops at the window's
 *  first pixel, so there it starts at 0. */
export const EDGE_ZONE_INSET_PX = 2
/** The zone's width (CSS px), the window's full height. */
export const EDGE_ZONE_WIDTH_PX = 6
/** How long the pointer rests in the zone before the sidebar comes. */
export const EDGE_DWELL_MS = 100
/** How long after the pointer leaves it the sidebar goes. */
export const EDGE_CLOSE_MS = 280
/** While a `stay` question says the pointer is still where it belongs
 *  (somewhere the page hears nothing from), it is asked again this often. */
export const STAY_ASK_MS = 200
/** Faster than this (CSS px per ms) is moving, not resting. */
export const EDGE_REST_PX_PER_MS = 0.6
/** Above the room and its Desktop windows; below Home's layer (150), the
 *  call tile (160), Settings (200), menus and dialogs (lib/overlay-layers). */
export const EDGE_PEEK_Z = 140

export interface EdgePeekTimers {
  set: (fn: () => void, ms: number) => unknown
  clear: (handle: unknown) => void
}

const defaultTimers: EdgePeekTimers = {
  set: (fn, ms) => setTimeout(fn, ms),
  clear: (h) => clearTimeout(h as ReturnType<typeof setTimeout>),
}

/** A pointer position in CSS px (under the app zoom too), `t` in ms (an
 *  event's timeStamp). */
export interface EdgeSample {
  x: number
  y: number
  t: number
}

export interface EdgeEntry {
  /** The pointer came in from outside the window. */
  outside?: boolean
  /** A drag and drop (a file, an agent) touched the edge. */
  drag?: boolean
}

/** Where the window is: fullscreen, its left edge (`window.screenX`) and
 *  the left edge of the usable area of the screen it is on
 *  (`screen.availLeft`: above 0 with the Dock on the left, below 0 on a
 *  display to the left of the main one). */
export interface EdgePlace {
  fullscreen: boolean
  windowLeft: number
  screenLeft: number
}

/** The window's left edge is its screen's: the pointer can't pass it. */
export function atScreenEdge(p: EdgePlace): boolean {
  return p.fullscreen || Math.abs(p.windowLeft - p.screenLeft) <= 1
}

/** The zone's left edge for this window. */
export function edgeZoneLeft(p: EdgePlace): number {
  return atScreenEdge(p) ? 0 : EDGE_ZONE_INSET_PX
}

function speed(a: EdgeSample, b: EdgeSample): number {
  return Math.hypot(b.x - a.x, b.y - a.y) / Math.max(1, b.t - a.t)
}

/** This soon (ms) after a pick that leaves it open, the window losing focus is
 *  the picked page taking it (a Browser page is a window of its own). */
export const PICK_FOCUS_MS = 1000

/** The hold `show` sets. */
const MANUAL = 'manual'
/** A menu, popover, dialog or drag it opened (EdgePeek holds it). */
export const HOLD_CLAIM = 'claim'
/** Focus somewhere in it. */
export const HOLD_FOCUS = 'focus'

export class EdgePeekController {
  private isOpen = false
  private dwell: unknown = null
  private closing: unknown = null
  private inZone = false
  // Closed by hand (Esc, a click) with the pointer still in the zone: it
  // doesn't come back until the pointer has left the zone.
  private dismissedInZone = false
  private overPanel = false
  private readonly holds = new Set<string>()
  private last: EdgeSample | null = null
  private pickedAt: number | null = null
  private pressing = false
  private readonly timers: EdgePeekTimers
  private readonly busy: () => boolean
  // Asked when the close comes due: is the pointer still where it belongs,
  // where the page hears nothing from it? null: no question, it closes.
  private stay: (() => Promise<boolean> | null) | null = null
  private asking: object | null = null

  constructor(
    private readonly onChange: (open: boolean) => void,
    opts: { timers?: EdgePeekTimers; busy?: () => boolean } = {},
  ) {
    this.timers = opts.timers ?? defaultTimers
    this.busy = opts.busy ?? (() => false)
  }

  get open(): boolean {
    return this.isOpen
  }

  /** Something of it holds it open (a menu, focus in it, a drag); not the
   *  hand's own hold, which Esc and the window losing focus end. */
  get held(): boolean {
    for (const k of this.holds) if (k !== MANUAL) return true
    return false
  }

  zoneEnter(s: EdgeSample, entry: EdgeEntry = {}): void {
    this.inZone = true
    this.dismissedInZone = false
    this.last = s
    if (this.isOpen) return this.settle()
    // From outside the window: wait for a slow move in the zone.
    if (entry.outside && !entry.drag) return
    this.startDwell()
  }

  zoneMove(s: EdgeSample): void {
    if (!this.inZone) return
    const prev = this.last
    this.last = s
    if (this.isOpen || this.dismissedInZone) return
    if (prev && speed(prev, s) > EDGE_REST_PX_PER_MS) {
      // Moving, not resting: the wait starts again once it slows.
      this.stopDwell()
      return
    }
    if (this.dwell === null) this.startDwell()
  }

  /** The pointer left the zone (a finger never enters it): the hand's hold
   *  ends; moving on into the panel keeps it open there. */
  zoneLeave(): void {
    this.inZone = false
    this.dismissedInZone = false
    this.last = null
    this.holds.delete(MANUAL)
    this.stopDwell()
    this.settle()
  }

  panelEnter(): void {
    this.overPanel = true
    this.settle()
  }

  /** The pointer (not a finger) left the panel: the hand's hold ends too. */
  panelLeave(): void {
    this.overPanel = false
    this.holds.delete(MANUAL)
    this.settle()
  }

  hold(key: string, on: boolean): void {
    if (on) this.holds.add(key)
    else this.holds.delete(key)
    this.settle()
  }

  /** Open now, by hand (the touch handle, a click on the zone): it holds
   *  itself open, as no pointer may be over it to keep it. */
  show(): void {
    this.stopDwell()
    this.dismissedInZone = false
    this.holds.add(MANUAL)
    this.setOpen(true)
  }

  /** Open because of `key` (focus came into it): held as long as it is. */
  openFor(key: string): void {
    this.stopDwell()
    this.holds.add(key)
    this.setOpen(true)
  }

  /** A press in the zone, before it opened: it doesn't open under it. Let go
   *  with the pointer still resting there, the wait starts again. */
  pressed(): void {
    this.pressing = true
    this.stopDwell()
  }

  released(): void {
    if (!this.pressing) return
    this.pressing = false
    if (this.inZone && !this.isOpen && !this.dismissedInZone) this.startDwell()
  }

  /** An agent was picked. `mouse`: the last press wasn't a finger's or a
   *  pen's. Over it, a mouse keeps it open, and nothing else does. */
  picked(mouse = true, now = performance.now()): void {
    if (!this.isOpen) return
    if (!mouse || !(this.overPanel || this.inZone)) return this.close()
    this.pickedAt = now
    this.holds.delete(HOLD_FOCUS)
    this.holds.delete(MANUAL)
  }

  /** The window lost focus: to another app, as Esc; to the page just picked,
   *  nothing. */
  windowBlurred(now = performance.now()): void {
    if (this.pickedAt !== null && now - this.pickedAt < PICK_FOCUS_MS && (this.overPanel || this.inZone)) return
    this.dismiss()
  }

  /** Close now (a click into the page, a pick from elsewhere). */
  close(): void {
    this.stopDwell()
    this.stopClosing()
    this.overPanel = false
    this.holds.delete(MANUAL)
    this.dismissedInZone = true
    this.setOpen(false)
  }

  /** Esc, or the window losing focus: close, unless a menu, popover or
   *  dialog of it is open (Esc is theirs first). Focus in it doesn't keep
   *  it: Esc from the keyboard closes it and focus goes back. */
  dismiss(): boolean {
    if (!this.isOpen || this.holds.has(HOLD_CLAIM)) return false
    this.close()
    return true
  }

  dispose(): void {
    this.stopDwell()
    this.stopClosing()
  }

  /** The question asked before it closes on its own (see `stay`). It may
   *  answer null for "no question now". A failed answer closes it. */
  setStay(fn: (() => Promise<boolean> | null) | null): void {
    this.stay = fn
  }

  private setOpen(open: boolean): void {
    if (this.isOpen === open) return
    this.isOpen = open
    this.onChange(open)
    this.settle()
  }

  private startDwell(): void {
    this.stopDwell()
    if (this.pressing) return
    this.dwell = this.timers.set(() => {
      this.dwell = null
      if (this.inZone) this.setOpen(true)
    }, EDGE_DWELL_MS)
  }

  private stopDwell(): void {
    if (this.dwell !== null) this.timers.clear(this.dwell)
    this.dwell = null
  }

  private stopClosing(): void {
    if (this.closing !== null) this.timers.clear(this.closing)
    this.closing = null
    this.asking = null
  }

  private kept(): boolean {
    return this.inZone || this.overPanel || this.holds.size > 0
  }

  /** Open with nothing keeping it: close after EDGE_CLOSE_MS (again later
   *  while busy). Kept: no close waiting. */
  private settle(): void {
    if (!this.isOpen || this.kept()) return this.stopClosing()
    if (this.closing !== null || this.asking !== null) return
    this.closing = this.timers.set(() => this.closeDue(), EDGE_CLOSE_MS)
  }

  /** The close came due: close, unless `stay` says the pointer is still
   *  where it belongs; then ask again in STAY_ASK_MS, only while it says so. */
  private closeDue(): void {
    this.closing = null
    if (!this.isOpen || this.kept()) return
    if (this.busy()) return this.settle()
    const asked = this.stay?.() ?? null
    if (!asked) return this.setOpen(false)
    const token = {}
    this.asking = token
    const answer = (yes: boolean): void => {
      if (this.asking !== token) return
      this.asking = null
      if (!this.isOpen || this.kept()) return
      if (yes) this.closing = this.timers.set(() => this.closeDue(), STAY_ASK_MS)
      else this.setOpen(false)
    }
    asked.then(answer, () => answer(false))
  }
}
