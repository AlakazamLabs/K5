// The collapsed sidebar as pictures (collapsed-style.ts, the default): a
// slim rail at the left with only the agents' pictures, and the whole
// sidebar sliding out of it over the page. Rules and timings are the edge
// peek's (edge-peek.ts, peek-hooks.ts); the zone is the whole rail.
//
//   - One sidebar, not two: it is the real open sidebar, always laid out at
//     its full width inside a panel whose width grows from the rail's to the
//     sidebar's. Slim, everything but the pictures is faded out
//     (pictures-rail.css), so each picture is where it is in the open
//     sidebar, to the pixel, and nothing moves as it opens. Headers and
//     captions keep their room, empty.
//   - Slim, "Show sidebar" is at the top, a bare glyph over the top row's
//     line. It pins the sidebar open. Slid out, the sidebar's own » does, at
//     the far end of its top row, where the open one has «.
//   - The Server view, down the column: search, the list that scrolls (the
//     pins, then the focus group's agents), the active ones with their
//     numbers, and the + (Sidebar/ServerRailParts.tsx). An agent that is
//     nowhere in it joins under the pins while it needs you
//     (joined-agents.ts), slim and slid out alike.
//   - Home: "…" (edit groups), its current group's agents, then the group
//     icons, upright, search and the + (Home/HomeRailFoot.tsx).
//   - Resting on "Show sidebar", "…", search or the foot doesn't slide it out:
//     they would go from under a pointer about to press them. Nor does
//     keyboard focus on "Show sidebar".
//   - With the agents as tiles, slim is the same column, the list's own
//     pictures, and slid out the tiles. What is in both travels between the
//     two (picture-flight.ts). A press that comes just as they set off, by a
//     pointer that hasn't moved, is for the picture it was resting on.
//   - The rail takes its width in the row and the page starts after it; the
//     panel over the page never moves the page. It is claimed over Browser
//     pages while it is wider than the rail, from its first frame.
//   - A press on a picture opens that agent; with the pointer resting there
//     the sidebar slides out as it would have, and stays until the pointer
//     leaves it (edge-peek.ts). A press on the rail's empty space slides it
//     out (touch and pens too). Focus from the keyboard slides it out; Esc
//     puts it back, focus on a picture.
//   - Pressed, or with keyboard focus in it, it takes the window's keys from
//     a live Browser page under it (peek-keys.ts); only slid out under a
//     resting pointer, it doesn't.

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from 'react'
import { EDGE_PEEK_Z, EdgePeekController, HOLD_FOCUS } from './edge-peek'
import { HOLD_KINDS, edgeSample, isAgentPick, usePeekPick, usePeekClosers, usePeekDrag, usePeekHolds, usePeekPointer, useWidthInRow } from './peek-hooks'
import { NavTile } from './NavTile'
import { GapEdgeLayer } from './GapEdge'
import { RailPinButton } from './ShowSidebarButton'
import { JoinedContext, PicturesRailContext } from './pictures-rail-context'
import { focusIsVisible } from './focus-visible'
import { useJoinedAgents } from './joined-agents'
import { PictureFlight, pictureOwner } from './picture-flight'
import { PeekKeys } from './peek-keys'
import { overlayClaims, subscribeOverlayClaims, useBrowserOverlay } from '@/lib/browser-overlay'
import { announceDesktopWindowMoved } from '@/lib/desktop-mode/window-moved'
import { useDesktopOnScreen } from '@/lib/desktop-mode/on-screen'
import { pageHeld } from '@/lib/page-held'
import { useDesktopOverviewStore } from '@/components/DesktopMode/DesktopOverview'
import { boxScale } from '@/lib/app-zoom'
import { isSidebarResizing } from '@/stores/sidebar'
import { useProjectsStore } from '@/stores/projects'
import { useReducedMotion } from '@/hooks/useReducedMotion'
import { markTopShallow, oncePerFrame, outsideRows } from './rail-top-fade'
import './pictures-rail.css'

/** The picture's left inset in the open sidebar's rows (a 2px selected bar
 *  and 12px of padding) on both sides of a 32px picture, and the tile's 1px
 *  edge line. */
export const PICTURES_RAIL_INSET_PX = 14
export const PICTURES_RAIL_PX = 2 * PICTURES_RAIL_INSET_PX + 32 + 1

/** The rail's name for screen readers. */
export const PICTURES_RAIL_LABEL = 'Agents'

export type RailView = 'home' | 'server'

/** Resting on this part doesn't slide the sidebar out. */
const NO_HOVER = '[data-rail-foot], [data-rail-second], [data-show-sidebar]'

/** With tiles: a press this soon (ms) after the pictures set off, by a pointer
 *  that has moved no further than this (CSS px), is for the picture that was
 *  under it. */
const EARLY_PRESS_MS = 500
const EARLY_PRESS_PX = 4
/** The column's list that scrolls. */
const LIST = '[data-home-list-stage] [data-scroll-edges-list], [data-agents-nav-list] [data-scroll-edges-list]'
/** The slim pictures a press opens. */
const PICTURE_BUTTON = 'button[data-agent-row]'

/** After the move at the latest (the slowest Style's slow motion is 320ms,
 *  with its words before or after it). */
const SETTLE_FALLBACK_MS = 1000

/** Focus this soon (ms) after a dialog or menu closed is given back by it. */
const HAND_BACK_MS = 250

/** The event is from the rail's own elements: a dialog or menu it opened is
 *  elsewhere on the page, and React hands its events up here too. */
function isOwn(e: { currentTarget: Element; target: EventTarget }): boolean {
  return e.target instanceof Node && e.currentTarget.contains(e.target)
}

/** Keep a list's own element in view, moving only that list. */
function scrollIntoList(el: HTMLElement, root: HTMLElement): void {
  for (let p = el.parentElement; p && p !== root; p = p.parentElement) {
    if (p.scrollHeight <= p.clientHeight || !/auto|scroll/.test(getComputedStyle(p).overflowY)) continue
    const r = el.getBoundingClientRect()
    const b = p.getBoundingClientRect()
    const pad = parseFloat(getComputedStyle(p).scrollPaddingBottom) || 0
    if (r.top < b.top) p.scrollTop -= b.top - r.top
    else if (r.bottom > b.bottom - pad) p.scrollTop += r.bottom - (b.bottom - pad)
    return
  }
}

export function PicturesRail({
  width: savedWidth,
  fold,
  view = 'server',
  fromOpen = false,
  pin = false,
  onPinned,
  aside,
  children,
}: {
  /** The open sidebar's width. */
  width: number
  /** Slid out, the agents are tiles (they fold into the rail's column). */
  fold: boolean
  /** The Server view: an agent that isn't pinned joins while it needs you.
   *  Home: it has a foot. */
  view?: RailView
  /** It was just collapsed: drawn open first, then it closes. */
  fromOpen?: boolean
  /** Opening to stay (Layout.tsx): it slides out (or, out already, stays),
   *  then `onPinned`, and the shell puts the open sidebar in its place. Set
   *  back before then, it turns round from where it is. */
  pin?: boolean
  onPinned?: () => void
  /** Drawn beside the rail while it is slim (Home's group name after a
   *  switch). */
  aside?: ReactNode
  /** The sidebar to draw: slim (its list form) or slid out. */
  children: (slim: boolean) => ReactNode
}): React.JSX.Element {
  const onScreen = useDesktopOnScreen()
  const overview = useDesktopOverviewStore((s) => s.open)
  const front = onScreen && !overview
  const reduced = useReducedMotion()
  const slotRef = useRef<HTMLDivElement>(null)
  const boxRef = useRef<HTMLElement>(null)
  const width = useWidthInRow(boxRef, savedWidth)
  const tileRef = useRef<HTMLDivElement>(null)
  const panelRef = useRef<HTMLDivElement>(null)
  const hostRef = useRef<HTMLDivElement>(null)
  const innerRef = useRef<HTMLDivElement>(null)
  const pressInPanel = useRef(false)
  const holdEls = useRef<Element[]>([])
  const closedByEscape = useRef(false)
  const mouse = useRef(true)
  /** Focus put somewhere by the rail itself never opens it. */
  const quietFocus = useRef(false)
  const focusOwner = useRef<string | null>(null)
  // The pointer over the rail or the sidebar slid out of it, the keyboard in
  // it: no agent that joined leaves or moves meanwhile.
  const [pointerIn, setPointerIn] = useState(false)
  const [keysIn, setKeysIn] = useState(false)
  const joined = useJoinedAgents({ on: view === 'server', busy: pointerIn || keysIn, still: reduced })
  const [arrive] = useState(() => fromOpen && !reduced)
  const [open, setOpen] = useState(arrive)
  // Used (pressed, or keyboard focus in it), it takes the keys from a live
  // Browser page under it (peek-keys.ts); slid out under a resting pointer,
  // it doesn't. Asked again after each closing.
  const [peekKeys] = useState(() => new PeekKeys())
  useEffect(() => {
    if (!open) peekKeys.closed()
  }, [open, peekKeys])
  // Sliding either way: drawn over the page until it has settled.
  const [moving, setMoving] = useState(arrive)
  const [flight] = useState(() => new PictureFlight(() => hostRef.current, () => innerRef.current, () => panelRef.current))

  const live = useRef({ fold, open })
  live.current.fold = fold
  // Where the pointer is over it, and the picture it rested on as the tiles
  // set off.
  const at = useRef<{ x: number; y: number } | null>(null)
  const aim = useRef<{ owner: string; x: number; y: number; until: number } | null>(null)
  const aimed = useRef<string | null>(null)
  /** How far the list was scrolled as it set off. */
  const scrolled = useRef(0)
  const turn = useCallback(
    (next: boolean): void => {
      if (live.current.open === next) return
      live.current.open = next
      const a = document.activeElement
      focusOwner.current = a && innerRef.current?.contains(a) ? pictureOwner(a) : null
      const p = at.current
      const under = next && live.current.fold && p ? document.elementFromPoint?.(p.x, p.y)?.closest(PICTURE_BUTTON) : null
      const owner = under && innerRef.current?.contains(under) ? pictureOwner(under) : null
      aim.current = p && owner !== null ? { owner, ...p, until: performance.now() + EARLY_PRESS_MS } : null
      scrolled.current = innerRef.current?.querySelector(LIST)?.scrollTop ?? 0
      flight.take()
      setOpen(next)
      setMoving(true)
    },
    [flight],
  )
  const [ctl] = useState(() => new EdgePeekController(turn, { busy: () => pressInPanel.current || isSidebarResizing() }))
  useEffect(
    () => () => {
      ctl.dispose()
      flight.land()
    },
    [ctl, flight],
  )

  // Just collapsed: the open look has been drawn once; now it folds away.
  useEffect(() => {
    if (!arrive) return
    const frame = requestAnimationFrame(() => {
      if (!ctl.open) turn(false)
    })
    return () => cancelAnimationFrame(frame)
  }, [arrive, ctl, turn])

  // A dialog or menu has just closed: focus that comes now is handed back by
  // it, not the keyboard coming in.
  const handedBack = useRef(0)
  useEffect(() => {
    const count = (): number => overlayClaims().filter((c) => HOLD_KINDS.has(c.kind) && c.element !== boxRef.current).length
    let last = count()
    return subscribeOverlayClaims(() => {
      const now = count()
      if (now < last) handedBack.current = performance.now() + HAND_BACK_MS
      last = now
    })
  }, [])

  // A press over it has ended, wherever it ends.
  useEffect(() => {
    const up = (): void => ctl.released()
    window.addEventListener('pointerup', up, true)
    window.addEventListener('pointercancel', up, true)
    return () => {
      window.removeEventListener('pointerup', up, true)
      window.removeEventListener('pointercancel', up, true)
    }
  }, [ctl])

  // Another app or window in front: no leave comes for a pointer that goes
  // then (a move over the rail says it is back).
  useEffect(() => {
    const away = (): void => setPointerIn(false)
    window.addEventListener('blur', away)
    return () => window.removeEventListener('blur', away)
  }, [])

  // Under Settings, Zen, another page or Overview: back to slim.
  useEffect(() => {
    if (!front && ctl.open) ctl.close()
  }, [front, ctl])

  usePeekPointer(ctl, slotRef, {
    near: 2 * PICTURES_RAIL_PX,
    counts: (e) =>
      front &&
      !resting.current &&
      // Not through something drawn over the rail, nor under a menu.
      e.target instanceof Node &&
      !!boxRef.current?.contains(e.target) &&
      (ctl.open || (!(e.target instanceof Element && e.target.closest(NO_HOVER)) && !overlayClaims().some((c) => HOLD_KINDS.has(c.kind)))),
  })
  usePeekClosers(open, ctl, { boxRef, zoneRef: slotRef, pressInPanel, holdEls, closedByEscape, mouse })
  usePeekHolds(open, ctl, boxRef, holdEls)
  usePeekPick(ctl, mouse)
  const drag = usePeekDrag(ctl)

  /** Open the agent of `owner`, as a press on its picture does. */
  const openOwner = useCallback((owner: string): void => {
    const own = Array.from(innerRef.current?.querySelectorAll<HTMLElement>(`${PICTURE_BUTTON}, button.dsl-tile`) ?? []).find((el) => pictureOwner(el) === owner)
    if (own) return own.click()
    // Not among the tiles (another focus group's agent).
    const s = useProjectsStore.getState()
    const ws = s.projects.find((p) => p.id === owner)?.workspaces[0]
    if (ws) s.setActiveWorkspace(owner, ws.id)
    ctl.picked()
  }, [ctl])

  /** Put focus on the picture (or the foot's part) of `owner`, else the selected, else the first,
   *  else "Show sidebar". */
  const focusPicture = useCallback((owner: string | null): void => {
    const inner = innerRef.current
    if (!inner) return
    const rows = Array.from(inner.querySelectorAll<HTMLElement>('button[data-agent-row], button.dsl-tile, button[data-rail-part], [data-rail-part] input')).filter((el) => getComputedStyle(el).visibility !== 'hidden')
    const to =
      (owner !== null ? rows.find((el) => pictureOwner(el) === owner) : undefined) ??
      rows.find((el) => el.getAttribute('aria-current') === 'true') ??
      rows[0] ??
      hostRef.current?.querySelector<HTMLElement>('[data-show-sidebar]')
    quietFocus.current = true
    to?.focus({ preventScroll: true })
    quietFocus.current = false
  }, [])

  // Opening to stay: out (from slim, or turned round half way in), then
  // pinned once it has settled; out and still already, at once. Set back:
  // in again, under a pointer that rests where it is.
  const pinRef = useRef(pin)
  pinRef.current = pin
  const pinnedRef = useRef(onPinned)
  pinnedRef.current = onPinned
  const movingRef = useRef(moving)
  movingRef.current = moving
  // Closed under a resting pointer (just collapsed, or turned round): the
  // rail doesn't slide out again until the pointer has left it and come back.
  const resting = useRef(fromOpen)
  const wasPin = useRef(pin)
  useEffect(() => {
    if (pin) {
      resting.current = false
      if (!ctl.open) ctl.show()
      else if (!movingRef.current) pinnedRef.current?.()
    } else if (wasPin.current) {
      resting.current = true
      ctl.close()
    }
    wasPin.current = pin
  }, [pin, ctl])
  useEffect(() => {
    const away = (e: PointerEvent): void => {
      if (!resting.current) return
      const at = document.elementFromPoint?.(e.clientX, e.clientY)
      if (!at || !slotRef.current?.contains(at)) resting.current = false
    }
    window.addEventListener('pointermove', away, true)
    return () => window.removeEventListener('pointermove', away, true)
  }, [])

  // Settled: at the end of the slide, or a little after it at most.
  const settle = useCallback((): void => {
    markTop.current()
    setMoving(false)
    announceDesktopWindowMoved()
    if (pinRef.current && live.current.open) pinnedRef.current?.()
  }, [])

  // The other layout is in place, not yet drawn. The tiles size themselves
  // to the sidebar in a second pass that React finishes with this one, so
  // the flight measures in a microtask: after it, before the paint.
  const wasOpen = useRef(open)
  useLayoutEffect(() => {
    if (wasOpen.current === open) return
    wasOpen.current = open
    const byEscape = closedByEscape.current
    closedByEscape.current = false
    const owner = focusOwner.current
    queueMicrotask(() => {
      const inner = innerRef.current
      if (!inner?.isConnected) return
      const list = inner.querySelector<HTMLElement>(LIST)
      const slot = slotRef.current
      if (slot && list) {
        slot.style.setProperty('--rail-scroll-room', '0px')
        const short = scrolled.current - (list.scrollHeight - list.clientHeight)
        if (short > 0) slot.style.setProperty('--rail-scroll-room', `${Math.ceil(short)}px`)
        list.scrollTop = scrolled.current
      }
      markTop.current()
      if (!open) showSelected()
      flight.fly({ folding: !open, move: !reduced, quick: !fold, done: settle })
      // Focus that was in it stays with its agent: the tiles and the column
      // are different elements, and Esc from a part now hidden comes back to
      // a picture.
      const a = document.activeElement
      const lost = !a || a === document.body
      const hidden = !!a && inner.contains(a) && getComputedStyle(a).visibility === 'hidden'
      if ((owner !== null && lost) || (!open && byEscape && (lost || hidden || (inner.contains(a) && pictureOwner(a) === null)))) {
        focusPicture(owner)
        // A press that opened it (the foot's icon) leaves it to the pointer.
        if (ctl.open && document.activeElement && focusIsVisible(document.activeElement)) ctl.hold(HOLD_FOCUS, true)
      }
    })
  }, [open]) // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (!moving) return
    // The fallback ends whatever still moves too: nothing may be left drawn
    // over the page once it is no longer claimed.
    const t = setTimeout(() => {
      flight.land()
      settle()
    }, SETTLE_FALLBACK_MS)
    return () => clearTimeout(t)
  }, [moving, open, flight, settle])
  // Tiles turned to a list, or back, on the way: it ends where it is going.
  const lastFold = useRef(fold)
  useLayoutEffect(() => {
    if (lastFold.current === fold) return
    lastFold.current = fold
    flight.land()
    settle()
  }, [fold, flight, settle])

  // With reduced motion it is where it is going at once: only a fade is left.
  const over = open || (moving && !reduced)
  useBrowserOverlay({ active: over, ref: boxRef, kind: 'popover', watch: width })

  // The rail's height (a long pinned list takes a share of it: Sidebar.tsx).
  const [height, setHeight] = useState(0)

  // A list scrolled no further than the empty room above its first
  // picture (kept as it slides out, so the pictures stay put): nothing seen
  // is cut, so no fade over the first row (rail-top-fade.ts). Measured at
  // once when drawn and when a slide begins and ends; else once a frame at
  // most, for a scroll or a change outside the rows.
  const markTop = useRef<() => void>(() => {})
  useEffect(() => {
    const inner = innerRef.current
    if (!inner) return
    const mark = (): void => markTopShallow(inner, LIST)
    markTop.current = mark
    const next = oncePerFrame(mark)
    mark()
    inner.addEventListener('scroll', next.soon, { capture: true, passive: true })
    const mo = typeof MutationObserver === 'undefined' ? null : new MutationObserver((records) => outsideRows(records) && next.soon())
    mo?.observe(inner, { childList: true, subtree: true })
    return () => {
      next.cancel()
      inner.removeEventListener('scroll', next.soon, { capture: true })
      mo?.disconnect()
      markTop.current = () => {}
    }
  }, [])

  // The selected agent's picture is kept in view while slim: when it is
  // first drawn, when another one is picked and when the rail's height
  // changes.
  const showSelected = useCallback((): void => {
    const inner = innerRef.current
    // Its picture, not the row: the row's empty edge below it needs no scroll.
    const row = inner?.querySelector<HTMLElement>('button[data-agent-row][aria-current="true"]')
    const el = row?.querySelector<HTMLElement>('[data-agent-row-avatar]') ?? row
    if (inner && el) scrollIntoList(el, inner)
  }, [])
  useEffect(() => {
    const inner = innerRef.current
    if (open || !inner) return
    showSelected()
    if (typeof MutationObserver === 'undefined') return
    // Another row selected, or the selected one drawn anew (the list
    // changed): anything else leaves the scroll where the person put it.
    const selected = (): Element | null => inner.querySelector('button[data-agent-row][aria-current="true"]')
    let last = selected()
    const mo = new MutationObserver(() => {
      const now = selected()
      if (now === last) return
      last = now
      showSelected()
    })
    mo.observe(inner, { subtree: true, childList: true, attributes: true, attributeFilter: ['aria-current'] })
    return () => mo.disconnect()
  }, [open, showSelected, height])

  // The sidebar's own width in the tile, without the tile's edge lines.
  const [edges, setEdges] = useState(1)
  useLayoutEffect(() => {
    const tile = tileRef.current
    if (!tile) return
    const read = (): void => {
      if (tile.offsetWidth > 0) setEdges(tile.offsetWidth - tile.clientWidth)
      setHeight(tile.clientHeight)
    }
    read()
    const ro = typeof ResizeObserver === 'function' ? new ResizeObserver(read) : null
    ro?.observe(tile)
    return () => ro?.disconnect()
  }, [])

  const slim = !open
  const context = useMemo(() => ({ slim }), [slim])
  const vars = {
    '--rail-pictures-w': `${PICTURES_RAIL_PX}px`,
    '--rail-open-w': `${width}px`,
    '--rail-inner-w': `${width - edges}px`,
    '--rail-h': `${height}px`,
  } as CSSProperties
  const canOpen = (): boolean => front && (ctl.open || !pageHeld())
  return (
    <div ref={slotRef} data-pictures-rail="" data-rail-open={open ? '' : undefined} data-rail-moving={moving ? '' : undefined} style={over ? { ...vars, zIndex: EDGE_PEEK_Z } : vars}>
      <nav ref={boxRef} aria-label={PICTURES_RAIL_LABEL} data-rail-box="">
        <div
          ref={panelRef}
          data-rail-panel=""
          onPointerEnter={(e) => {
            if (e.pointerType === 'touch') return
            setPointerIn(true)
            ctl.panelEnter()
          }}
          onPointerMove={(e) => {
            if (e.pointerType === 'touch' || !isOwn(e)) return
            setPointerIn(true)
            at.current = { x: e.clientX, y: e.clientY }
            const a = aim.current
            if (a && Math.hypot(e.clientX - a.x, e.clientY - a.y) / boxScale() > EARLY_PRESS_PX) aim.current = null
          }}
          onPointerLeave={(e) => {
            if (e.pointerType === 'touch') return
            setPointerIn(false)
            at.current = null
            aim.current = null
            ctl.panelLeave()
          }}
          // A drag and drop touching the rail opens it, as the peek's edge.
          onDragEnter={(e) => {
            drag.onDragEnter()
            if (!ctl.open && canOpen()) ctl.zoneEnter(edgeSample(e), { drag: true })
          }}
          onDragLeave={(e) => {
            drag.onDragLeave()
            if (!e.currentTarget.contains(e.relatedTarget as Node | null)) ctl.zoneLeave()
          }}
          onDrop={() => ctl.zoneLeave()}
          onPointerDownCapture={(e) => {
            if (!isOwn(e)) return
            peekKeys.used()
            const a = aim.current
            aim.current = null
            aimed.current = a && e.button === 0 && e.pointerType !== 'touch' && performance.now() <= a.until ? a.owner : null
            ctl.pressed()
          }}
          // Slim, a picture is pressed, not dragged to another place.
          onMouseDownCapture={(e) => {
            if (!isOwn(e)) return
            if (aimed.current !== null) e.preventDefault()
            if (!ctl.open || aimed.current !== null) e.stopPropagation()
          }}
          onClickCapture={(e) => {
            const owner = aimed.current
            aimed.current = null
            if (owner === null) return
            e.preventDefault()
            e.stopPropagation()
            openOwner(owner)
          }}
          onFocus={(e) => {
            if (!isOwn(e)) return
            const keys = focusIsVisible(e.target)
            setKeysIn(keys)
            if (quietFocus.current || !keys) return
            peekKeys.used()
            // The arrows along the upright group icons stay among them.
            const along = e.relatedTarget instanceof Element && e.relatedTarget.closest('[role="toolbar"]') === e.target.closest('[role="toolbar"]') && !!e.target.closest('[role="toolbar"]')
            if (ctl.open) ctl.hold(HOLD_FOCUS, true)
            else if (canOpen() && !along && !e.target.closest('[data-show-sidebar]') && performance.now() >= handedBack.current) ctl.openFor(HOLD_FOCUS)
          }}
          onBlur={(e) => {
            const within = !!e.relatedTarget && !!boxRef.current?.contains(e.relatedTarget as Node)
            if (!within) setKeysIn(false)
            ctl.hold(HOLD_FOCUS, within && ctl.held)
          }}
          onClick={(e) => {
            if (!isOwn(e)) return
            const at = e.target as Element
            if (isAgentPick(at)) ctl.picked(mouse.current)
            else if (!ctl.open && !at.closest('button') && canOpen()) ctl.show()
          }}
        >
          <NavTile ref={tileRef} className="h-full w-full">
            <div ref={hostRef} data-rail-host="">
              <RailPinButton />
              <PicturesRailContext.Provider value={context}>
              <JoinedContext.Provider value={joined}>
                <div ref={innerRef} data-rail-inner="" data-rail-slim={slim ? '' : undefined}>
                  <GapEdgeLayer value={null}>{children(slim)}</GapEdgeLayer>
                </div>
              </JoinedContext.Provider>
              </PicturesRailContext.Provider>
            </div>
          </NavTile>
        </div>
      </nav>
      {slim && aside && <div data-rail-aside="">{aside}</div>}
    </div>
  )
}
