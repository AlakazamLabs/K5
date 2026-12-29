// The scenes of "Your 2026". The agents are the cast: the same figures walk
// from scene to scene. Each scene says where an agent stands (`place`) and
// draws the set behind and in front of them (`under`, `over`). `t` is seconds
// since the scene began; standing still (reduced motion) it is far past every
// entrance, and nothing that would move forever moves.

import { CREAM, colourOf, drawAgent, drawLabel, drawMoon, drawNumber, verticalTone, type Ctx, type Tone } from './blocks'
import { FORMS, drawBoard, type Form, type PictureLook } from './board'
import type { LookBackDoc, SceneId } from './doc'
import { formatCount, shownName } from './words'

export interface Rect {
  x: number
  y: number
  w: number
  h: number
}

/** What a scene draws with. */
export interface Frame {
  c: Ctx
  doc: LookBackDoc
  /** The free room above the words. */
  r: Rect
  /** The whole window. */
  width: number
  height: number
  ink: string
  ground: string
  tone: Tone
  still: boolean
  picture: PictureLook
  /** Where an agent is right now. */
  now: (i: number) => { x: number; y: number; s: number }
}

export interface Place {
  x: number
  y: number
  /** Height; 0 = not in this scene. */
  s: number
  asleep?: boolean
  lookDown?: boolean
}

export interface Scene {
  /** Ground, light and dark. */
  ground: [string, string]
  /** Always dark, whatever the app's theme. */
  dark?: boolean
  /** Agents follow something fast. */
  quick?: boolean
  /** Null: stay where you are for now. */
  place: (f: Frame, i: number, t: number) => Place | null
  under?: (f: Frame, t: number) => void
  over?: (f: Frame, t: number) => void
}

const clamp = (v: number, a: number, b: number): number => Math.max(a, Math.min(b, v))
export const ease = (v: number): number => 1 - (1 - clamp(v, 0, 1)) ** 3
/** A steady pseudo-random number for `k`. */
export const scatter = (k: number): number => {
  const v = Math.sin(k * 127.1 + 11.7) * 43758.5453
  return v - Math.floor(v)
}
/** Entrances one after another, but never longer than about a second in all. */
const turn = (i: number, n: number, step = 0.08): number => i * Math.min(step, 1.1 / Math.max(1, n))
const away = (f: Frame, i: number): Place => ({ ...f.now(i), s: 0 })
const at = (f: Frame, id: string): number => f.doc.agents.findIndex((a) => a.id === id)

/** The best way to stand `n` agents on a ledge `w` wide with `h` above it:
 *  how many in a row, and how tall. */
export function tiers(n: number, w: number, h: number): { per: number; s: number } {
  let best = { per: Math.max(1, n), s: 0 }
  for (let rows = 1; rows <= 6; rows++) {
    const per = Math.max(1, Math.ceil(n / rows))
    const s = Math.min((w / per) * 0.9, h / rows)
    if (s > best.s) best = { per, s }
  }
  return best
}

// ── The opening ─────────────────────────────────────────────────────

function yearLayout(f: Frame): { u: number; digits: Array<{ ch: string; x: number; y: number }> } {
  const { r } = f
  const tall = r.h > r.w * 0.85
  const y = String(f.doc.year)
  const rows = tall ? [y.slice(0, 2), y.slice(2)] : [y]
  const wide = tall ? 13 : 27
  // More room over the digits when more have to stand there.
  const head = f.doc.agents.length > 12 ? 5.4 : 2.9
  const u = Math.min((r.w * 0.94) / wide, (r.h * 0.98) / (rows.length * (head + 10.9)))
  const digits = rows.flatMap((row, k) =>
    [...row].map((ch, j) => ({ ch, x: r.x + (r.w - wide * u) / 2 + j * 7 * u, y: r.y + r.h - (rows.length - k) * (head + 10.9) * u + head * u })),
  )
  return { u, digits }
}
/** Which digits a small cast stands on. */
const SEATS: Record<number, number[]> = { 1: [2], 2: [1, 2], 3: [0, 1, 2], 4: [0, 1, 2, 3] }

const open: Scene = {
  ground: ['#F7F4EA', '#17110F'],
  under(f, t) {
    const g = yearLayout(f)
    g.digits.forEach((d, k) => {
      const p = ease((t - 0.1 - k * 0.09) / 0.7)
      if (p <= 0) return
      f.c.globalAlpha = p
      drawNumber(f.c, d.ch, d.x, d.y + (1 - p) * 60, g.u, f.tone)
      f.c.globalAlpha = 1
    })
  },
  place(f, i, t) {
    const n = f.doc.agents.length
    if (t < 0.7 + turn(i, n)) return null
    const g = yearLayout(f)
    const seats = SEATS[n]
    const share = seats ? 1 : Math.ceil(n / 4)
    const digit = g.digits[seats ? seats[i] : Math.floor(i / share)]
    const k = seats ? 0 : i % share
    const { per, s } = tiers(share, 6 * g.u, (n > 12 ? 5.3 : 2.7) * g.u)
    const row = Math.floor(k / per)
    const inRow = Math.min(per, share - row * per)
    const hop = f.still || row > 0 ? 0 : Math.max(0, Math.sin(t * 1.5 - i * 0.55)) ** 8 * g.u * (n > 12 ? 0 : 0.6)
    return { x: digit.x + 3 * g.u + ((k % per) - (inRow - 1) / 2) * ((6 * g.u) / per), y: digit.y - row * s - hop, s, asleep: f.doc.agents[i].retired }
  },
}

/** The very beginning: no year to tell yet, one friendly scene. */
const begun: Scene = {
  ground: ['#F7F4EA', '#17110F'],
  under(f, t) {
    const p = ease((t - 0.1) / 0.7)
    const { c, r } = f
    c.globalAlpha = p
    const w = Math.min(r.w * 0.6, 460)
    c.fillStyle = verticalTone(c, f.tone, r.y + r.h * 0.86, r.y + r.h)
    c.fillRect(r.x + r.w / 2 - (w * p) / 2, r.y + r.h * 0.88, w * p, Math.max(8, r.h * 0.03))
    c.strokeStyle = f.tone.bottom
    c.lineWidth = 1.5
    for (const off of [6, 12]) c.strokeRect(r.x + r.w / 2 - (w * p) / 2 + off, r.y + r.h * 0.88 + off, w * p, Math.max(8, r.h * 0.03))
    // Nobody yet: the first to come stands in for them.
    if (f.doc.agents.length === 0) drawAgent(c, 0, r.x + r.w / 2, r.y + r.h * 0.88 - (1 - p) * r.h * 0.5, Math.min(r.h * 0.5, r.w * 0.5, 240), { lookY: 0.4 })
    c.globalAlpha = 1
  },
  place(f, i, t) {
    if (i > 5) return away(f, i)
    if (t < 0.4 + i * 0.15) return null
    const n = Math.min(6, f.doc.agents.length)
    const s = Math.min(f.r.h * 0.42, (f.r.w * 0.8) / n, 190)
    return { x: f.r.x + f.r.w / 2 + (i - (n - 1) / 2) * s * 1.1, y: f.r.y + f.r.h * 0.88, s }
  },
}

/** Somebody has been here, but who? Four figures look at an empty name. */
const whose: Scene = {
  ground: ['#ECE9F6', '#171327'],
  place: (f, i) => away(f, i),
  under(f, t) {
    const { c, r } = f
    const floor = r.y + r.h - 18
    const p = ease((t - 0.1) / 0.6)
    c.fillStyle = f.ink
    c.fillRect(r.x, floor, r.w * p, 3)
    const u = Math.min((r.h * 0.74) / 10.9, (r.w * 0.24) / 6.8)
    c.globalAlpha = p
    drawNumber(c, '?', r.x + r.w / 2 - 3.2 * u, floor - 10.8 * u - (1 - p) * 40, u, f.tone)
    const s = Math.min(r.h * 0.34, r.w * 0.17, 150)
    ;[-1.72, -0.66, 0.66, 1.72].forEach((k, i) => {
      const q = ease((t - 0.35 - i * 0.14) / 0.6)
      if (q <= 0) return
      c.globalAlpha = q
      const side = Math.sign(k)
      const x = r.x + r.w / 2 + side * (3.6 * u + (Math.abs(k) - 0.02) * s)
      const hop = f.still ? 0 : Math.max(0, Math.sin(t * 1.6 - i * 1.4)) ** 8 * s * 0.12
      drawAgent(c, [3, 0, 5, 7][i], x, floor - hop - (1 - q) * r.h * 0.6, s, { lookX: -side, lookY: -0.4 })
    })
    c.globalAlpha = 1
  },
}

// ── What you did ────────────────────────────────────────────────────

/** "You" in a box: the person, never drawn as an agent. */
function drawYou(f: Frame, x: number, y: number, z: number): void {
  const { c } = f
  c.strokeStyle = f.ink
  c.lineWidth = 1.4
  for (const off of [z * 0.17, z * 0.09]) c.strokeRect(x - z / 2 + off, y - z / 2 + off, z, z)
  c.fillStyle = f.ground
  c.fillRect(x - z / 2, y - z / 2, z, z)
  c.lineWidth = 3
  c.strokeRect(x - z / 2, y - z / 2, z, z)
  drawLabel(c, 'You', x, y + z * 0.12, z * 0.34, f.ink, { weight: 700 })
}

function youLayout(f: Frame): { you: [number, number]; z: number; top: number; big: number; floor: number; mid: number; crowd: number; slots: Array<[number, number]> } {
  const { r, doc } = f
  const top = doc.scenes.you?.top ? at(f, doc.scenes.you.top.id) : -1
  const n = doc.agents.length - (top >= 0 ? 1 : 0)
  const floor = r.y + r.h - 16
  const big = top < 0 ? 0 : Math.min(r.h * 0.5, r.w * 0.34, 250)
  const mid = r.x + r.w * 0.6
  // The others stand on the same floor, left and right of the one in front.
  const free = r.w - (big > 0 ? big * 1.35 : 0)
  const crowd = Math.min(r.h * (top < 0 ? 0.34 : 0.2), (free / Math.max(1, n)) * 0.86, 96)
  const s = Math.max(crowd, 26)
  const gap = s * 1.14
  // x and row; a second and third row stand on the first.
  const slots: Array<[number, number]> = []
  const [lo, hi] = [r.x + s / 2, r.x + r.w - s / 2]
  if (big === 0) {
    const fit = Math.max(1, Math.min(n, Math.floor(r.w / gap)))
    for (let k = 0; k < Math.min(n, fit * 3); k++) slots.push([r.x + r.w / 2 + ((k % fit) - (fit - 1) / 2) * gap, Math.floor(k / fit)])
  } else {
    for (let row = 0; row < 3 && slots.length < n; row++) {
      let left = mid - big * 0.66 - s / 2
      let right = mid + big * 0.72 + s / 2
      while (slots.length < n && (left >= lo || right <= hi)) {
        if (right <= hi) slots.push([right, row])
        if (left >= lo && slots.length < n) slots.push([left, row])
        right += gap
        left -= gap
      }
    }
  }
  const z = clamp(r.h * 0.2, 58, 108)
  return { you: [r.x + Math.max(z * 0.7, r.w * 0.13), r.y + z * 0.75], z, top, big, floor, mid, crowd: s, slots }
}

const you: Scene = {
  ground: ['#F3E6E1', '#1E1210'],
  under(f, t) {
    const g = youLayout(f)
    const { c } = f
    c.fillStyle = f.ink
    c.fillRect(f.r.x, g.floor, f.r.w * ease(t / 0.8), 3)
    if (f.still || t < 0.9) return
    // Your messages, one little block each, on their way.
    const goal = (k: number): number => (g.top >= 0 && k % 3 !== 0 ? g.top : Math.floor(scatter(k) * f.doc.agents.length))
    for (let k = 0; k < 26; k++) {
      const clock = (t - 0.9) * 0.42 + k / 26
      const v = clock % 1
      if (clock < 1 && v < k / 26) continue
      const i = goal(k + Math.floor(clock) * 26)
      const to = f.now(i)
      if (to.s < 4) continue
      const [x0, y0] = g.you
      const [x1, y1] = [to.x, to.y - to.s * 0.6]
      const lift = Math.min(f.r.h * 0.34, Math.abs(x1 - x0) * 0.4)
      const z = 6 + scatter(k + 40) * 8
      c.globalAlpha = Math.min(1, v * 8, (1 - v) * 8)
      c.fillStyle = colourOf(f.doc.agents[i].figure)
      c.fillRect(x0 + (x1 - x0) * v - z / 2, y0 + (y1 - y0) * v - Math.sin(v * Math.PI) * lift * (0.4 + scatter(k + 80) * 0.6) - z / 2, z, z)
    }
    c.globalAlpha = 1
  },
  place(f, i, t) {
    const g = youLayout(f)
    if (t < 0.15 + turn(i, f.doc.agents.length, 0.05)) return null
    if (i === g.top) return { x: g.mid, y: g.floor - (f.still ? 0 : Math.abs(Math.sin(t * 2)) * g.big * 0.03), s: g.big }
    const slot = g.slots[i - (g.top >= 0 && i > g.top ? 1 : 0)]
    return slot === undefined ? away(f, i) : { x: slot[0], y: g.floor - slot[1] * g.crowd, s: g.crowd, asleep: f.doc.agents[i].retired }
  },
  over(f, t) {
    const g = youLayout(f)
    f.c.globalAlpha = ease((t - 0.2) / 0.4)
    drawYou(f, g.you[0], g.you[1], g.z)
    if (g.top >= 0) {
      f.c.globalAlpha = ease((t - 1) / 0.4)
      drawLabel(f.c, shownName(f.doc.agents[g.top]), g.mid, g.floor - g.big * 1.1, clamp(g.big * 0.1, 14, 22), f.ink, { weight: 700, max: f.r.w * 0.42, plate: f.ground })
    }
    f.c.globalAlpha = 1
  },
}

// ── What they told each other ───────────────────────────────────────

interface Ring {
  s: number
  x: number
  y: number
  z: number
  /** By place in the ring. */
  at: Array<[number, number]>
  room: number
}
function ringLayout(f: Frame): Ring {
  const { r } = f
  const n = Math.max(1, f.doc.scenes.talk?.ring.length ?? 1)
  const s = Math.min(r.h * 0.18, r.w * 0.14, 92)
  const [x, y] = [r.x + r.w / 2, r.y + r.h / 2 - 6]
  const rx = Math.min(r.w / 2 - s * 0.75, r.h * 1.05)
  const ry = r.h / 2 - s * 0.55 - (r.w < 560 ? 34 : 16)
  // Equal steps along the ellipse itself, so neighbours never touch.
  const STEPS = 360
  const along: number[] = [0]
  const point = (k: number): [number, number] => {
    const a = -Math.PI / 2 + (k / STEPS) * Math.PI * 2
    return [x + Math.cos(a) * rx, y + Math.sin(a) * ry]
  }
  for (let k = 1; k <= STEPS; k++) {
    const [a, b] = [point(k - 1), point(k)]
    along.push(along[k - 1] + Math.hypot(a[0] - b[0], a[1] - b[1]))
  }
  const whole = along[STEPS]
  const spots = Array.from({ length: n }, (_, i): [number, number] => {
    const want = (((i + 0.5) / n) * whole) % whole
    return point(Math.max(0, along.findIndex((d) => d >= want)))
  })
  return { s: Math.min(s, (whole / n) * 0.74), x, y, z: clamp(s * 0.8, 44, 72), at: spots, room: (whole / n) * 0.96 }
}
/** The bend of a line: inward, but round the person, never through them. */
function bend(g: Ring, a: [number, number], b: [number, number]): [number, number] {
  const mid: [number, number] = [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2]
  // How near the curve over `q` comes to the middle.
  const near = (q: [number, number]): number => {
    let d = Infinity
    for (let k = 1; k < 16; k++) {
      const v = k / 16
      const o = 1 - v
      d = Math.min(d, Math.hypot(o * o * a[0] + 2 * o * v * q[0] + v * v * b[0] - g.x, o * o * a[1] + 2 * o * v * q[1] + v * v * b[1] - g.y))
    }
    return d
  }
  const [dx, dy] = [b[0] - a[0], b[1] - a[1]]
  const len = Math.hypot(dx, dy) || 1
  // The side the line already leans to, seen from the middle.
  const side = (mid[0] - g.x) * -dy + (mid[1] - g.y) * dx >= 0 ? 1 : -1
  // As far in as is still clear of them; else a little out, no more than it needs.
  for (const pull of [0.45, 0.25, 0]) {
    const q: [number, number] = [mid[0] + (g.x - mid[0]) * pull, mid[1] + (g.y - mid[1]) * pull]
    if (near(q) > g.z) return q
  }
  let q = mid
  for (let out = 0.4; out <= 3; out += 0.2) {
    q = [mid[0] + (-dy / len) * side * g.z * out, mid[1] + (dx / len) * side * g.z * out]
    if (near(q) > g.z) break
  }
  return q
}

const talk: Scene = {
  ground: ['#ECE9F6', '#171327'],
  under(f, t) {
    const s = f.doc.scenes.talk
    if (!s) return
    const g = ringLayout(f)
    const { c } = f
    const most = Math.max(1, ...s.links.map((l) => l.count))
    s.links.forEach((l, k) => {
      const p = ease((t - 0.8 - k * 0.05) / 0.6)
      if (p <= 0) return
      const w = Math.sqrt(l.count / most)
      const [a, b] = [g.at[s.ring.indexOf(l.a)], g.at[s.ring.indexOf(l.b)]]
      const q = bend(g, a, b)
      c.globalAlpha = (0.12 + 0.34 * w) * p
      c.strokeStyle = f.ink
      c.lineWidth = 1 + w * 5
      c.beginPath()
      c.moveTo(...a)
      c.quadraticCurveTo(...q, ...b)
      c.stroke()
      c.globalAlpha = p
      if (!f.still) {
        const m = Math.ceil(w * 4)
        for (let j = 0; j < m; j++) {
          let v = (t * (0.18 + w * 0.14) + j / m + scatter(k)) % 1
          const back = j % 2 === 1
          if (back) v = 1 - v
          const o = 1 - v
          const z = 5 + w * 6
          c.fillStyle = colourOf(f.doc.agents[at(f, back ? l.b : l.a)].figure)
          c.fillRect(o * o * a[0] + 2 * o * v * q[0] + v * v * b[0] - z / 2, o * o * a[1] + 2 * o * v * q[1] + v * v * b[1] - z / 2, z, z)
        }
      }
      c.globalAlpha = 1
    })
    c.globalAlpha = ease((t - 0.1) / 0.4)
    drawYou(f, g.x, g.y, g.z)
    c.globalAlpha = 1
  },
  place(f, i, t) {
    const s = f.doc.scenes.talk
    const k = s ? s.ring.indexOf(f.doc.agents[i].id) : -1
    if (!s || k < 0) return away(f, i)
    if (t < 0.15 + k * 0.05) return null
    const g = ringLayout(f)
    return { x: g.at[k][0], y: g.at[k][1] + g.s / 2 + (f.still ? 0 : Math.sin(t * 1.7 + k) * 2), s: g.s }
  },
  over(f, t) {
    const s = f.doc.scenes.talk
    if (!s) return
    const g = ringLayout(f)
    const all = g.room >= 92
    f.c.globalAlpha = ease((t - 1) / 0.5)
    s.ring.forEach((id, k) => {
      if (!all && id !== s.busiest?.a && id !== s.busiest?.b) return
      const [x, y] = g.at[k]
      // Side by side, neither name reaches the other's figure.
      const other = s.busiest && !all ? g.at[s.ring.indexOf(id === s.busiest.a ? s.busiest.b : s.busiest.a)] : null
      const close = other != null && Math.abs(other[1] - y) < g.s * 2
      const max = all ? Math.min(130, g.room) : close ? clamp((Math.abs(other[0] - x) - g.s / 2) * 2, 40, 112) : 112
      // Close together: over the head in the upper half, inside the window.
      const over = !all && y < g.y
      drawLabel(f.c, shownName(f.doc.agents[at(f, id)]), all ? x : clamp(x, f.r.x + 40, f.r.x + f.r.w - 40), over ? y - g.s * 0.62 : y + g.s * 0.66 + 14, 13, f.ink, { max, plate: f.ground })
    })
    f.c.globalAlpha = 1
  },
}

// ── What they asked you ─────────────────────────────────────────────

const YES = '#12A37F'
const OTHER = '#2F6BFF'

/** Questions as cards: one each, or one for every few when there are many. */
export function cardsOf(total: number): { cards: number; each: number } {
  const each = [1, 2, 5, 10, 20, 25, 50, 100, 200, 250, 500, 1000].find((e) => total / e <= 420) ?? Math.ceil(total / 420)
  return { cards: Math.ceil(total / each), each }
}
function cardLayout(f: Frame, n: number): { cols: number; size: number; x: number; y: number } {
  const { r } = f
  const h = r.h * 0.6
  const w = Math.min(r.w, h * 2.9)
  const cols = Math.max(1, Math.ceil(Math.sqrt((n * w) / h)))
  const rows = Math.ceil(n / cols)
  const size = Math.min(w / cols, h / rows, 64)
  return { cols, size, x: r.x + (r.w - Math.min(cols, n) * size) / 2, y: r.y + r.h - 34 - rows * size }
}
/** A number coprime to `n`, to spread the answers over the cards. */
function stride(n: number): number {
  const gcd = (a: number, b: number): number => (b === 0 ? a : gcd(b, a % b))
  for (const s of [37, 41, 43, 47, 53]) if (gcd(s, n) === 1) return s
  return 1
}

/** What the cards mean. "Other" only says something beside a permission. */
export function legendOf(s: { approved: number; declined: number; answered: number }, narrow: boolean): Array<readonly ['yes' | 'no' | 'other', string]> {
  if (s.approved + s.declined === 0) return []
  const other = narrow ? 'other' : s.answered === 1 ? 'other answer' : 'other answers'
  const all = [['yes', s.approved, 'approved'], ['no', s.declined, 'declined'], ['other', s.answered, other]] as const
  return all.filter(([, n]) => n > 0).map(([kind, n, word]) => [kind, `${formatCount(n)} ${word}`] as const)
}

const asked: Scene = {
  ground: ['#E4EFE8', '#0F1D18'],
  under(f, t) {
    const s = f.doc.scenes.asked
    if (!s) return
    const { c } = f
    const { cards, each } = cardsOf(s.total)
    const g = cardLayout(f, cards)
    const z = g.size * 0.8
    const by = stride(cards)
    const no = Math.round(s.declined / each)
    const other = Math.round(s.answered / each)
    const mark = (kind: 'yes' | 'no' | 'other', x: number, y: number, q: number): void => {
      if (kind === 'no') {
        c.strokeStyle = f.ink
        c.lineWidth = Math.max(1.5, q * 0.12)
        const e = c.lineWidth / 2
        c.strokeRect(x - q / 2 + e, y - q / 2 + e, Math.max(0, q - 2 * e), Math.max(0, q - 2 * e))
        return
      }
      c.fillStyle = kind === 'yes' ? YES : OTHER
      c.fillRect(x - q / 2, y - q / 2, q, q)
      if (kind === 'other') {
        c.fillStyle = f.ground
        c.fillRect(x - q * 0.22, y - q * 0.1, q * 0.44, q * 0.2)
      }
    }
    for (let k = 0; k < cards; k++) {
      const p = ease((t - 0.3 - (k / cards) * 1.4) / 0.3)
      if (p <= 0) continue
      const v = (k * by) % cards
      mark(v < no ? 'no' : v < no + other ? 'other' : 'yes', g.x + ((k % g.cols) + 0.5) * g.size, g.y + (Math.floor(k / g.cols) + 0.5) * g.size - (1 - p) * 40, z * p)
    }
    c.globalAlpha = ease((t - 1.6) / 0.5)
    const legend = legendOf(s, f.r.w < 520)
    let x = Math.max(f.r.x, g.x)
    const y = f.r.y + f.r.h - 6
    for (const [kind, words] of legend) {
      mark(kind, x + 7, y - 5, 13)
      drawLabel(c, words, x + 20, y, 14, f.ink, { align: 'left' })
      x += 44 + c.measureText(words).width
    }
    if (each > 1 && x + 150 < f.r.x + f.r.w) drawLabel(c, `One card is ${each} questions`, x, y, 14, f.ink, { align: 'left', weight: 500 })
    c.globalAlpha = 1
  },
  place(f, i, t) {
    const s = f.doc.scenes.asked
    if (!s) return null
    const { cards } = cardsOf(s.total)
    const g = cardLayout(f, cards)
    // Those that asked, as many as fit in a row over the cards.
    const askers = f.doc.agents.flatMap((a, k) => (s.from === null || s.from.includes(a.id) ? [k] : []))
    const n = Math.min(askers.length, Math.max(4, Math.floor(f.r.w / 34)))
    const at = askers.indexOf(i)
    if (at < 0 || at >= n) return away(f, i)
    if (t < 0.1 + turn(at, n, 0.04)) return null
    const w = Math.max(Math.min(cards, g.cols) * g.size, Math.min(f.r.w, n * 60))
    const size = Math.max(18, Math.min((w / n) * 0.84, g.y - f.r.y - 14, 84))
    const hop = f.still ? 0 : Math.max(0, Math.sin(t * 2.2 - at * 0.7)) ** 6 * size * 0.16
    return { x: f.r.x + (f.r.w - w) / 2 + ((at + 0.5) * w) / n, y: g.y - 8 - hop, s: size, lookDown: true }
  },
}

// ── After hours ─────────────────────────────────────────────────────

interface NightBar {
  hour: number
  x: number
  v: number
  late: boolean
}
function nightLayout(f: Frame): { w: number; base: number; top: number; bars: NightBar[]; late: NightBar[] } {
  const { r } = f
  const s = f.doc.scenes.night
  const hours = s?.hours ?? []
  const n = r.w < 620 ? 12 : 24
  const step = 24 / n
  const w = Math.min(r.w / n, 60)
  const sum = Array.from({ length: n }, (_, j) => {
    let v = 0
    for (let k = 0; k < step; k++) v += hours[(12 + j * step + k) % 24] ?? 0
    return v
  })
  const most = Math.max(1, ...sum)
  const isLate = (h: number): boolean => (s ? (s.from > s.to ? h >= s.from || h < s.to : h >= s.from && h < s.to) : false)
  // Noon to noon, so the night is in the middle.
  const bars = sum.map((v, j): NightBar => ({ hour: (12 + j * step) % 24, x: r.x + (r.w - w * n) / 2 + j * w, v: v / most, late: isLate((12 + j * step) % 24) }))
  return { w, base: r.y + r.h - 24, top: r.h * 0.42, bars, late: bars.filter((b) => b.late) }
}

const night: Scene = {
  ground: ['#10132B', '#10132B'],
  dark: true,
  under(f, t) {
    const g = nightLayout(f)
    const { c } = f
    for (let k = 0; k < 70; k++) {
      c.globalAlpha = 0.25 + 0.6 * Math.abs(Math.sin((f.still ? 1 : t) * (0.4 + scatter(k) * 0.8) + k))
      c.fillStyle = CREAM
      const z = scatter(k + 9) < 0.2 ? 4 : 2
      c.fillRect(scatter(k + 99) * f.width, scatter(k + 199) * f.height * 0.62, z, z)
    }
    c.globalAlpha = 1
    const p = f.still ? 0.5 : (0.12 + t * 0.035) % 1
    const u = clamp(f.r.h * 0.026, 6, 13)
    drawMoon(c, f.r.x + p * (f.r.w - 7 * u), f.r.y + f.r.h * 0.2 * (1 - Math.sin(p * Math.PI)), u)
    g.bars.forEach((b, j) => {
      const h = g.top * b.v * ease((t - 0.25 - j * 0.03) / 0.7)
      c.fillStyle = b.late ? verticalTone(c, f.tone, g.base - g.top, g.base) : 'rgba(247, 244, 234, 0.26)'
      c.fillRect(b.x + 1.5, g.base - h, g.w - 3, h)
      if (b.hour % 6 === 0) drawLabel(c, { 0: 'Midnight', 6: '6 AM', 12: 'Noon', 18: '6 PM' }[b.hour] ?? '', b.x, g.base + 18, 13, CREAM, { align: 'left' })
    })
  },
  place(f, i, t) {
    const g = nightLayout(f)
    const n = f.doc.agents.length
    const seats = g.late.length
    if (seats === 0) return away(f, i)
    if (t < 0.7 + turn(i, n, 0.06)) return null
    // The busiest of the night in the middle, on top when there are two rows,
    // so its sign hides nobody; two deep at most.
    const busiest = f.doc.scenes.night?.busiest ? at(f, f.doc.scenes.night.busiest) : -1
    const middle = n > seats ? Math.min(seats + Math.floor(seats / 2), n - 1) : Math.floor(n / 2)
    const place = busiest < 0 ? i : i === busiest ? middle : i === middle ? busiest : i
    const level = Math.floor(place / seats)
    if (level > 1) return away(f, i)
    const seat = n <= seats ? Math.floor(((place + 0.5) * seats) / n) : place % seats
    const s = g.w * 0.9
    return { x: g.late[seat].x + g.w / 2, y: g.base - g.top * g.late[seat].v - level * s, s }
  },
  over(f, t) {
    const id = f.doc.scenes.night?.busiest
    const i = id ? at(f, id) : -1
    if (i < 0) return
    const p = f.now(i)
    // Its name on a small sign over its head, and over whoever stands beside.
    let y = p.y - p.s * 1.25
    f.doc.agents.forEach((_, k) => {
      const q = f.now(k)
      if (q.s > 2 && Math.abs(q.x - p.x) < 60 + q.s / 2) y = Math.min(y, q.y - q.s - 8)
    })
    f.c.globalAlpha = ease((t - 1.6) / 0.4)
    f.c.fillStyle = CREAM
    f.c.fillRect(p.x - 1, y, 2, Math.max(0, p.y - p.s - y))
    drawLabel(f.c, shownName(f.doc.agents[i]), p.x, y, 15, '#10132B', { weight: 700, max: 160, plate: CREAM })
    f.c.globalAlpha = 1
  },
}

// ── What went online ────────────────────────────────────────────────

const MOST_WINDOWS = 12
/** `apps`: how many of the `n` are windows; the rest are pages. */
function shipLayout(f: Frame): { n: number; apps: number; w: number; h: number; top: number; at: (k: number) => [number, number] } {
  const { r } = f
  const s = f.doc.scenes.shipped ?? { apps: 1, pages: 0 }
  const n = Math.min(MOST_WINDOWS, s.apps + s.pages)
  // More than fit: some of both, in their proportion.
  const share = Math.round((n * s.apps) / (s.apps + s.pages))
  const apps = s.apps === 0 ? 0 : s.pages === 0 ? n : clamp(share, 1, n - 1)
  let best = { cols: 1, h: 0 }
  const head = r.h * 0.2
  for (let cols = 1; cols <= n; cols++) {
    const h = Math.min((r.h - head) / Math.ceil(n / cols), r.w / cols / 1.35, r.h * 0.62)
    if (h > best.h) best = { cols, h }
  }
  const { cols, h } = best
  const w = h * 1.35
  const top = r.y + head + (r.h - head - h * Math.ceil(n / cols)) / 2
  return {
    n,
    apps,
    w,
    h,
    top,
    at: (k) => {
      const row = Math.floor(k / cols)
      const inRow = Math.min(cols, n - row * cols)
      return [r.x + r.w / 2 + ((k % cols) - inRow / 2) * w, top + row * h]
    },
  }
}

/** A page: upright, a folded corner, lines of text. */
function drawSheet(f: Frame, left: number, y: number, room: number, h: number, p: number, lit: number, colour: string): void {
  const { c } = f
  const w = Math.min(room, h * 0.8)
  const x = left + (room - w) / 2
  const fold = w * 0.24
  const outline = (off: number): void => {
    c.beginPath()
    c.moveTo(x + off, y + off)
    c.lineTo(x + off + w - fold, y + off)
    c.lineTo(x + off + w, y + off + fold)
    c.lineTo(x + off + w, y + off + h)
    c.lineTo(x + off, y + off + h)
    c.closePath()
  }
  c.globalAlpha = p
  c.strokeStyle = f.ink
  c.lineWidth = 1.2
  for (const off of [8, 4]) {
    outline(off)
    c.stroke()
  }
  outline(0)
  c.fillStyle = f.ground
  c.fill()
  c.globalAlpha = p * lit * 0.34
  c.fillStyle = colour
  c.fill()
  c.globalAlpha = p
  c.lineWidth = 2.5
  c.stroke()
  c.fillStyle = f.ink
  c.beginPath()
  c.moveTo(x + w - fold, y)
  c.lineTo(x + w - fold, y + fold)
  c.lineTo(x + w, y + fold)
  c.closePath()
  c.fill()
  for (const [k, long] of [0.5, 0.72].entries()) c.fillRect(x + w * 0.14, y + h * (0.14 + k * 0.11), w * long * (k === 0 ? 0.9 : 1), Math.max(2, h * 0.035))
  c.globalAlpha = 1
}

const shipped: Scene = {
  ground: ['#F1E9D8', '#1D160C'],
  under(f, t) {
    const g = shipLayout(f)
    const { c } = f
    for (let k = 0; k < g.n; k++) {
      const p = ease((t - 0.15 - k * 0.1) / 0.5)
      if (p <= 0) continue
      const m = g.w * 0.045
      const [x, y] = [g.at(k)[0] + m, g.at(k)[1] + m + (1 - p) * 50]
      const [w, h] = [g.w - m * 2, g.h - m * 2]
      const lit = ease((t - 0.9 - k * 0.16) / 0.25)
      const bar = h * 0.13
      if (k >= g.apps) {
        drawSheet(f, x, y, w, h, p, lit, colourOf(k))
        continue
      }
      c.globalAlpha = p
      c.strokeStyle = f.ink
      c.lineWidth = 1.2
      c.strokeRect(x + 8, y + 8, w, h)
      c.strokeRect(x + 4, y + 4, w, h)
      c.fillStyle = f.ground
      c.fillRect(x, y, w, h)
      c.globalAlpha = p * lit * 0.34
      c.fillStyle = colourOf(k)
      c.fillRect(x, y, w, h)
      c.globalAlpha = p
      c.fillStyle = f.ink
      c.fillRect(x, y, w, bar)
      c.fillStyle = lit > 0.5 ? '#7BE0B0' : f.ground
      c.fillRect(x + bar * 0.35, y + bar * 0.3, bar * 0.4, bar * 0.4)
      c.strokeStyle = f.ink
      c.lineWidth = 2.5
      c.strokeRect(x, y, w, h)
      c.globalAlpha = 1
    }
  },
  place(f, i, t) {
    const g = shipLayout(f)
    if (i < g.n) {
      if (t < 0.75 + i * 0.16) return null
      const [x, y] = g.at(i)
      return { x: x + g.w / 2, y: y + g.h - g.w * 0.045 - 2, s: g.h * 0.6 }
    }
    // The rest look down from the roof.
    const [left] = g.at(0)
    const roof = (f.r.x + f.r.w / 2 - left) * 2
    const s = clamp(Math.min(f.r.h * 0.16, 60), 20, 60)
    const fit = Math.max(1, Math.floor(roof / (s * 1.3)))
    const rest = Math.min(fit, f.doc.agents.length - g.n)
    const k = i - g.n
    if (k >= rest) return away(f, i)
    if (t < 0.3) return null
    return { x: f.r.x + f.r.w / 2 + (k - (rest - 1) / 2) * Math.min(s * 2.2, roof / rest), y: g.top + g.w * 0.045, s, lookDown: true }
  },
}

// ── All at once ─────────────────────────────────────────────────────

/** A pile of `n`: every row one shorter than the one below, and everybody
 *  above the floor stands on two. */
export function pileOf(n: number): { wide: number; rows: number; spots: Array<[number, number]> } {
  let wide = 1
  while ((wide * (wide + 1)) / 2 < n) wide++
  const spots: Array<[number, number]> = []
  let rows = 0
  for (let left = n; left > 0; rows++) {
    const full = wide - rows
    const k = Math.min(full, left)
    // A short last row keeps the places of a full one, near the middle.
    const from = Math.floor((full - k) / 2)
    for (let j = 0; j < k; j++) spots.push([from + j - (full - 1) / 2, rows])
    left -= k
  }
  return { wide, rows, spots }
}
function pileLayout(f: Frame): ReturnType<typeof pileOf> & { s: number; x: number; base: number; sleepers: number } {
  const { r } = f
  const s = f.doc.scenes.together
  const pile = pileOf(s?.working.length ?? 1)
  const sleepers = Math.min(2, s?.resting.length ?? 0)
  const size = Math.min((r.h - 14) / (pile.rows + 0.3), r.w / (pile.wide + sleepers * 0.95 + 0.6), 150)
  return { ...pile, s: size, x: r.x + r.w / 2 - sleepers * size * 0.45, base: r.y + r.h - 10, sleepers }
}

const together: Scene = {
  ground: ['#F7E9D9', '#1A130E'],
  under(f) {
    f.c.fillStyle = f.ink
    f.c.fillRect(f.r.x, pileLayout(f).base, f.r.w, 3)
  },
  place(f, i, t) {
    const s = f.doc.scenes.together
    if (!s) return null
    const g = pileLayout(f)
    const id = f.doc.agents[i].id
    const k = s.working.indexOf(id)
    if (k >= 0) {
      if (t < 0.15 + turn(k, s.working.length, 0.13)) return null
      const [col, row] = g.spots[k]
      return { x: g.x + col * g.s * 1.02 + (f.still ? 0 : Math.sin(t * 1.7) * row * row * 1.1), y: g.base - row * g.s, s: g.s }
    }
    const j = s.resting.indexOf(id)
    if (j < 0 || j >= g.sleepers) return away(f, i)
    return { x: Math.min(g.x + (g.wide / 2 + 0.75 + j * 0.95) * g.s, f.r.x + f.r.w - g.s * (0.45 + (g.sleepers - 1 - j) * 0.95)), y: g.base, s: g.s * 0.8, asleep: true }
  },
  over(f, t) {
    const s = f.doc.scenes.together
    if (!s) return
    const g = pileLayout(f)
    for (const id of s.resting.slice(0, g.sleepers)) {
      const a = f.now(at(f, id))
      for (let k = 0; k < 3; k++) {
        const p = f.still ? (k + 1) / 4 : (t * 0.35 + k / 3) % 1
        f.c.globalAlpha = Math.sin(p * Math.PI)
        drawLabel(f.c, 'z', a.x + a.s * (0.25 + p * 0.35), a.y - a.s * (1.05 + p * 0.75), 12 + p * g.s * 0.16, f.ink, { weight: 800 })
      }
    }
    f.c.globalAlpha = 1
  },
}

// ── The picture ─────────────────────────────────────────────────────

/** The form that is larger in the room there is, and where it stands. */
export function boardSpot(r: Rect): { form: Form; k: number; x: number; y: number } {
  const [tall, wide] = (['tall', 'wide'] as const).map((form) => {
    const { w, h } = FORMS[form]
    const k = Math.min(r.w / w, r.h / h, 1.2)
    return { form, k, x: r.x + (r.w - w * k) / 2, y: r.y + (r.h - h * k) / 2, area: w * h * k * k }
  })
  const { area: _, ...best } = wide.area > tall.area ? wide : tall
  return best
}
const picture: Scene = {
  ground: ['#E9E4D3', '#241A17'],
  // The figures leave behind it; those on it are the board's own.
  place: away,
  over(f, t) {
    const g = boardSpot(f.r)
    f.c.save()
    f.c.globalAlpha = ease(t / 0.4)
    f.c.translate(g.x, g.y)
    f.c.scale(g.k, g.k)
    drawBoard(f.c, f.doc, f.picture, g.form, f.still ? undefined : t)
    f.c.restore()
  },
}

export const SCENES: Record<SceneId, Scene> = { begun, whose, open, you, talk, asked, night, shipped, together, picture }
