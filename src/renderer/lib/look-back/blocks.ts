// The drawing kit of "Your 2026": everything is made of square blocks with a
// double contour, after our own letters. Numbers, a moon, and one small
// figure per agent. Colours live here, not in the app's palettes: the look
// back has a look of its own, in a light and a dark form.

export type Ctx = CanvasRenderingContext2D

export const INK = '#17110F'
export const CREAM = '#F7F4EA'

/** The two colours numbers run through, top to bottom. */
export interface Tone {
  top: string
  bottom: string
}

/** An SVG path of filled cells and one of their outline, one unit per cell. */
export interface Shape {
  fill: string
  edge: string
  w: number
  h: number
}

export function shapeOf(rows: readonly string[]): Shape {
  let fill = ''
  let edge = ''
  const at = (x: number, y: number): boolean => rows[y]?.[x] === '1'
  rows.forEach((row, y) => {
    for (let x = 0; x < row.length; x++) {
      if (!at(x, y)) continue
      if (!at(x - 1, y)) {
        let n = 1
        while (at(x + n, y)) n++
        // A hair of overlap with the row below, so no seam shows.
        fill += `M${x} ${y}h${n}v${at(x, y + 1) ? 1.03 : 1}h${-n}z`
      }
      if (!at(x, y - 1)) edge += `M${x} ${y}h1`
      if (!at(x, y + 1)) edge += `M${x} ${y + 1}h1`
      if (!at(x - 1, y)) edge += `M${x} ${y}v1`
      if (!at(x + 1, y)) edge += `M${x + 1} ${y}v1`
    }
  })
  return { fill, edge, w: Math.max(...rows.map((r) => r.length)), h: rows.length }
}

// ── Numbers ─────────────────────────────────────────────────────────

const DIGITS: Record<string, string> = {
  0: '111101101101111',
  1: '110010010010111',
  2: '111001111100111',
  3: '111001111001111',
  4: '101101111001001',
  5: '111100111001111',
  6: '111100111101111',
  7: '111001001001001',
  8: '111101111101111',
  9: '111101111001111',
  '?': '111001011000010',
}
/** Half blocks taken off a digit's corners: its curves become steps. */
const STEPS: Record<string, string[]> = {
  0: ['0,0', '5,0', '0,9', '5,9'],
  2: ['0,0', '5,0'],
  3: ['5,0', '5,4', '5,5', '5,9'],
  5: ['5,0', '5,4', '5,9'],
  6: ['0,0', '5,4', '0,9', '5,9'],
  8: ['0,0', '5,0', '0,4', '5,4', '0,5', '5,5', '0,9', '5,9'],
  9: ['0,0', '5,0', '0,5', '5,9'],
}
/** With a block of air on both sides, so it hangs on neither digit. */
const COMMA = ['0000', '0000', '0000', '0000', '0000', '0000', '0000', '0000', '0110', '0110', '0010']
const PERCENT = ['1110000011', '1010000110', '1010001100', '1110001100', '0000011000', '0000110000', '0001100111', '0001100101', '0011000101', '0110000111', '0000000000']

function digit(ch: string): string[] {
  if (ch === ',') return COMMA
  if (ch === '%') return PERCENT
  const rows: string[] = []
  const cells = DIGITS[ch] ?? DIGITS[0]
  const steps = STEPS[ch] ?? []
  for (let y = 0; y < 10; y++) {
    let row = ''
    for (let x = 0; x < 6; x++) row += steps.includes(`${x},${y}`) ? '0' : cells[(y >> 1) * 3 + (x >> 1)]
    rows.push(row)
  }
  rows.push('000000')
  return rows
}

// Our own capitals, three by five like the digits.
const CAPITALS: Record<string, string> = {
  A: '111 101 111 101 101', B: '110 101 110 101 110', C: '111 100 100 100 111', D: '110 101 101 101 110', E: '111 100 110 100 111', F: '111 100 110 100 100',
  G: '1111 1000 1011 1001 1111', H: '101 101 111 101 101', I: '1 1 1 1 1', J: '001 001 001 101 111', K: '101 101 110 101 101', L: '100 100 100 100 111',
  M: '11111 10101 10101 10101 10101', N: '1001 1101 1011 1001 1001', O: '111 101 101 101 111', P: '111 101 111 100 100', Q: '1111 1001 1001 1011 1111', R: '111 101 110 101 101',
  S: '111 100 111 001 111', T: '111 010 010 010 010', U: '101 101 101 101 111', W: '10101 10101 10101 10101 11111', X: '101 101 010 101 101', Y: '101 101 111 010 010', Z: '111 001 010 100 111',
  ' ': '00 00 00 00 00', '.': '0 0 0 0 1', '-': '00 00 11 00 00',
}
/** Half blocks end it in a point; without them it is a U. */
const V = ['110011', '110011', '110011', '110011', '110011', '110011', '011110', '011110', '001100', '001100']
function glyph(ch: string): string[] {
  if (/[0-9,%]/.test(ch)) return digit(ch)
  if (ch === 'V') return [...V, '000000']
  const rows = (CAPITALS[ch] ?? CAPITALS[' ']).split(' ').map((r) => r.replace(/./g, '$&$&'))
  return [...rows.flatMap((r) => [r, r]), rows[0].replace(/1/g, '0')]
}
/** Can all of it be said in blocks? */
export const canSpell = (text: string): boolean => [...text].every((ch) => /[0-9,%V]/.test(ch) || ch in CAPITALS)

const words = new Map<string, Shape>()
/** Capitals and digits as one shape, ten blocks tall like a number. */
export function wordShape(text: string): Shape {
  let s = words.get(text)
  if (!s) {
    if (words.size > 200) words.clear()
    const glyphs = [...text].map(glyph)
    s = shapeOf(Array.from({ length: 11 }, (_, y) => glyphs.map((g) => g[y]).join('0')))
    words.set(text, s)
  }
  return s
}
/** A shape in one flat colour; `u` and `v` are a block's width and height. */
export function fillShape(c: Ctx, s: Shape, x: number, y: number, u: number, v: number, colour: string): void {
  const p = new Path2D(s.fill)
  c.save()
  c.translate(x, y)
  c.scale(u, v)
  c.fillStyle = colour
  c.fill(p)
  c.restore()
}

const numbers = new Map<string, Shape>()
/** A number's shape: ten blocks tall, a row below for the comma's tail. */
export function numberShape(text: string): Shape {
  let s = numbers.get(text)
  if (!s) {
    if (numbers.size > 600) numbers.clear()
    const glyphs = [...text].map(digit)
    s = shapeOf(Array.from({ length: 11 }, (_, y) => glyphs.map((g) => g[y]).join('0')))
    numbers.set(text, s)
  }
  return s
}

/** A number on a canvas; `u` is one block. */
export function drawNumber(c: Ctx, text: string, x: number, y: number, u: number, tone: Tone): void {
  const s = numberShape(text)
  const edge = new Path2D(s.edge)
  c.save()
  c.translate(x, y)
  c.scale(u, u)
  const g = c.createLinearGradient(0, 0, 0, 10)
  g.addColorStop(0, tone.top)
  g.addColorStop(1, tone.bottom)
  c.strokeStyle = g
  c.fillStyle = g
  c.lineWidth = 0.13
  c.lineCap = 'square'
  for (const off of [0.8, 0.45]) {
    c.save()
    c.translate(off, off)
    c.stroke(edge)
    c.restore()
  }
  c.fill(new Path2D(s.fill))
  c.restore()
}

const MOON = shapeOf(['0111100', '1111000', '1110000', '1110000', '1111001', '0111111', '0011110']).fill
export function drawMoon(c: Ctx, x: number, y: number, u: number): void {
  c.save()
  c.translate(x, y)
  c.scale(u, u)
  c.fillStyle = '#FFE9B8'
  c.fill(new Path2D(MOON))
  c.restore()
}

// ── The figures ─────────────────────────────────────────────────────
// Little office machines on two sturdy legs, each with one thing of its own
// (an antenna, a handle, steps, a flag, a brim, a mug's ear, …) and small
// dark eyes: two dots, two tall ones, one, or a slot.

interface Figure {
  rows: string[]
  /** Eyes as x, y, width, height in blocks. */
  eyes: Array<[number, number, number, number]>
}

const FIGURES: Figure[] = [
  // Antenna
  { rows: ['0000110000', '0000100000', '0111111110', '0111111110', '0111111110', '0111111110', '0111111110', '0111111110', '0011001100', '0011001100'], eyes: [[3, 4, 1, 1], [6, 4, 1, 1]] },
  // Handle
  { rows: ['0000000000', '0011111100', '0010000100', '1111111111', '1111111111', '1111111111', '1111111111', '1111111111', '0011001100', '0011001100'], eyes: [[2, 5, 6, 1]] },
  // Steps
  { rows: ['0111000000', '0111000000', '0111111000', '0111111000', '0111111110', '0111111110', '0111111110', '0111111110', '0110000110', '0110000110'], eyes: [[2, 4, 2, 2]] },
  // Flag
  { rows: ['1111000000', '1111000000', '1011111110', '1011111110', '1011111110', '1111111110', '0011111110', '0011111110', '0011000110', '0011000110'], eyes: [[4, 4, 1, 2], [7, 4, 1, 2]] },
  // Brim
  { rows: ['0011111100', '0011111100', '1111111111', '0011111100', '0011111100', '0011111100', '0011111100', '0011111100', '0011001100', '0011001100'], eyes: [[3, 4, 1, 1], [6, 4, 1, 1]] },
  // Mug
  { rows: ['0000000000', '0000000000', '1111111000', '1111111111', '1111111001', '1111111001', '1111111111', '1111111000', '1100011000', '1100011000'], eyes: [[1, 4, 1, 1], [4, 4, 1, 1]] },
  // Two posts
  { rows: ['1100000011', '1100000011', '1111111111', '1111111111', '1111111111', '1111111111', '1111111111', '1111111111', '0110000110', '0110000110'], eyes: [[2, 4, 1, 1], [7, 4, 1, 1]] },
  // Arms up
  { rows: ['1000000001', '1011111101', '1011111101', '1111111111', '0011111100', '0011111100', '0011111100', '0011111100', '0011001100', '0011001100'], eyes: [[3, 4, 4, 1]] },
  // Backpack
  { rows: ['0000000000', '0001111110', '0001111110', '1101111110', '1111111110', '1111111110', '1101111110', '0001111110', '0001100110', '0001100110'], eyes: [[5, 3, 1, 2], [7, 3, 1, 2]] },
  // Battlements
  { rows: ['1101100110', '1101100110', '1111111110', '1111111110', '1111111110', '1111111110', '1111111110', '1111111110', '0110001100', '0110001100'], eyes: [[4, 4, 2, 2]] },
  // Propeller
  { rows: ['1111111100', '0000110000', '0111111110', '0111111110', '0111111110', '0111111110', '0111111110', '0111111110', '0011001100', '0011001100'], eyes: [[3, 4, 1, 1], [6, 4, 1, 1]] },
  // Periscope
  { rows: ['0000001110', '0000001010', '0000001000', '1111111110', '1111111110', '1111111110', '1111111110', '1111111110', '0110000110', '0110000110'], eyes: [[2, 5, 1, 1], [5, 5, 1, 1]] },
]
/** Bright ones only: no brown, no grey. */
const COLOURS = ['#2F6BFF', '#C23BE0', '#F0A417', '#12A37F', '#8B5CF6', '#FF7A3D', '#0FA3C7', '#E5488F', '#7BB526', '#5563F0', '#F26B21', '#FA3647']
const ROUND = FIGURES.length

/** The colour of figure `i`: twelve figures in one colour each,
 *  then the same figures in other colours, so nobody has a double. */
export const colourOf = (i: number): string => COLOURS[(i + Math.floor(i / ROUND) * 5) % COLOURS.length]

/** A figure for each id: from the id itself, so an agent keeps it, and the next
 *  free one when it is taken, so twelve agents are twelve different figures. */
export function figuresOf(ids: readonly string[]): number[] {
  const out: number[] = []
  ids.forEach((id, i) => {
    let h = 2166136261
    for (let k = 0; k < id.length; k++) h = Math.imul(h ^ id.charCodeAt(k), 16777619)
    h ^= h >>> 15
    const round = Math.floor(i / ROUND) * ROUND
    const taken = new Set(out.slice(round))
    let k = (h >>> 0) % ROUND
    while (taken.has(round + k)) k = (k + 1) % ROUND
    out.push(round + k)
  })
  return out
}

let bodies: Array<{ fill: Path2D; edge: Path2D }> | null = null
/** A figure's body, its outline and its eyes, ten blocks high. */
export function figureOf(i: number): { fill: Path2D; edge: Path2D; eyes: Figure['eyes'] } {
  bodies ??= FIGURES.map((f) => {
    const p = shapeOf(f.rows)
    return { fill: new Path2D(p.fill), edge: new Path2D(p.edge) }
  })
  return { ...bodies[i % ROUND], eyes: FIGURES[i % ROUND].eyes }
}

export interface Pose {
  /** Where it looks, -1 to 1. */
  lookX?: number
  lookY?: number
  blink?: number
  asleep?: boolean
}

/** Where somebody can stand on figure `i`'s head: the lower side of it, away
 *  from a periscope, and how high that is in parts of its height. */
export function headOf(i: number): { side: 1 | -1; high: number } {
  const { rows } = FIGURES[i % ROUND]
  const high = (cols: number[]): number => 1 - rows.findIndex((r) => cols.some((x) => r[x] === '1')) / 10
  const [left, right] = [high([2, 3]), high([6, 7])]
  return left < right ? { side: -1, high: left } : { side: 1, high: right }
}

/** One agent, figure `i`: `x` its middle, `y` its feet, `s` its height. */
export function drawAgent(c: Ctx, i: number, x: number, y: number, s: number, pose: Pose = {}): void {
  if (s < 2) return
  const body = figureOf(i)
  const u = s / 10
  c.save()
  c.translate(x - s / 2, y - s)
  c.scale(u, u)
  const alpha = c.globalAlpha
  c.strokeStyle = colourOf(i)
  c.fillStyle = colourOf(i)
  c.lineWidth = Math.max(0.2, 1 / u)
  c.lineCap = 'square'
  c.globalAlpha = alpha * 0.75
  for (const off of s > 62 ? [1.3, 0.7] : [0.8]) {
    c.save()
    c.translate(off, off)
    c.stroke(body.edge)
    c.restore()
  }
  c.globalAlpha = alpha
  c.fill(body.fill)
  c.fillStyle = INK
  for (const [ex, ey, ew, eh] of body.eyes) {
    if (pose.asleep) {
      c.fillRect(ex, ey + eh - 0.4, ew, 0.4)
      continue
    }
    const open = eh * (1 - (pose.blink ?? 0) * 0.85)
    c.fillRect(ex + (pose.lookX ?? 0) * 0.45, ey + (eh - open) / 2 + (pose.lookY ?? 0) * 0.4, ew, open)
  }
  c.restore()
}

// ── Words on the canvas ─────────────────────────────────────────────

export const FACE = '"Avenir Next", "Segoe UI Variable Display", "Segoe UI", Roboto, "Helvetica Neue", "Noto Sans", Arial, "Liberation Sans", system-ui, sans-serif'

/** `text`, or as much of it as fits in `max`, cut cleanly with an ellipsis. */
export function fitText(c: Ctx, text: string, max: number): string {
  if (c.measureText(text).width <= max) return text
  const chars = [...text]
  let lo = 0
  let hi = chars.length
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1
    if (c.measureText(`${chars.slice(0, mid).join('').trimEnd()}…`).width <= max) lo = mid
    else hi = mid - 1
  }
  return lo === 0 ? '' : `${chars.slice(0, lo).join('').trimEnd()}…`
}

export interface LabelOptions {
  align?: CanvasTextAlign
  weight?: number
  /** The room it has; a longer text is cut. */
  max?: number
  /** Made smaller to fit instead of cut (a headline). */
  shrink?: boolean
  /** Drawn behind it, so lines never run through the letters. */
  plate?: string
}

export function drawLabel(c: Ctx, text: string, x: number, y: number, px: number, colour: string, o: LabelOptions = {}): void {
  c.font = `${o.weight ?? 600} ${px}px ${FACE}`
  if (o.shrink && o.max !== undefined) {
    const w = c.measureText(text).width
    if (w > o.max) {
      px = Math.floor((px * o.max) / w)
      c.font = `${o.weight ?? 600} ${px}px ${FACE}`
    }
  }
  c.textAlign = o.align ?? 'center'
  c.textBaseline = 'alphabetic'
  const shown = o.max === undefined ? text : fitText(c, text, o.max)
  if (!shown) return
  if (o.plate) {
    const w = c.measureText(shown).width + 8
    const left = c.textAlign === 'center' ? x - w / 2 : c.textAlign === 'right' ? x - w + 4 : x - 4
    c.fillStyle = o.plate
    c.fillRect(left, y - px, w, px * 1.32)
  }
  c.fillStyle = colour
  c.fillText(shown, x, y)
}

export function verticalTone(c: Ctx, tone: Tone, top: number, bottom: number): CanvasGradient {
  const g = c.createLinearGradient(0, top, 0, bottom)
  g.addColorStop(0, tone.top)
  g.addColorStop(1, tone.bottom)
  return g
}
