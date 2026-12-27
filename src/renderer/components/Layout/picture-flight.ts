// The sidebar folding into the pictures rail's column and growing back
// (PicturesRail.tsx), as tiles or as a list, whose pictures stay where they
// are while its foot and its active ones move. The two layouts are
// swapped at once and the difference is animated (FLIP), so nothing is laid
// out per frame:
//
//   - Before the swap (`take`): where every picture is on screen, and a
//     still copy of the sidebar as it looks.
//   - After it (`fly`): each picture that is in both travels from where it
//     was to its new place and size, as a copy above the sidebar (transform
//     only), while the real one waits unseen. A picture in only one of the
//     two comes and goes with its layout's words.
//
// One thing at a time, so no word ever lies across a picture and no two
// pictures cross:
//
//   - Folding: the words go; then the pictures move up or down to their own
//     rows of the column, and across into it.
//   - Growing back: the pictures move across, then up or down into the
//     tiles; the words come once they are as good as there.
//   Across, every picture is in a row of its own; up and down, in a column
//   of its own. The panel's width goes with the move across, so none is cut
//   off. Everything runs on one clock, held until the first frame is drawn:
//   the swap itself can take a few frames, and WebKit's clock runs through it.
//
// One that joined because it needs you (joined-agents.ts) stands over agents
// whose tiles end up over it: they would go through each other in one column.
// It goes round them, down the free lane beside that column, and in or out of
// the lane while the others stand still.
//
// The line over Active stands right above its pictures slim, and over its
// heading slid out: it is drawn once, on its own, and glides between the two
// with the list's edge.
//
// Turned round half way, `take` reads the travelling copies where they are,
// so the next move starts exactly there. With reduced motion nothing moves:
// the two layouts cross-fade. Everything it adds is hidden from screen
// readers and takes no pointer.

import { boxScale } from '@/lib/app-zoom'
import { fastMotionTiming, mediumMotionTiming, slowMotionTiming } from '@/lib/motion-timing'

/** A tile's picture, a row's, an active row's, and the glyph of a control that
 *  is in both (RailButton.tsx); the search field's is its magnifier. */
const PICTURE = '.dsl-pic, [data-agent-row-avatar], [data-rail-part-picture], [data-home-palette-field] [data-k2-search-glyph]'
/** What a picture belongs to: a Home row, or an agent of this server. */
/** (Its controls too, by their part: focus is handed over by it.) */
const OWNER = '[data-home-row], [data-project-id], [data-rail-part]'
/** On the real picture while its copy travels (pictures-rail.css hides it). */
const FLYING = 'data-picture-flying'
/** A tile's words and marks on its picture: they come and go as words do. */
const PICTURE_WORDS = '.dsl-chip, .dsl-mark'
/** A slim picture's status mark (rail-picture.tsx): the other way round. It
 *  stays on the moving picture and fades exactly while the open row's own
 *  status comes in (growing back), and comes exactly while that status goes
 *  (folding): never both at rest, never neither. */
const SLIM_MARK = '[data-slim-mark]'

/** The parts of the way: across takes the first 65% growing back and the
 *  last 65% folding; up and down 60% at the other end. A picture is clear of
 *  the next column before it leaves its row, and in its row before it comes
 *  near the next column. */
const ACROSS = 0.65
const UP_DOWN = 0.6

interface Box {
  left: number
  top: number
  width: number
  height: number
}

/** The agent a sidebar element is about, the same in both layouts. */
export function pictureOwner(el: Element | null): string | null {
  const o = el?.closest(OWNER)
  if (!o) return null
  const part = o.getAttribute('data-rail-part')
  return part !== null ? `part:${part}` : (o.getAttribute('data-home-row') ?? o.getAttribute('data-project-id'))
}

/** The share of its time an easing needs to be `there` of the way. Linear,
 *  or a word it doesn't know: that share itself. */
export function shareToReach(easing: string, there: number): number {
  const m = /cubic-bezier\(\s*([\d.]+)\s*,\s*([\d.-]+)\s*,\s*([\d.]+)\s*,\s*([\d.-]+)\s*\)/.exec(easing)
  if (!m) return there
  const [x1, y1, x2, y2] = m.slice(1).map(Number)
  const at = (a: number, b: number, t: number): number => 3 * a * t * (1 - t) ** 2 + 3 * b * t * t * (1 - t) + t ** 3
  for (let i = 0; i <= 100; i++) if (at(y1, y2, i / 100) >= there) return at(x1, x2, i / 100)
  return 1
}

export interface FlightPlan {
  /** Each part's start and length, ms on one clock. */
  wordsOut: { delay: number; duration: number }
  across: { delay: number; duration: number }
  upDown: { delay: number; duration: number }
  wordsIn: { delay: number; duration: number }
  /** Out of the lane (growing back) or into it (folding), when one goes round. */
  aside: { delay: number; duration: number }
  total: number
}

/** When each part moves. `folding`: into the column. `words`: the layout
 *  being left has words on screen (they go before anything travels).
 *  `round`: one of them goes round the others (`laneBeside`).
 *  `share`: how much of the way there is to go (less when turned round). */
export function flightPlan(o: { folding: boolean; words: boolean; share: number; slow: { duration: number; easing: string }; fast: number; round?: boolean }): FlightPlan {
  const words = o.folding && o.words ? o.fast : 0
  const side = o.round ? o.fast : 0
  const wait = words + (o.folding ? side : 0)
  const way = o.slow.duration * Math.max(0.5, Math.min(1, o.share))
  const first = o.folding ? UP_DOWN : ACROSS
  const last = o.folding ? ACROSS : UP_DOWN
  const early = { delay: wait, duration: way * first }
  const late = { delay: wait + way * (1 - last), duration: way * last }
  const end = late.delay + late.duration
  const near = side > 0 && !o.folding ? end + side * shareToReach(o.slow.easing, 0.98) : late.delay + late.duration * shareToReach(o.slow.easing, 0.98)
  return {
    wordsOut: { delay: 0, duration: o.fast },
    across: o.folding ? late : early,
    upDown: o.folding ? early : late,
    wordsIn: { delay: near, duration: o.fast },
    aside: { delay: o.folding ? words : end, duration: side },
    total: Math.max(near + o.fast, end + (o.folding ? 0 : side)),
  }
}

interface Way {
  from: Box
  to: Box
}

const over = (a: Box, b: Box): boolean => a.left < b.left + b.width && b.left < a.left + a.width

/** Where the picture of `way` goes round the ones it would go through: the
 *  middle (px) of the free lane beside their column. Null: it goes through
 *  nobody, or there is no lane wide enough. `folding`: they go up and down
 *  where they were, else where they will be. */
export function laneBeside(way: Way, others: readonly Way[], folding: boolean): number | null {
  const at = (w: Way): Box => (folding ? w.from : w.to)
  const me = at(way)
  const met = others.filter((o) => over(at(o), me) && Math.sign(o.from.top - way.from.top) !== Math.sign(o.to.top - way.to.top))
  if (met.length === 0) return null
  // The column: everybody who shares some of its width.
  let [left, right] = [me.left, me.left + me.width]
  for (const o of others) if (over(at(o), me)) [left, right] = [Math.min(left, at(o).left), Math.max(right, at(o).left + at(o).width)]
  const beside = others.map(at).filter((b) => b.left >= right || b.left + b.width <= left)
  const next = Math.min(...beside.filter((b) => b.left >= right).map((b) => b.left))
  const prev = Math.max(...beside.filter((b) => b.left + b.width <= left).map((b) => b.left + b.width))
  const size = Math.min(way.from.width, way.to.width)
  if (next !== Infinity && next - right >= size) return (right + next) / 2
  if (prev !== -Infinity && left - prev >= size) return (prev + left) / 2
  return null
}

/** Cut off by the list it scrolls in (the group icons' scrolls sideways): it
 *  doesn't travel over the bars. */
function outOfView(el: Element, r: DOMRect, root: Element): boolean {
  const mid = r.top + r.height / 2
  const midX = r.left + r.width / 2
  for (let p = el.parentElement; p && p !== root; p = p.parentElement) {
    const down = p.scrollHeight > p.clientHeight
    const side = p.scrollWidth > p.clientWidth && p.hasAttribute('data-group-bar-scroller')
    if ((!down && !side) || getComputedStyle(p).overflowY === 'visible') continue
    const b = p.getBoundingClientRect()
    if (down && (mid < b.top || mid > b.bottom)) return true
    if (side && (midX < b.left || midX > b.right)) return true
  }
  return false
}

/** A copy of one picture, in a holder with what its marks are drawn by (its
 *  button's attributes). The holder has no box of its own. */
function copyOf(el: HTMLElement, button: Element | null): { holder: HTMLElement; picture: HTMLElement } {
  const holder = document.createElement('div')
  if (button?.hasAttribute('data-agent-row')) holder.setAttribute('data-agent-row', '')
  if (button?.classList.contains('dsl-tile')) holder.className = 'dsl-tile'
  for (const a of ['data-needs-you', 'data-tile-dimmed']) if (button?.hasAttribute(a)) holder.setAttribute(a, '')
  // A slim mark's ring takes the selected row's fill (pictures-rail.css).
  if (button?.getAttribute('aria-current') === 'true') holder.setAttribute('aria-current', 'true')
  // A glyph takes its control's ink.
  if (!el.matches('.dsl-pic, [data-agent-row-avatar]')) holder.style.color = getComputedStyle(el).color
  // A row or a control can step its muted ink up, and a picture with no colour
  // of its own is drawn in it.
  holder.style.setProperty('--color-text-muted', getComputedStyle(el).getPropertyValue('--color-text-muted'))
  holder.style.display = 'contents'
  const picture = el.cloneNode(true) as HTMLElement
  picture.removeAttribute('data-tour')
  picture.removeAttribute(FLYING)
  holder.appendChild(picture)
  return { holder, picture }
}

/** The part of the sidebar its pictures scroll in: they travel cut off by it,
 *  so one half gone under the foot never lies over it. */
const LISTS = '[data-home-list-stage], [data-dsl-list], [data-server-sidebar] > [data-agents-nav-list]'

/** Cut off above and below where the list was measured to be (px in from the
 *  sidebar's top and bottom), never at the sides. */
function cutOff([top, bottom]: [number, number]): string {
  return `inset(${top}px -9999px ${bottom}px -9999px)`
}

/** The rows of what is open now, whose band stands all the way in a list. */
const OPEN_BAND = '[data-agent-row][aria-current="true"], [data-active-row][data-active-current]'
/** And the waiting ones', whose bar does. */
const BAND = `${OPEN_BAND}, [data-agent-row][data-needs-you]`
const BAND_FLYING = 'data-band-flying'
/** Active, whose top border is the line that closes the list. */
const ACTIVE = '[data-active-bar]'
const LINE_FLYING = 'data-line-flying'

/** Active's line: its place, its colour, and how much of it shows. */
interface Line {
  box: Box
  color: string
  shown: number
}

interface From {
  box: Box
  /** How it looked, to change from as it travels. */
  look: HTMLElement
  /** That look's own width. */
  width: number
  /** One that joined. */
  joined: boolean
}

/** Across to the lane, down it while the others go up and down, and across out
 *  of it (growing back; folding, the same way back). In the lane it has its
 *  smaller size: it grows as it steps out. */
function roundTheLane(from: Box, to: Box, lane: number, plan: FlightPlan, folding: boolean, easing: string): Keyframe[] {
  const share = (ms: number): number => Math.min(1, ms / plan.total)
  const at = (left: number, size: number): string => `translateX(${left - to.left}px) scale(${to.width > 0 ? size / to.width : 1})`
  const start = at(from.left, from.width)
  const { across, aside } = plan
  const small = Math.min(from.width, to.width)
  const mid = at(lane - small / 2, small)
  if (folding) {
    return [
      { transform: start, offset: 0 },
      { transform: start, offset: share(aside.delay), easing },
      { transform: mid, offset: share(aside.delay + aside.duration) },
      { transform: mid, offset: share(across.delay), easing },
      { transform: 'translateX(0px) scale(1)', offset: share(across.delay + across.duration) },
      { transform: 'translateX(0px) scale(1)', offset: 1 },
    ]
  }
  return [
    { transform: start, offset: 0 },
    { transform: start, offset: share(across.delay), easing },
    { transform: mid, offset: share(across.delay + across.duration) },
    { transform: mid, offset: share(aside.delay), easing },
    { transform: 'translateX(0px) scale(1)', offset: share(aside.delay + aside.duration) },
    { transform: 'translateX(0px) scale(1)', offset: 1 },
  ]
}

export class PictureFlight {
  private layer: HTMLElement | null = null
  /** The travelling copies: their box on screen, by agent. */
  private flyers = new Map<string, HTMLElement>()
  private from = new Map<string, From>()
  /** Who joined, slim or slid out: known through a turn half way. */
  private joined = new Set<string>()
  private still: HTMLElement | null = null
  /** The still copy's lists that were scrolled (element index, scrollTop). */
  private scrolled: Array<[number, number]> = []
  /** Whose picture each of the still copy's pictures is. */
  private stillOwners = new WeakMap<Element, string>()
  private wasWide = 0
  /** Where the list was, from the sidebar's top and bottom. */
  private wasCut: [number, number] = [0, 0]
  /** By owner, with the row's copy in `still`. */
  private wasBands = new Map<string, { box: Box; copy: Element | undefined }>()
  private bands: HTMLElement | null = null
  private wasLine: Line | null = null
  private line: HTMLElement | null = null
  private anims: Animation[] = []
  private turn = 0

  /** `host`: the box the sidebar is drawn in (it doesn't move). `inner`: the
   *  sidebar's own box in it, whose content is swapped. `panel`: the box
   *  whose width grows. */
  constructor(
    private readonly host: () => HTMLElement | null,
    private readonly inner: () => HTMLElement | null,
    private readonly panel: () => HTMLElement | null = () => null,
  ) {}

  private box(el: Element, host: DOMRect, scale: number): Box {
    const r = el.getBoundingClientRect()
    return { left: (r.left - host.left) / scale, top: (r.top - host.top) / scale, width: r.width / scale, height: r.height / scale }
  }

  /** Its own width (CSS px), untouched by a transform; a drawing has none but
   *  its box. */
  private widthOf(el: HTMLElement, scale: number): number {
    return typeof el.offsetWidth === 'number' ? el.offsetWidth : el.getBoundingClientRect().width / scale
  }

  private pictures(root: HTMLElement): Map<string, HTMLElement> {
    const out = new Map<string, HTMLElement>()
    for (const el of Array.from(root.querySelectorAll<HTMLElement>(PICTURE))) {
      const id = pictureOwner(el)
      if (id === null || out.has(id)) continue
      const r = el.getBoundingClientRect()
      if (!(r.width > 0) || outOfView(el, r, root)) continue
      // A travelling picture's real one is hidden by the flight, not left out.
      if (!el.hasAttribute(FLYING) && getComputedStyle(el).visibility === 'hidden') continue
      out.set(id, el)
    }
    return out
  }

  private bandRows(root: HTMLElement): HTMLElement[] {
    return Array.from(root.querySelectorAll<HTMLElement>(BAND)).filter((el) => {
      const r = el.getBoundingClientRect()
      return r.width > 0 && !outOfView(el, r, root)
    })
  }

  /** A list: the bands on a layer of their own under the words, as wide as in
   *  the open one (the panel cuts them off). */
  private standBands(inner: HTMLElement, host: DOMRect, scale: number): void {
    const flying: Element[] = []
    const drawn = this.bandRows(inner).flatMap((el) => {
      const then = this.wasBands.get(pictureOwner(el) ?? '')
      if (!then) return []
      const [now, was, s] = [this.box(el, host, scale), then.box, getComputedStyle(el)]
      // One that only waits and changes its place goes with its row.
      if (!el.matches(OPEN_BAND) && Math.abs(now.top - was.top) >= 1) return []
      flying.push(el, ...(then.copy ? [then.copy] : []))
      const wide = now.width > was.width ? now : was
      const band = document.createElement('div')
      Object.assign(band.style, {
        position: 'absolute', boxSizing: 'border-box', left: `${wide.left}px`, top: `${now.top}px`, width: `${wide.width}px`, height: `${now.height}px`,
        background: s.backgroundColor, borderLeft: `${s.borderLeftWidth} ${s.borderLeftStyle} ${s.borderLeftColor}`,
      })
      return [band]
    })
    if (drawn.length === 0) return
    for (const el of flying) el.setAttribute(BAND_FLYING, '')
    const layer = document.createElement('div')
    layer.setAttribute('data-picture-flight-bands', '')
    layer.setAttribute('aria-hidden', 'true')
    layer.append(...drawn)
    inner.before(layer)
    this.bands = layer
  }

  /** Active's line as it is drawn now: on its way, else the bar's own. */
  private lineNow(inner: HTMLElement, host: DOMRect, scale: number): Line | null {
    const bar = inner.querySelector(ACTIVE)
    if (!bar) return null
    const s = getComputedStyle(this.line ?? bar)
    if (this.line) return { box: this.box(this.line, host, scale), color: s.backgroundColor, shown: Number(s.opacity) }
    const none = /^(transparent|rgba\(.*, 0\))$/.test(s.borderTopColor)
    return { box: { ...this.box(bar, host, scale), height: parseFloat(s.borderTopWidth) || 0 }, color: s.borderTopColor, shown: none ? 0 : 1 }
  }

  /** That line once, from where it was to where it is now. */
  private flyLine(o: { inner: HTMLElement; still: HTMLElement; layer: HTMLElement; now: Line | null; timing: KeyframeAnimationOptions | null }): Animation[] {
    const [was, now] = [this.wasLine, o.now]
    if (!was || !now || (was.shown === 0 && now.shown === 0)) return []
    for (const root of [o.inner, o.still]) root.querySelector(ACTIVE)?.setAttribute(LINE_FLYING, '')
    const wide = now.box.width > was.box.width ? now.box : was.box
    const line = document.createElement('div')
    line.setAttribute('data-picture-flight-line', '')
    Object.assign(line.style, {
      position: 'absolute', left: `${wide.left}px`, top: `${now.box.top}px`, width: `${wide.width}px`, height: `${now.box.height}px`,
      background: now.shown > 0 ? now.color : was.color, opacity: `${now.shown}`,
    })
    o.layer.appendChild(line)
    this.line = line
    if (!o.timing) return []
    return [line.animate([{ transform: `translateY(${was.box.top - now.box.top}px)`, opacity: was.shown }, { transform: 'none', opacity: now.shown }], o.timing)]
  }

  /** The list's edges, in from the host's top and bottom (CSS px). */
  private cut(inner: HTMLElement, host: DOMRect, scale: number): [number, number] {
    const r = inner.querySelector(LISTS)?.getBoundingClientRect()
    return r && r.height > 0 ? [(r.top - host.top) / scale, (host.bottom - r.bottom) / scale] : [0, 0]
  }

  /** Before the swap. */
  take(): void {
    const host = this.host()
    const inner = this.inner()
    if (!host || !inner || typeof inner.animate !== 'function') return
    const hostBox = host.getBoundingClientRect()
    const scale = boxScale()
    this.wasWide = (this.panel()?.getBoundingClientRect().width ?? 0) / scale
    this.wasCut = this.cut(inner, hostBox, scale)
    this.wasLine = this.lineNow(inner, hostBox, scale)
    const bands = this.bandRows(inner)
    this.wasBands = new Map(bands.map((el) => [pictureOwner(el) ?? '', { box: this.box(el, hostBox, scale), copy: undefined }]))
    const from = new Map<string, From>()
    for (const [id, el] of this.pictures(inner)) {
      const flyer = this.flyers.get(id)
      if (flyer) {
        // Its look now, part way between two: as it is.
        const look = flyer.cloneNode(true) as HTMLElement
        const now = flyer.querySelectorAll<HTMLElement>('*')
        look.querySelectorAll<HTMLElement>('*').forEach((copy, i) => {
          if (now[i]?.hasAttribute('data-flight-look')) copy.style.opacity = getComputedStyle(now[i]).opacity
        })
        look.style.transform = 'none'
        look.removeAttribute('data-picture-flyer')
        from.set(id, { box: this.box(flyer, hostBox, scale), look, width: flyer.offsetWidth, joined: !!el.closest('[data-rail-joined-agent]') || this.joined.has(id) })
      } else {
        const { holder, picture } = copyOf(el, el.closest('button'))
        Object.assign(picture.style, { position: 'absolute', left: '0', top: '0' })
        from.set(id, { box: this.box(el, hostBox, scale), look: holder, width: this.widthOf(el, scale), joined: !!el.closest('[data-rail-joined-agent]') })
      }
    }
    for (const f of from.values())
      f.look.querySelectorAll(PICTURE_WORDS + ', .dsl-dot, [data-rail-unread]').forEach((w) => {
        if (!w.closest(SLIM_MARK)) w.remove()
      })
    const still = inner.cloneNode(true) as HTMLElement
    still.style.opacity = getComputedStyle(inner).opacity
    still.setAttribute('data-picture-flight-still', '')
    still.inert = true
    // Its lists where they were scrolled to; nothing in it is found by id.
    const live = inner.querySelectorAll('*')
    const copy = still.querySelectorAll<HTMLElement>('*')
    const scrolled: Array<[number, number]> = []
    live.forEach((el, i) => {
      if (el.scrollTop > 0) scrolled.push([i, el.scrollTop])
      const id = el.matches(PICTURE) ? pictureOwner(el) : null
      if (id !== null && copy[i]) this.stillOwners.set(copy[i], id)
      if (bands.includes(el as HTMLElement)) this.wasBands.get(pictureOwner(el) ?? '')!.copy = copy[i]
      copy[i]?.removeAttribute('id')
      // Never announced or picked up as the real row.
      for (const a of ['data-home-row', 'data-project-id', 'data-rail-part', 'data-tour']) copy[i]?.removeAttribute(a)
    })
    // A flight under way goes on until the new layout is drawn (`fly`).
    this.from = from
    this.still = still
    this.scrolled = scrolled
  }

  /** After the swap, once the new layout is measured. `folding`: into the
   *  column. `move`: false with reduced motion. `quick`: a list, whose own
   *  pictures stay where they are: the list's slide (medium), not the tiles'
   *  (slow). `done` runs once everything
   *  has landed (not when another turn takes over). */
  fly(o: { folding: boolean; move: boolean; quick?: boolean; done: () => void }): void {
    const host = this.host()
    const inner = this.inner()
    const still = this.still
    if (!host || !inner || !still) return o.done()
    this.land()
    const turn = this.turn
    this.joined = new Set([...this.from].filter(([, f]) => f.joined).map(([id]) => id))
    const joinedNow = (el: Element): boolean => !!el.closest('[data-rail-joined-agent]')
    const slow = o.quick ? mediumMotionTiming() : slowMotionTiming()
    const fast = fastMotionTiming()
    const hostBox = host.getBoundingClientRect()
    const scale = boxScale()
    // Read everything first, then write.
    const now = o.move ? Array.from(this.pictures(inner)).filter(([id]) => this.from.has(id)) : []
    const boxes = now.map(([, el]) => this.box(el, hostBox, scale))
    const sizes = now.map(([, el]) => this.widthOf(el, scale))
    const [cutFrom, cutTo] = [this.wasCut, this.cut(inner, hostBox, scale)]
    const lineNow = this.lineNow(inner, hostBox, scale)
    const panel = o.move ? this.panel() : null
    const wide = panel ? panel.getBoundingClientRect().width / scale : 0
    const whole = inner.offsetWidth - Math.min(wide, this.wasWide)
    const wordsLeft = Number(still.style.opacity) > 0.02
    const ways = now.map(([id], i): Way => ({ from: (this.from.get(id) as From).box, to: boxes[i] }))
    const lanes = now.map(([id, el], i) => ((this.from.get(id) as From).joined || joinedNow(el) ? laneBeside(ways[i], ways.filter((_, j) => j !== i), o.folding) : null))
    const plan = flightPlan({
      round: lanes.some((l) => l !== null),
      folding: o.folding,
      words: wordsLeft,
      share: panel && whole > 0 ? Math.abs(wide - this.wasWide) / whole : 1,
      slow,
      fast: fast.duration,
    })
    const timing = (p: { delay: number; duration: number }, easing = slow.easing): KeyframeAnimationOptions => ({ ...p, easing, fill: 'both' })
    const layer = document.createElement('div')
    layer.setAttribute('data-picture-flight', '')
    layer.setAttribute('aria-hidden', 'true')
    layer.inert = true
    // The tiles' own look (their stylesheet sits under it).
    layer.className = 'dsl-root'
    layer.appendChild(still)
    const list = document.createElement('div')
    list.setAttribute('data-picture-flight-list', '')
    layer.appendChild(list)
    const start: Array<() => Animation> = []
    now.forEach(([id, el], i) => {
      const box = boxes[i]
      const was = this.from.get(id) as From
      const lane = lanes[i]
      const s = box.width > 0 ? was.box.width / box.width : 1
      // Up and down is the outer box's, across and the size the inner's.
      const outer = document.createElement('div')
      Object.assign(outer.style, { position: 'absolute', left: `${box.left}px`, top: `${box.top}px`, width: `${box.width}px`, height: `${box.height}px` })
      const flyer = document.createElement('div')
      flyer.setAttribute('data-picture-flyer', id)
      Object.assign(flyer.style, { position: 'relative', width: '100%', height: '100%', transformOrigin: '0 0' })
      // The look it had gives way to the look it gets half way across, in one
      // frame, while it is at its fastest: never both at once (a glyph is
      // see-through), never neither.
      const before = document.createElement('div')
      before.setAttribute('data-flight-look', '')
      Object.assign(before.style, { position: 'absolute', left: '0', top: '0', width: `${was.width}px`, height: `${was.width}px`, transformOrigin: '0 0', transform: `scale(${was.width > 0 ? box.width / was.width : 1})` })
      before.appendChild(was.look)
      const after = document.createElement('div')
      after.setAttribute('data-flight-look', '')
      Object.assign(after.style, { position: 'absolute', inset: '0' })
      const { holder, picture } = copyOf(el, el.closest('button'))
      Object.assign(picture.style, { position: 'absolute', left: '0', top: '0', width: `${sizes[i]}px`, height: `${sizes[i]}px` })
      after.appendChild(holder)
      flyer.append(before, after)
      outer.appendChild(flyer)
      ;(el.closest(LISTS) ? list : layer).appendChild(outer)
      this.flyers.set(id, flyer)
      el.setAttribute(FLYING, '')
      start.push(
        () => outer.animate([{ transform: `translateY(${was.box.top - box.top}px)` }, { transform: 'none' }], timing(plan.upDown)),
        () => (lane === null ? flyer.animate([{ transform: `translateX(${was.box.left - box.left}px) scale(${s})` }, { transform: 'none' }], timing(plan.across)) : flyer.animate(roundTheLane(was.box, box, lane, plan, o.folding, slow.easing), { duration: plan.total, fill: 'both' })),
        () => before.animate([{ opacity: 1 }, { opacity: 0 }], timing({ delay: plan.across.delay, duration: plan.across.duration / 2 }, 'step-end')),
        () => after.animate([{ opacity: 0 }, { opacity: 1 }], timing({ delay: plan.across.delay, duration: plan.across.duration / 2 }, 'step-end')),
      )
      picture.querySelectorAll(PICTURE_WORDS).forEach((w) => {
        if (!w.closest(SLIM_MARK)) start.push(() => w.animate([{ opacity: 0 }, { opacity: 1 }], timing(plan.wordsIn)))
      })
      for (const mark of [...before.querySelectorAll(SLIM_MARK), ...holder.querySelectorAll(SLIM_MARK)])
        // On the same clock and curve as the words it gives way to (the old
        // layout's fade folding, the new one's growing back): together they
        // always add up to one.
        start.push(() => mark.animate(o.folding ? [{ opacity: 0 }, { opacity: 1 }] : [{ opacity: 1 }, { opacity: 0 }], o.folding ? timing(plan.wordsOut, fast.easing) : timing(plan.wordsIn)))
    })
    // Reduced motion: the layouts cross-fade. The slim marks switch at once
    // instead: the old layout's go now; the new one's come once the old
    // layout's words are gone (folding; slid out they don't show).
    if (!o.move) {
      still.querySelectorAll<HTMLElement>(SLIM_MARK).forEach((m) => (m.style.opacity = '0'))
      if (o.folding) inner.querySelectorAll(SLIM_MARK).forEach((m) => start.push(() => m.animate([{ opacity: 0 }, { opacity: 1 }], { delay: plan.wordsOut.duration, duration: 1, easing: 'step-end', fill: 'both' })))
    }
    // In the still copy the pictures that travel are gone from their places.
    this.hideFlown(still, new Set(now.map(([id]) => id)))
    if (o.quick && o.move) this.standBands(inner, hostBox, scale)
    host.appendChild(layer)
    this.layer = layer
    // With the list's edge.
    const edge = timing(o.folding ? plan.upDown : plan.across)
    const line = this.flyLine({ inner, still, layer, now: lineNow, timing: o.move ? edge : null })
    // What only the taller list showed goes under the line, never across it.
    const less = cutTo[1] - cutFrom[1]
    const under = o.quick && o.move && less > 0 ? still.querySelector(LISTS) : null
    const copies = still.querySelectorAll('*')
    for (const [i, top] of this.scrolled) if (copies[i]) copies[i].scrollTop = top
    const wasWide = this.wasWide
    // The search field grows out of its magnifier, and back into it.
    const field = (root: HTMLElement): Element[] => (o.move ? Array.from(root.querySelectorAll('[data-home-palette-field]')) : [])
    const grown = cutOff([0, 0])
    const shut = 'inset(0 calc(100% - 36px) 0 0)'
    this.anims = [
      ...field(inner).map((el) => el.animate([{ clipPath: shut }, { clipPath: grown }], timing(plan.wordsIn))),
      ...field(still).map((el) => el.animate([{ clipPath: grown }, { clipPath: shut }], timing(plan.wordsOut, fast.easing))),
      list.animate([{ clipPath: cutOff(cutFrom) }, { clipPath: cutOff(cutTo) }], edge),
      ...line,
      ...(under ? [under.animate([{ clipPath: cutOff([0, 0]) }, { clipPath: cutOff([0, less]) }], edge)] : []),
      ...start.map((go) => go()),
      still.animate([{ opacity: still.style.opacity }, { opacity: 0 }], timing(plan.wordsOut, fast.easing)),
      inner.animate([{ opacity: 0 }, { opacity: 1 }], timing(o.move ? plan.wordsIn : { delay: 0, duration: slow.duration })),
      ...(panel && wasWide > 0 && wasWide !== wide ? [panel.animate([{ width: `${wasWide}px` }, { width: `${wide}px` }], timing(plan.across))] : []),
    ]
    this.still = null
    this.from = new Map()
    holdClock(this.anims)
    void Promise.allSettled(this.anims.map((a) => a.finished)).then(() => {
      if (this.turn !== turn) return
      this.land()
      o.done()
    })
  }

  private hideFlown(still: HTMLElement, flown: ReadonlySet<string>): void {
    for (const el of Array.from(still.querySelectorAll<HTMLElement>(PICTURE))) {
      const id = this.stillOwners.get(el)
      if (id !== undefined && flown.has(id)) el.setAttribute(FLYING, '')
      else el.removeAttribute(FLYING)
    }
  }

  /** Everything where it belongs, at once: the copies go, the real ones show. */
  land(): void {
    this.turn++
    for (const a of this.anims) a.cancel()
    this.anims = []
    this.layer?.remove()
    this.layer = null
    this.bands?.remove()
    this.bands = null
    this.line = null
    this.inner()?.querySelector(ACTIVE)?.removeAttribute(LINE_FLYING)
    // Its own band back at once: its colour transition stays out of it.
    this.inner()?.querySelectorAll<HTMLElement>(`[${BAND_FLYING}]`).forEach((el) => {
      el.setAttribute('data-band-landed', '')
      el.removeAttribute(BAND_FLYING)
      void getComputedStyle(el).backgroundColor
      el.removeAttribute('data-band-landed')
    })
    this.flyers.clear()
    this.inner()?.querySelectorAll(`[${FLYING}]`).forEach((el) => el.removeAttribute(FLYING))
  }
}

/** Start these motions' clocks at the next frame drawn. What was done just
 *  before can take a few frames; WebKit counts them, so the first frame seen
 *  would already be well on its way. */
export function holdClock(anims: readonly Animation[]): void {
  if (typeof requestAnimationFrame !== 'function' || anims.length === 0) return
  requestAnimationFrame(() => {
    for (const a of anims) if (a.playState === 'running') a.currentTime = 0
  })
}
