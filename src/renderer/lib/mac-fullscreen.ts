// macOS full screen, as the system says it (Tauri's `isFullscreen()` on this
// window, never the window's size: a Mac with a notch, or with the menu bar
// always shown, makes a size guess wrong either way). macOS takes the window
// buttons away in full screen, so their room goes too:
//
//   - outside Desktop mode, the bars' spacer (`.k2-stoplight-spacer`, the
//     brief and ticket windows' `.k2-stoplight-spacer-brief`) takes no room
//     and the bar's items glide back to its normal start padding;
//   - in Desktop mode, the buttons' strip goes and the sidebar's tile and the
//     desktop take the window's top (DesktopMode/desktop-lights.css).
//
// One attribute on <html> (`data-mac-fullscreen`), set here; the stylesheets
// do the rest. Read at start (index.tsx, in every window, before any page),
// and again on every resize, on the window's own resized event and on focus
// changes; no polling. The rule: the buttons may never lie on an item; an
// empty gap for a moment is fine.
//
//   - Entering: the room goes only once the system says full screen (the
//     buttons are gone by then), gliding. On a real Mac that answer comes
//     after the page's last resize, as macOS's move ends: the window's own
//     resized event (tao sends one from windowDidEnterFullScreen, its answer
//     already true) asks then.
//   - Leaving: at the first sign the room comes back at once, with no
//     glide, before the buttons do. The first sign is the app's own word
//     that macOS is about to leave full screen (`mac-fullscreen-move`,
//     "will-exit", sent to this window only from NSWindowWillExitFullScreen
//     by commands/traffic_lights.rs): macOS draws the buttons before the
//     page's first resize. An older app without it: the first page resize
//     while settled in full screen. Answers that still say full screen are then held until
//     the last look; only if it still says so then (a split view resized
//     inside full screen) does the room go again.
//   - "will-enter" changes nothing yet (the buttons are still there); it
//     starts the looks, so the bar moves as early as is right.
//   - After a resize the answer is asked again at growing gaps
//     (SETTLE_ASK_MS after the last one; a new resize starts them over;
//     nothing runs otherwise).
//
// macOS only: Linux draws its own buttons and Windows keeps its place, in
// full screen too. An ordinary zoomed (maximised) window keeps its buttons,
// and a page or video in HTML full screen (fullscreenchange) isn't this.

import { create } from 'zustand'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { getDesktopChrome } from '@/lib/desktop-chrome'

export const MAC_FULLSCREEN_ATTR = 'data-mac-fullscreen'
/** After the last resize, ask again this long after it (ms): macOS's move
 *  takes about 0.5 to 1 s, longer on a slow machine. */
export const SETTLE_ASK_MS = [100, 250, 500, 1000, 1500, 2500] as const
/** Set for a frame while the room comes back at once (no glide). */
export const MAC_FULLSCREEN_SNAP_ATTR = 'data-mac-fullscreen-snap'
/** In full screen at least this long (ms) before a resize reads as leaving:
 *  entering's own last resizes come before the answer turns true. */
export const SETTLED_ON_MS = 1000
/** The app's word that macOS is about to move this window into or out of
 *  full screen (payload "will-enter" or "will-exit"). */
export const FULLSCREEN_MOVE_EVENT = 'mac-fullscreen-move'

/** `on`: in macOS full screen. `moving`: macOS is moving the window into
 *  or out of it (from the app's word or the first sign, until the answer
 *  settles): the window's buttons must stay (desktop-mode/window-buttons). */
export const useMacFullscreenStore = create<{ on: boolean; moving: boolean }>(() => ({ on: false, moving: false }))
/** On <html> while moving into or out of full screen. */
export const MAC_FULLSCREEN_MOVING_ATTR = 'data-mac-fullscreen-moving'

function setMoving(moving: boolean): void {
  if (useMacFullscreenStore.getState().moving === moving) return
  useMacFullscreenStore.setState({ moving })
  if (typeof document !== 'undefined') document.documentElement.toggleAttribute(MAC_FULLSCREEN_MOVING_ATTR, moving)
}

/** React: this window is in macOS full screen. */
export function useMacFullscreen(): boolean {
  return useMacFullscreenStore((s) => s.on)
}

let onSince = 0

/** The answer changed: the store and <html> follow, once. */
export function setMacFullscreen(on: boolean): void {
  if (useMacFullscreenStore.getState().on === on) return
  if (on) onSince = Date.now()
  useMacFullscreenStore.setState({ on })
  if (typeof document !== 'undefined') document.documentElement.toggleAttribute(MAC_FULLSCREEN_ATTR, on)
}

/** The room back at once, with no glide (leaving). */
function snapBack(): void {
  if (typeof document === 'undefined') return setMacFullscreen(false)
  const root = document.documentElement
  root.setAttribute(MAC_FULLSCREEN_SNAP_ATTR, '')
  setMacFullscreen(false)
  const later = (fn: () => void): unknown => (typeof requestAnimationFrame === 'function' ? requestAnimationFrame(fn) : setTimeout(fn, 16))
  later(() => later(() => root.removeAttribute(MAC_FULLSCREEN_SNAP_ATTR)))
}

let stop: (() => void) | null = null

/** Start following this window's full screen (macOS app only; a no-op
 *  elsewhere and when already started). Each part that draws the buttons'
 *  room starts it, so every window that has one follows. */
export function startMacFullscreenWatch(): void {
  if (stop || typeof window === 'undefined') return
  if (!getDesktopChrome().trafficLightSpacer) return
  let asked = 0
  let told = false
  const refused = (e: unknown): void => {
    if (told || !import.meta.env?.DEV) return
    told = true
    console.warn('[mac-fullscreen] the window would not say whether it is full screen', e)
  }
  // Leaving, as far as the page can tell: "full screen" answers wait for the
  // last look.
  let leaving = false
  const read = (last = false): void => {
    const n = ++asked
    let answer: Promise<boolean>
    try {
      answer = getCurrentWindow().isFullscreen()
    } catch (e) {
      refused(e)
      return
    }
    // Only the latest question's answer counts (resizes come in bursts).
    void answer.then((on) => {
      if (n !== asked) return
      if (on === true && leaving && !last) return
      // Settled: entered (true) or left (false), or the last look. A look
      // while nothing is moving changes nothing of this.
      if (leaving || on === true || last) setMoving(false)
      leaving = false
      setMacFullscreen(on === true)
    }).catch(refused)
  }
  const ask = (): void => read()
  // Ask now, and again at growing gaps (a new call starts them over).
  let later: ReturnType<typeof setTimeout>[] = []
  const settleAsk = (): void => {
    read()
    for (const t of later) clearTimeout(t)
    later = SETTLE_ASK_MS.map((ms, i) => setTimeout(() => read(i === SETTLE_ASK_MS.length - 1), ms))
  }
  const leave = (): void => {
    if (leaving || !useMacFullscreenStore.getState().on) return
    leaving = true
    setMoving(true)
    snapBack()
  }
  // A page resize: settled in full screen, it is the first sign of leaving
  // (an app that doesn't send its own word).
  const resized = (): void => {
    if (useMacFullscreenStore.getState().on && Date.now() - onSince >= SETTLED_ON_MS) leave()
    settleAsk()
  }
  // The app's own word, before macOS moves the window. A cancelled or failed
  // exit: the last look still says full screen, and the room goes again.
  const moving = (what: unknown): void => {
    if (what === 'will-exit') leave()
    else if (what === 'will-enter' && !useMacFullscreenStore.getState().on) setMoving(true)
    settleAsk()
  }
  window.addEventListener('resize', resized)
  window.addEventListener('focus', ask)
  window.addEventListener('blur', ask)
  // The window's own resized event (tao sends one as macOS's full screen
  // move ends, in and out, its answer already the new one).
  // And the app's word about a move, on this window only.
  const offs: Array<() => void> = []
  let stopped = false
  const keep = (p: Promise<() => void>): void => {
    void p
      .then((off) => {
        if (stopped) off()
        else offs.push(off)
      })
      .catch(refused)
  }
  try {
    const win = getCurrentWindow()
    keep(win.onResized(settleAsk))
    keep(win.listen<string>(FULLSCREEN_MOVE_EVENT, (e) => moving(e.payload)))
  } catch (e) {
    refused(e)
  }
  stop = () => {
    stopped = true
    window.removeEventListener('resize', resized)
    window.removeEventListener('focus', ask)
    window.removeEventListener('blur', ask)
    for (const t of later) clearTimeout(t)
    for (const off of offs.splice(0)) off()
  }
  read()
}

/** Tests: stop following and forget the answer. */
export function __resetMacFullscreenForTests(): void {
  stop?.()
  stop = null
  onSince = 0
  useMacFullscreenStore.setState({ on: false, moving: false })
  if (typeof document !== 'undefined') {
    document.documentElement.removeAttribute(MAC_FULLSCREEN_ATTR)
    document.documentElement.removeAttribute(MAC_FULLSCREEN_SNAP_ATTR)
    document.documentElement.removeAttribute(MAC_FULLSCREEN_MOVING_ATTR)
  }
}
