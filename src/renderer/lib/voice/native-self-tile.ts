// Your picture in your own call tile (0.47.8, part of Instant self-view, the
// Mac app): while Rust says the self-view is up in-tile (`self-view:state`
// `tile`), your camera's tile keeps its box, edge, ring and chips but opens
// no sink, and this tells Rust where its picture is, so the native view
// (src-tauri native_voice/self_view_mac_tile.rs) sits there, drawn by macOS
// straight from the camera. After the phone app's `nativeSelfView.ts`.
//
// The rect is the tile's picture box (`video-tile-media`), in window px of
// this webview (getBoundingClientRect: the app zoom is CSS zoom, already in
// it), clipped by every ancestor that clips or scrolls and by the window.
// The radius is the box's own, in CSS px, times the app zoom. The holes are
// what the page draws over the picture (elements marked
// `data-native-self-hole`: the name chip, the time chip) and what covers it
// (the overlay arbiter's claims: menus, popovers, toasts, dialogs); a claim
// over the whole window hides the view. Rust makes the holes disjoint.
//
// Sent on the next animation frame after anything that can move it (its
// box or its parent resizing, the window resizing, a scroll anywhere, a
// claim, the page shown again), every frame while a layout animation or a
// drag holds a claim, and every SELF_TILE_POLL_MS for moves nothing reports.
// A rect that hasn't changed isn't sent again. Hidden while the camera
// isn't live, the page is hidden, on unmount and when another tile takes
// over (one tile draws your picture: the last one mounted).

import { useEffect, type RefObject } from 'react'
import { appZoom, boxScale } from '@/lib/app-zoom'
import { claimCovers, overlayClaims, subscribeOverlayClaims, type OverlayClaim, type OverlayRect } from '@/lib/browser-overlay'
import { sendTileFrame } from './native-self-view'

/** How often the rect is checked for a move nothing reports. */
export const SELF_TILE_POLL_MS = 500

export interface TileHole {
  x: number
  y: number
  w: number
  h: number
  radius: number
}

/** What Rust takes (`TileFrame`): numbers only. */
export interface TileFrame {
  visible: boolean
  x: number
  y: number
  w: number
  h: number
  radius: number
  holes: TileHole[]
  scale: number
}

export const HIDDEN_TILE: TileFrame = { visible: false, x: 0, y: 0, w: 0, h: 0, radius: 0, holes: [], scale: 0 }

export interface Box {
  left: number
  top: number
  width: number
  height: number
}

const half = (v: number): number => Math.round(v * 2) / 2

/** `a` inside `b`, or null when nothing is left. */
export function clipBox(a: Box, b: Box): Box | null {
  const left = Math.max(a.left, b.left)
  const top = Math.max(a.top, b.top)
  const right = Math.min(a.left + a.width, b.left + b.width)
  const bottom = Math.min(a.top + a.height, b.top + b.height)
  return right > left && bottom > top ? { left, top, width: right - left, height: bottom - top } : null
}

/** A CSS length (`12px`, `12px 8px`) as its first number, 0 otherwise. */
export function cssPx(v: string | null | undefined): number {
  const n = Number.parseFloat(v ?? '')
  return Number.isFinite(n) && n > 0 ? n : 0
}

/** Claims that hide the view (over the whole window) or cut a hole: real
 *  overlays only, never a layout animation or a drag (those only move it). */
export function coveringKind(c: OverlayClaim): boolean {
  return c.kind === 'modal' || c.kind === 'menu' || c.kind === 'popover' || c.kind === 'toast'
}

export function moving(claims: readonly OverlayClaim[]): boolean {
  return claims.some((c) => c.kind === 'motion' || c.kind === 'drag')
}

export interface TileInputs {
  /** The picture box. */
  box: Box
  /** The boxes of every ancestor that clips or scrolls, and the window's. */
  clips: Box[]
  /** The picture box's radius in CSS px. */
  radiusCss: number
  zoom: number
  /** What the page draws over the picture: its box and radius in CSS px. */
  chips: Array<{ box: Box; radiusCss: number }>
  /** The overlay claims over it (already the covering ones). */
  claims: OverlayRect[]
  /** A claim covers the whole window. */
  fullscreen: boolean
  scale: number
}

/** The frame for those inputs: hidden when covered or clipped away. */
export function tileFrame(i: TileInputs): TileFrame {
  if (i.fullscreen) return HIDDEN_TILE
  let r: Box | null = i.box
  for (const c of i.clips) {
    r = r && clipBox(r, c)
  }
  if (!r) return HIDDEN_TILE
  const z = i.zoom > 0 ? i.zoom : 1
  const holes: TileHole[] = [
    ...i.chips.map((c) => ({ x: half(c.box.left), y: half(c.box.top), w: half(c.box.width), h: half(c.box.height), radius: half(c.radiusCss * z) })),
    ...i.claims.map((c) => ({ x: half(c.x), y: half(c.y), w: half(c.width), h: half(c.height), radius: 0 })),
  ].filter((h) => h.w > 0 && h.h > 0)
  return {
    visible: true,
    x: half(r.left),
    y: half(r.top),
    w: half(r.width),
    h: half(r.height),
    radius: half(i.radiusCss * z),
    holes,
    scale: i.scale > 0 ? i.scale : 1,
  }
}

/** Same place, same holes. */
export function sameTileFrame(a: TileFrame | null, b: TileFrame): boolean {
  if (!a || a.visible !== b.visible) return false
  if (!a.visible) return true
  return (
    a.x === b.x &&
    a.y === b.y &&
    a.w === b.w &&
    a.h === b.h &&
    a.radius === b.radius &&
    a.scale === b.scale &&
    a.holes.length === b.holes.length &&
    a.holes.every((h, i) => {
      const o = b.holes[i]
      return h.x === o.x && h.y === o.y && h.w === o.w && h.h === o.h && h.radius === o.radius
    })
  )
}

function boxOf(el: Element): Box {
  const r = el.getBoundingClientRect()
  return { left: r.left, top: r.top, width: r.width, height: r.height }
}

/** A measured box in window px: under the app zoom WebKit 26+ already
 *  reports window px (`boxScale()` is the zoom: factor 1), WebKit 17/18 CSS
 *  px (`boxScale()` 1: factor the zoom). */
export function toWindowPx(b: Box, factor: number): Box {
  return factor === 1 ? b : { left: b.left * factor, top: b.top * factor, width: b.width * factor, height: b.height * factor }
}

/** Every ancestor that clips or scrolls `el`, as measured: only ones with a
 *  box of their own (a `display: contents` one has none), up to and
 *  including a `position: fixed` one (past it, only the window clips; the
 *  caller adds the window). */
export function clipsOf(el: Element, win: Window = window): Box[] {
  const out: Box[] = []
  const clips = (v: string): boolean => v !== '' && v !== 'visible'
  for (let node: Element | null = el; node; node = node.parentElement) {
    const s = win.getComputedStyle(node)
    if (node !== el && s.display !== 'contents' && (clips(s.overflowX) || clips(s.overflowY) || clips(s.overflow))) out.push(boxOf(node))
    if (s.position === 'fixed') break
  }
  return out
}

/** Hidden by style: `visibility: hidden` (inherited), or an ancestor (up to
 *  `upTo`, inclusive) that draws at opacity 0. */
export function hiddenByStyle(el: Element, upTo: Element | null, win: Window = window): boolean {
  if (win.getComputedStyle(el).visibility === 'hidden') return true
  for (let node: Element | null = el; node; node = node.parentElement) {
    if (Number.parseFloat(win.getComputedStyle(node).opacity) === 0) return true
    if (node === upTo) break
  }
  return false
}

/** The topmost element at a point in window px (what the person sees there),
 *  or null where the engine can't say. */
export type HitTest = (x: number, y: number) => Element | null

const hitInWindow: HitTest = (x, y) => (typeof document !== 'undefined' && typeof document.elementFromPoint === 'function' ? document.elementFromPoint(x, y) : null)

/** The frame for the picture box `media` (inside the tile `tile`) now. What
 *  draws over the picture is looked for in the tile's surface: its nearest
 *  `[data-native-self-scope]` (the floating tile's buttons and badges sit
 *  beside the tile), else the tile. */
export function measureTile(media: HTMLElement, tile: Element, win: Window = window, hit: HitTest = hitInWindow): TileFrame {
  const scope = tile.closest('[data-native-self-scope]') ?? tile
  if (hiddenByStyle(media, null, win)) return HIDDEN_TILE
  const zoom = appZoom()
  const bs = boxScale()
  const factor = bs > 0 ? zoom / bs : 1
  const measured = boxOf(media)
  const pane: OverlayRect = { x: measured.left, y: measured.top, width: measured.width, height: measured.height }
  const box = toWindowPx(measured, factor)
  const clips = clipsOf(media, win).map((c) => toWindowPx(c, factor))
  clips.push({ left: 0, top: 0, width: win.innerWidth, height: win.innerHeight })
  // What of the picture is on screen: the hit test looks at its middle.
  let visible: Box | null = box
  for (const c of clips) visible = visible && clipBox(visible, c)
  if (!visible) return HIDDEN_TILE
  const all = overlayClaims().filter(coveringKind)
  // A full-window overlay hides the view only when it is what the person
  // sees at the tile (never the full-screen call's own scrim under it). A
  // smaller overlay there (a menu, a toast) is a hole, not a reason to hide.
  const screens = all.filter((c) => c.area === 'fullscreen' && claimCovers(c, pane, tile))
  let fullscreen = false
  if (screens.length > 0) {
    const top = hit(visible.left + visible.width / 2, visible.top + visible.height / 2)
    // Nothing there to say, an outer wrapper of the tile (something
    // see-through over it), or the full-window overlay itself: hidden.
    if (!top) fullscreen = true
    else if (!scope.contains(top)) fullscreen = top.contains(scope) || screens.some((c) => c.element === null || c.element.contains(top))
  }
  const claims = all
    .filter((c) => c.area !== 'fullscreen' && claimCovers(c, pane, tile))
    .map((c) => {
      const a = c.area as OverlayRect
      const w = toWindowPx({ left: a.x, top: a.y, width: a.width, height: a.height }, factor)
      return { x: w.left, y: w.top, width: w.width, height: w.height }
    })
  const chips = Array.from(scope.querySelectorAll('[data-native-self-hole]'))
    .filter((el) => !hiddenByStyle(el, scope, win))
    .map((el) => ({ box: toWindowPx(boxOf(el), factor), radiusCss: cssPx(win.getComputedStyle(el).borderTopLeftRadius) }))
  return tileFrame({
    box,
    clips,
    radiusCss: cssPx(win.getComputedStyle(media).borderTopLeftRadius),
    zoom,
    chips,
    claims,
    fullscreen,
    scale: win.devicePixelRatio || 1,
  })
}

/** An element or one of its ancestors is animating now (a fade that runs
 *  with no DOM or transition events, such as a Web Animations fade-in). */
export function animating(el: Element | null): boolean {
  for (let n = el; n; n = n.parentElement) {
    const anims = typeof n.getAnimations === 'function' ? n.getAnimations() : []
    if (anims.some((a) => a.playState === 'running')) return true
  }
  return false
}

// ── The hook ────────────────────────────────────────────────────────────

/** The mounted tiles that want your picture, oldest first: the newest
 *  draws it; when it goes, the one before takes over. */
const tiles: Array<{ id: number; poke: () => void }> = []
let nextClaim = 1
let lastSent: TileFrame | null = null

function send(f: TileFrame): void {
  if (sameTileFrame(lastSent, f)) return
  lastSent = f
  sendTileFrame(f)
}

const owner = (): number => tiles.at(-1)?.id ?? 0

function leave(id: number): void {
  const wasTop = owner() === id
  const i = tiles.findIndex((t) => t.id === id)
  if (i >= 0) tiles.splice(i, 1)
  if (!wasTop) return
  const next = tiles.at(-1)
  if (next) next.poke()
  else send(HIDDEN_TILE)
}

const frameLater = (cb: () => void): number =>
  typeof requestAnimationFrame === 'function' ? requestAnimationFrame(cb) : (setTimeout(cb, 16) as unknown as number)
const cancelLater = (id: number): void => {
  if (typeof cancelAnimationFrame === 'function') cancelAnimationFrame(id)
  else clearTimeout(id)
}

/** While `on` (the self-view is up in your tile, this is your camera's
 *  tile): keep Rust's view on the picture box `media` of the tile `tile`,
 *  shown while `live`. */
export function useNativeSelfViewTile(media: RefObject<HTMLElement | null>, tile: RefObject<HTMLElement | null>, { on, live }: { on: boolean; live: boolean }): void {
  useEffect(() => {
    if (!on) return
    const id = nextClaim++
    const el = media.current
    const box = tile.current
    if (!el || !box || !live) {
      tiles.push({ id, poke: () => send(HIDDEN_TILE) })
      send(HIDDEN_TILE)
      return () => leave(id)
    }
    let raf = 0
    // Transitions running in the tile's surface (a button fading in on
    // hover): followed every frame until each ends or is cancelled.
    let fading = 0
    const measure = (): void => {
      raf = 0
      if (owner() !== id) return
      if (typeof document !== 'undefined' && document.visibilityState === 'hidden') {
        send(HIDDEN_TILE)
        return
      }
      send(measureTile(el, box))
      // A layout animation or a drag moves the box with no event, a fade
      // changes what shows with none: follow it every frame while one runs.
      if (moving(overlayClaims()) || fading > 0 || animating(el)) schedule()
    }
    const schedule = (): void => {
      if (!raf) raf = frameLater(measure)
    }
    tiles.push({ id, poke: schedule })
    const scope = box.closest('[data-native-self-scope]') ?? box
    const ro = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(schedule)
    ro?.observe(el)
    if (el.parentElement) ro?.observe(el.parentElement)
    // The chips change (Mute), a button shows on hover, the tile hides
    // under another: attributes on the tile's surface and its ancestors.
    const mo = typeof MutationObserver === 'undefined' ? null : new MutationObserver(schedule)
    mo?.observe(scope, { subtree: true, childList: true, attributes: true, characterData: true })
    for (let up = scope.parentElement; up && up !== document.body; up = up.parentElement) {
      mo?.observe(up, { attributes: true, attributeFilter: ['style', 'class', 'hidden'] })
    }
    const hover = ['pointerenter', 'pointerleave', 'focusin', 'focusout'] as const
    for (const ev of hover) scope.addEventListener(ev, schedule)
    const fadeStart = (): void => {
      fading += 1
      schedule()
    }
    const fadeEnd = (): void => {
      fading = Math.max(0, fading - 1)
      schedule()
    }
    scope.addEventListener('transitionrun', fadeStart)
    scope.addEventListener('transitionend', fadeEnd)
    scope.addEventListener('transitioncancel', fadeEnd)
    window.addEventListener('resize', schedule)
    document.addEventListener('scroll', schedule, { capture: true, passive: true })
    document.addEventListener('visibilitychange', schedule)
    const unclaim = subscribeOverlayClaims(schedule)
    const poll = setInterval(schedule, SELF_TILE_POLL_MS)
    schedule()
    return () => {
      if (raf) cancelLater(raf)
      clearInterval(poll)
      ro?.disconnect()
      mo?.disconnect()
      unclaim()
      for (const ev of hover) scope.removeEventListener(ev, schedule)
      scope.removeEventListener('transitionrun', fadeStart)
      scope.removeEventListener('transitionend', fadeEnd)
      scope.removeEventListener('transitioncancel', fadeEnd)
      window.removeEventListener('resize', schedule)
      document.removeEventListener('scroll', schedule, { capture: true })
      document.removeEventListener('visibilitychange', schedule)
      leave(id)
    }
  }, [media, tile, on, live])
}

export function __resetSelfTileForTests(): void {
  nextClaim = 1
  tiles.length = 0
  lastSent = null
}
