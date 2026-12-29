// The last screen of "Your 2026", and the picture a person may save of it: a
// board of flat tiles, tall or wide. On top a name for the year with the
// team's day (or the team itself), then one tile per number. One function
// draws both; the screen only gives it the time, and once that is up it is
// the saved picture exactly. No agent's name unless the person asks for it,
// and never a company, a server or anybody else's name.

import { CREAM, FACE, INK, canSpell, colourOf, drawLabel, figureOf, fillShape, headOf, wordShape, type Ctx } from './blocks'
import { loud, type BrandLook } from './brand-tone'
import type { LookBackDoc } from './doc'
import { countedSince, hourOfMost, shownName, yearFacts, yearTitle, type Fact } from './words'

export type Form = 'tall' | 'wide'
export const FORMS: Record<Form, { w: number; h: number }> = { tall: { w: 900, h: 1550 }, wide: { w: 1600, h: 900 } }

export interface PictureLook {
  brand: BrandLook
  product: string
  names: boolean
}

export interface Box {
  x: number
  y: number
  w: number
  h: number
}
type Skin = readonly [ground: string, ink: string]
export interface Tile extends Box {
  fact: Fact
  skin: Skin
  /** The little drawing at its right. */
  draw: 'hours' | 'pair' | 'apps' | null
}
export interface Board {
  form: Form
  hero: Box
  /** The team stands in the hero: there is no day of the team to draw. */
  crew: boolean
  title: string
  say: string
  tiles: Tile[]
  since: string
  /** Somebody on it could be named. */
  nameable: boolean
}

const GAP = 14
const BLUE: Skin = ['#2456F5', '#FFFFFF']
const LILAC: Skin = ['#CBB8FF', '#1D0F4A']
const GREEN: Skin = ['#17A673', '#04241A']
const SKY: Skin = ['#A9DCFF', '#06233A']
const RED: Skin = ['#D5203A', '#FFF6EC']
const PAPER: Skin = ['#FFF1D6', INK]
/** The most Apps drawn one by one. */
const MOST_APPS = 12

const sizes = (form: Form): { edge: number; pad: number; band: number; cap: number } => (form === 'tall' ? { edge: 18, pad: 38, band: 92, cap: 45 } : { edge: 16, pad: 34, band: 72, cap: 36 })

/** What stands where. With little to tell there are fewer tiles, and those
 *  that are left share the room: no hole, and no number that wasn't sent. */
export function boardOf(doc: LookBackDoc, form: Form): Board {
  const { night, talk, shipped } = doc.scenes
  const { w, h } = FORMS[form]
  const { edge, band } = sizes(form)
  const title = yearTitle(doc)
  const facts = yearFacts(doc)
  const earned = facts.find((f) => f.key === title.by)
  // What earned the title is said in the hero, not twice.
  const left = facts.filter((f) => f !== earned)
  const take = (...keys: Array<Fact['key']>): Fact | undefined => {
    const k = keys.map((key) => left.findIndex((f) => f.key === key)).find((i) => i >= 0) ?? 0
    return left.splice(k, 1)[0]
  }
  const between = left.some((f) => f.key === 'talk') ? take('talk') : undefined
  type Row = Array<{ fact: Fact; skin: Skin }>
  let rows: Row[] = []
  const row = (a: Fact | undefined, b: Fact | undefined, skins: [Skin, Skin]): void => {
    const r = [a, b].flatMap((fact, k) => (fact ? [{ fact, skin: skins[k] }] : []))
    if (r.length > 0) rows.push(r)
  }
  row(take('night', 'shipped', 'together'), take('together', 'shipped', 'days'), [BLUE, LILAC])
  const most = hourOfMost(doc)
  if (most) rows.push([{ fact: most, skin: GREEN }])
  row(take('you'), take('asked', 'shipped', 'days'), [SKY, RED])
  const last = between ?? take('shipped', 'days')
  if (last) rows.push([{ fact: last, skin: PAPER }])
  if (form === 'wide' && rows.length === 1) rows = rows[0].map((one) => [one])

  const crew = night === undefined
  const bottom = h - edge - 34
  const top = edge + band
  const least = crew && rows.length < 4 ? 740 : 600
  const hero: Box = form === 'tall'
    ? { x: edge, y: top, w: w - edge * 2, h: Math.max(least, bottom - top - rows.length * ((crew ? 220 : 240) + GAP)) }
    : { x: edge, y: top, w: rows.length > 0 ? 790 : w - edge * 2, h: bottom - top }
  const from = form === 'tall' ? { x: edge, y: hero.y + hero.h + GAP } : { x: hero.x + hero.w + GAP, y: top }
  const wide = w - edge - from.x
  const high = (bottom - from.y - GAP * (rows.length - 1)) / Math.max(1, rows.length)
  const known = (id: string | undefined): boolean => doc.agents.some((a) => a.id === id)
  const pair = known(talk?.busiest?.a) && known(talk?.busiest?.b)
  const tiles = rows.flatMap((r, k) => {
    // The first pair is uneven: its left number has the longer line.
    const first = r.length === 1 ? wide : ((wide - GAP) / 2) * (k === 0 ? 1.12 : 1)
    return r.map(({ fact, skin }, i): Tile => {
      const box = { x: i === 0 ? from.x : from.x + first + GAP, y: from.y + k * (high + GAP), w: i === 0 ? first : wide - first - GAP, h: high }
      const draw = fact.key === 'hour' ? 'hours' : fact.key === 'talk' && pair && r.length === 1 ? 'pair' : fact.key === 'shipped' && !fact.also && (shipped?.apps ?? 0) > 0 && (shipped?.apps ?? 0) <= MOST_APPS ? 'apps' : null
      return { ...box, fact, skin, draw }
    })
  })
  // The chart's day is among them: its share after hours is a tile or the title.
  const days = [...(earned ? [earned] : []), ...tiles.map((t) => t.fact)].map((f) => f.since)
  return { form, hero, crew, title: title.title, say: title.say, tiles, since: countedSince(days), nameable: (crew && doc.agents.length > 0) || tiles.some((t) => t.draw === 'pair') }
}

// ── Where the team stands ───────────────────────────────────────────

export interface Spot {
  /** Its middle, its feet and its height. */
  x: number
  y: number
  s: number
}
/** The first agent large in the middle. Everybody else stands on the floor, on
 *  somebody's shoulders or, once, on the big one's head: nobody in the air,
 *  and no face behind the big one. The outermost keep room for the widest
 *  figure, its tilt, its outline and its shadow. `front`: the big one's figure. */
export function crewSpots(n: number, b: Box, front: number): { big: Spot; others: Spot[] } {
  const floor = b.y + b.h
  const rest = Math.max(0, n - 1)
  // Two in a high room: one on the other.
  const tower = n === 2 && b.h > b.w * 0.7
  const size = tower
    ? Math.min(b.h * 0.6, b.w * 0.64)
    : Math.min(b.h * (n <= 1 ? 0.96 : n === 2 ? 0.9 : n <= 7 ? 0.8 : 0.68), b.w * (n <= 1 ? 0.72 : n === 2 ? 0.5 : 0.43))
  const big: Spot = { x: b.x + b.w * (n === 2 && !tower ? 0.36 : 0.5), y: floor + size * 0.06, s: size }
  const others: Spot[] = []
  const head = headOf(front)
  // The feet a little behind its edge.
  const step = size * (head.high - 0.11)
  const onHead = (s: number): Spot => ({ x: big.x + head.side * Math.min(b.w * 0.08, size * 0.2), y: floor - step, s })
  const columns = (at: number[], s: number, rise: number, count: number): void => {
    for (let k = 0; k < count; k++) others.push({ x: b.x + b.w * at[k % at.length], y: floor + 2 - Math.floor(k / at.length) * s * rise, s })
  }
  if (tower) others.push(onHead(Math.min(b.h * 0.42, b.w * 0.46)))
  else if (n === 2) others.push({ x: b.x + b.w * 0.77, y: floor + 2, s: Math.min(b.h * 0.8, b.w * 0.36) })
  else if (n > 2 && n <= 7) {
    const floors = Math.ceil(rest / 2)
    columns([0.185, 0.815], Math.min((b.h * 0.97) / (1 + (floors - 1) * 0.82), b.w * 0.29), 0.82, rest)
  } else if (n > 7 && n <= 13) {
    const s = Math.min((b.h * 0.97) / 2.64, b.w * 0.2)
    const top = rest === 11 ? 1 : 0
    columns([0.13, 0.87, 0.285, 0.715], s, 0.82, rest - top)
    if (top) others.push(onHead(s))
  } else if (n > 13) {
    // A crowd: towers on both sides, as large as fits.
    const side = b.w * 0.5 - size * 0.55
    for (let per = 2; per < 16; per++) {
      const wide = (side - 6) / (per + 0.12)
      const s = wide * 1.12
      const floors = Math.floor((b.h * 0.97 - s) / (s * 0.8)) + 1
      if (per * 2 * floors < rest - 1) continue
      columns(Array.from({ length: per * 2 }, (_, k) => {
        const x = (6 + ((k >> 1) + 0.62) * wide) / b.w
        return k % 2 ? 1 - x : x
      }), s, 0.8, rest - 1)
      others.push(onHead(Math.min(b.h - step, s * 1.7)))
      break
    }
  }
  return { big, others }
}

// ── Drawing ─────────────────────────────────────────────────────────

const clamp = (v: number, a: number, b: number): number => Math.max(a, Math.min(b, v))
/** How far something is that starts at `from` and takes `takes` seconds. */
const part = (t: number, from: number, takes: number): number => 1 - (1 - clamp((t - from) / takes, 0, 1)) ** 3
/** Seconds until everything stands. */
export const BOARD_TAKES = 3

const label = (c: Ctx, text: string, x: number, y: number, px: number, colour: string, max: number): void => drawLabel(c, text, x, y, px, colour, { align: 'left', max, shrink: true })

/** A flat tile; its corners are steps, like our letters'. */
function fillTile(c: Ctx, b: Box, colour: string): void {
  c.fillStyle = colour
  for (let q = 0; q < 3; q++) c.fillRect(b.x + (2 - q) * 9, b.y + q * 9, b.w - (2 - q) * 18, b.h - q * 18)
}
/** Block text from its top left corner, never wider than `max`. */
function blockText(c: Ctx, text: string, x: number, y: number, high: number, max: number, colour: string, stretch = 1): number {
  const shape = wordShape(text)
  const u = Math.min((high / 10) * stretch, max / shape.w)
  const v = Math.min(high / 10, u * 1.45)
  fillShape(c, shape, x, y + high - v * 10, u, v, colour)
  return shape.w * u
}

interface StickerLook {
  line?: string
  /** The outline in blocks. */
  thick: number
  shadow?: number
  tilt?: number
  lookX?: number
  lookY?: number
  asleep?: boolean
  /** Close enough to have a glint, brows and a smile. */
  face?: boolean
}
/** An agent with an outline, solid enough to stand on any colour. */
function drawSticker(c: Ctx, figure: number, p: Spot, o: StickerLook): void {
  const f = figureOf(figure)
  const [lx, ly] = [(o.lookX ?? 0) * 0.42, (o.lookY ?? 0) * 0.4]
  c.save()
  c.translate(p.x, p.y)
  c.rotate(((o.tilt ?? 0) * Math.PI) / 180)
  c.translate(-p.s / 2, -p.s)
  c.scale(p.s / 10, p.s / 10)
  c.lineJoin = 'miter'
  c.lineCap = 'square'
  if (o.shadow) {
    c.save()
    c.translate(o.shadow, o.shadow)
    c.fillStyle = INK
    c.strokeStyle = INK
    c.lineWidth = o.thick
    c.fill(f.fill)
    c.stroke(f.edge)
    c.restore()
  }
  if (o.thick > 0) {
    c.strokeStyle = o.line ?? INK
    c.lineWidth = o.thick * 2
    c.stroke(f.edge)
  }
  c.fillStyle = colourOf(figure)
  c.fill(f.fill)
  c.fillStyle = INK
  f.eyes.forEach(([x, y, w, h], k) => {
    if (o.asleep) return c.fillRect(x, y + h - 0.42, w, 0.42)
    c.fillRect(x + lx, y + ly, w, h)
    if (!o.face) return
    const glint = Math.min(0.34, w * 0.36)
    c.fillStyle = CREAM
    c.fillRect(x + lx + (lx > 0 ? w - glint - 0.12 : 0.12), y + ly + 0.12, glint, glint)
    c.fillStyle = INK
    // The brows' inner ends stand higher: curious, not cross.
    const two = f.eyes.length > 1
    const brow = y + ly - 0.52 - (two && k === 1 ? 0.16 : 0)
    const inner = two && k === 0
    c.fillRect(x - 0.12, brow + (inner ? 0.14 : 0), w * 0.55 + 0.12, 0.25)
    c.fillRect(x + w * 0.45, brow + (inner ? 0 : 0.14), w * 0.55 + 0.12, 0.25)
  })
  if (o.face && !o.asleep) {
    // A mouth that goes up at one end.
    const mid = f.eyes.reduce((a, e) => a + e[0] + e[2] / 2, 0) / f.eyes.length
    const low = Math.max(...f.eyes.map((e) => e[1] + e[3])) + 0.62
    c.fillRect(mid - 0.95, low, 1.7, 0.26)
    c.fillRect(mid + 0.62, low - 0.26, 0.3, 0.4)
    c.fillRect(mid + 0.84, low - 0.46, 0.26, 0.34)
  }
  c.restore()
}
/** A name on a small plate that stays inside `b`. */
function drawName(c: Ctx, text: string, x: number, y: number, px: number, max: number, b: Box): void {
  c.font = `700 ${px}px ${FACE}`
  const half = Math.min(max, c.measureText(text).width) / 2 + 6
  drawLabel(c, text, clamp(x, b.x + half, b.x + b.w - half), y, px, INK, { weight: 700, max, plate: CREAM })
}

/** The team in the hero: from above onto its places, one after another. */
function drawCrew(c: Ctx, doc: LookBackDoc, b: Box, names: boolean, t: number): void {
  const n = doc.agents.length
  if (n === 0) return
  const { big, others } = crewSpots(n, b, doc.agents[0].figure)
  // The one that wasn't at work when all the others were.
  const rest = doc.scenes.together?.resting ?? []
  const asleep = (i: number): boolean => doc.agents[i].retired || (rest.length === 1 && rest[0] === doc.agents[i].id)
  const falls = (i: number): number => (1 - part(t, 0.5 + i * Math.min(0.08, 1.2 / n), 0.6)) * (b.h + 60)
  c.save()
  c.beginPath()
  // Whoever comes in from above comes out from under the title.
  const over = Math.min(24, b.h * 0.05)
  c.rect(b.x, b.y - over, b.w, b.h + over)
  c.clip()
  others
    .map((p, k) => ({ p, k }))
    .sort((q, r) => q.p.y - r.p.y || r.k - q.k)
    .forEach(({ p, k }) =>
      drawSticker(c, doc.agents[k + 1].figure, { ...p, y: p.y - falls(k + 1) }, { asleep: asleep(k + 1), tilt: n > 13 ? 0 : [-3, 3, 2, -2][k % 4], lookX: p.x < big.x ? 0.7 : -0.7, shadow: 0.35, thick: clamp(40 / p.s, 0.2, 0.7) }),
    )
  drawSticker(c, doc.agents[0].figure, { ...big, y: big.y - falls(0) }, { face: true, asleep: asleep(0), lookX: 0.8, lookY: -0.4, tilt: -3, thick: 0.24, shadow: 0.4 })
  if (names) {
    c.globalAlpha *= part(t, 2, 0.4)
    others.forEach((p, k) => {
      // In a crowd the figures are smaller than a name.
      if (p.s > 70) drawName(c, shownName(doc.agents[k + 1]), p.x, p.y - 8, 16, p.s * 0.96, b)
    })
    drawName(c, shownName(doc.agents[0]), big.x, b.y + b.h - 18, 24, big.s, b)
  }
  c.restore()
}

/** The team's day, two hours a column: by day, and after hours. */
function drawDay(c: Ctx, doc: LookBackDoc, b: Box, t: number): void {
  const night = doc.scenes.night
  if (!night) return
  const late = (hour: number): boolean => hour < night.to || hour >= night.from
  let x = b.x
  for (const [text, colour] of [['My agents by day', INK], ['After hours', CREAM]]) {
    c.fillStyle = colour
    c.fillRect(x, b.y, 24, 24)
    label(c, text, x + 35, b.y + 21, 25, INK, b.w / 2)
    x += 35 + c.measureText(text).width + 34
  }
  const cols = Array.from({ length: 12 }, (_, k) => night.hours[k * 2] + night.hours[k * 2 + 1])
  const [top, base] = [b.y + 44, b.y + b.h - 34]
  const most = Math.max(1, ...cols)
  const step = (b.w + 8) / 12
  cols.forEach((v, k) => {
    const high = Math.max(8, (v / most) * (base - top)) * part(t, 0.6 + k * 0.05, 0.6)
    c.fillStyle = late(k * 2) ? CREAM : INK
    c.fillRect(b.x + k * step, base - high, step - 8, high)
    if (k % 3 === 0) label(c, ['Midnight', '6 AM', 'Noon', '6 PM'][k / 3], b.x + k * step, base + 34, 22, INK, step * 3)
  })
}

function drawTile(c: Ctx, doc: LookBackDoc, tile: Tile, pad: number, names: boolean, t: number): void {
  const [ground, ink] = tile.skin
  const { fact, draw } = tile
  fillTile(c, tile, ground)
  const alone = draw === 'hours' || draw === 'pair'
  const high = Math.min(tile.h * 0.5, 150)
  const top = tile.y + (tile.h - high - 50) / 2
  const x = tile.x + pad
  const right = tile.x + tile.w - pad
  if (fact.also) {
    // Two numbers of one rank: as high as each other, their words as large.
    const room = right - x
    const from = x + room * 0.42
    const [one, two] = [room * 0.36, room * 0.58]
    c.font = `600 31px ${FACE}`
    const px = Math.floor(31 * Math.min(1, one / c.measureText(fact.label).width, two / c.measureText(fact.also.label).width))
    const wide = Math.min(high * 0.112, one / wordShape(fact.value).w, two / wordShape(fact.also.value).w)
    for (const [text, word, at, max] of [[fact.value, fact.label, x, one], [fact.also.value, fact.also.label, from, two]] as const) {
      const rise = Math.min(high / 10, wide * 1.45)
      fillShape(c, wordShape(text), at, top + high - rise * 10, wide, rise, ink)
      label(c, word, at, top + high + 44, px, ink, max)
    }
    return
  }
  blockText(c, fact.value, x, top, high, alone ? tile.w * 0.37 : tile.w - pad * 2, ink, fact.value.length <= 3 ? 1.12 : 1)
  label(c, fact.label, x, top + high + 44, 31, ink, draw === 'hours' ? tile.w * 0.44 - pad - 12 : draw === 'pair' ? tile.w * 0.5 : tile.w - pad * 1.6)

  const hours = doc.scenes.you?.hours
  if (draw === 'hours' && hours) {
    const from = tile.x + tile.w * 0.44
    const step = (right - from) / 24
    const room = tile.h - 56
    const most = Math.max(1, ...hours)
    hours.forEach((v, k) => {
      const bar = Math.max(5, (v / most) * room) * part(t, 0.3 + k * 0.03, 0.5)
      c.fillStyle = v === most ? '#FFF1D6' : ink
      c.fillRect(from + k * step, tile.y + 28 + room - bar, step - 4, bar)
    })
  }
  if (draw === 'apps') {
    // One small window for each.
    const apps = doc.scenes.shipped?.apps ?? 0
    const per = apps <= 4 ? Math.min(2, apps) : apps <= 9 ? 3 : 4
    const u = Math.min((high * 0.98) / (Math.ceil(apps / per) * 6 - 1), Math.min(tile.w * 0.4, 190) / (per * 8 - 1))
    for (let k = 0; k < apps; k++) {
      if (t < 0.3 + k * 0.06) break
      const [wx, wy] = [right - (per * 8 - 1) * u + (k % per) * 8 * u, top + Math.floor(k / per) * 6 * u]
      c.fillStyle = ink
      c.fillRect(wx, wy, 7 * u, 5 * u)
      c.fillStyle = ground
      c.fillRect(wx + u * 0.8, wy + u * 1.7, 5.4 * u, 2.5 * u)
    }
  }
  const pair = doc.scenes.talk?.busiest
  if (draw === 'pair' && pair) {
    // The two that wrote to each other the most.
    const two = [pair.a, pair.b].map((id) => doc.agents.find((a) => a.id === id))
    const s = Math.min(tile.h * 0.5, tile.w * 0.17)
    const base = tile.y + tile.h - 26
    const u = s / 13
    two.forEach((a, k) => {
      if (!a) return
      const p = { x: right - s * (k === 0 ? 1.95 : 0.5), y: base + (1 - part(t, 0.3 + k * 0.15, 0.5)) * (s + 40), s }
      c.save()
      c.beginPath()
      c.rect(tile.x, tile.y, tile.w, tile.h)
      c.clip()
      drawSticker(c, a.figure, p, { thick: 0, lookX: k === 0 ? 1 : -1, asleep: a.retired })
      c.restore()
      if (names) {
        c.save()
        c.globalAlpha *= part(t, 0.8, 0.4)
        drawName(c, shownName(a), p.x, base + 9, 17, s * 1.35, tile)
        c.restore()
      }
      if (t < 0.9 + k * 0.4) return
      const dots = k === 0 ? 3 : 2
      const [bx, by] = k === 0 ? [right - s * 1.75, base - s - u * 6.5] : [right - s * 0.95, base - s - u * 4.2]
      c.fillStyle = ink
      c.fillRect(bx, by, u * (dots * 2 + 1), u * 3)
      c.fillRect(bx + u * (k === 0 ? 1 : 3), by + u * 3, u, u)
      c.fillStyle = ground
      for (let d = 0; d < dots; d++) c.fillRect(bx + u * (1 + d * 2), by + u, u, u)
    })
  }
}

/** The whole board, `t` seconds after it began; without `t`, finished. */
export function drawBoard(c: Ctx, doc: LookBackDoc, look: PictureLook, form: Form, t = BOARD_TAKES): Board {
  const board = boardOf(doc, form)
  const { w, h } = FORMS[form]
  const { edge, pad, band, cap } = sizes(form)
  const { hero } = board
  c.fillStyle = INK
  c.fillRect(0, 0, w, h)

  // Whose software, and whose year.
  const y = edge + (band - cap) / 2 - 7
  let x = edge + 8
  // Alone it is a little larger. A logo that didn't load spells nothing.
  const alone = look.brand.logo !== null && look.brand.spelled === true
  if (look.brand.logo) {
    const size = Math.round(alone ? cap * 1.55 : cap + 12)
    const top = y + (cap - size) / 2
    c.save()
    c.beginPath()
    c.roundRect(x, top, size, size, alone ? size * 0.2 : 10)
    c.clip()
    c.drawImage(look.brand.logo, x, top, size, size)
    c.restore()
    x += cap + 28
  }
  const product = look.product.toUpperCase()
  if (alone) {
    // Only the logo.
  } else if (canSpell(product)) blockText(c, product, x, y, cap, w * 0.42, CREAM)
  else label(c, look.product, x, y + cap, cap * 1.25, CREAM, w * 0.42)
  const mine = `MY ${doc.year}`
  const wide = (wordShape(mine).w * cap) / 10
  blockText(c, mine, w - edge - 8 - wide, y, cap, wide, CREAM)

  /** Each tile comes up into its place. */
  const rise = (from: number, draw: () => void): void => {
    const p = part(t, from, 0.55)
    if (p <= 0) return
    c.save()
    c.globalAlpha *= p
    c.translate(0, (1 - p) * 70)
    draw()
    c.restore()
  }
  rise(0, () => {
    fillTile(c, hero, loud(look.brand.tone.bottom))
    const [hx, hw] = [hero.x + pad, hero.w - pad * 2]
    label(c, 'What my year was', hx, hero.y + pad + 24, 30, INK, hw)
    const [ty, th] = [hero.y + pad + 60, 112]
    const mark = !board.crew && doc.agents.length > 0
    if (mark) {
      const figure = doc.agents[0].figure
      const near = ['#F0A417', '#FF7A3D', '#F26B21'].includes(colourOf(figure))
      drawSticker(c, figure, { x: hx + 52, y: ty + th, s: 100 }, { line: near ? CREAM : INK, thick: 0.6, lookX: 0.8 })
    }
    blockText(c, board.title, hx + (mark ? 118 : 0), ty, th, hw - (mark ? 118 : 0), INK, 1.4)
    label(c, board.say, hx, ty + th + 50, 34, INK, hw)
    const under = ty + th + 84
    if (board.crew) drawCrew(c, doc, { x: hero.x + 18, y: under, w: hero.w - 36, h: hero.y + hero.h - under }, look.names, t)
    else drawDay(c, doc, { x: hx, y: under, w: hw, h: hero.y + hero.h - pad - under }, t)
  })
  board.tiles.forEach((tile, k) => rise(0.35 + k * 0.12, () => drawTile(c, doc, tile, pad, look.names, t - 0.35 - k * 0.12)))
  if (board.since) label(c, `${board.since}.`, edge + 8, h - edge - 4, form === 'tall' ? 23 : 21, '#A39A8E', w - edge * 2 - 16)
  return board
}
