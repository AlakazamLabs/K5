// The last screen and the picture saved from it: what stands on it for every
// kind of year, in both forms, and that the screen ends as the saved picture.

import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest'
import { lookBackSample, type SampleOptions } from '@/test-utils/look-back-sample'
import { BOARD_TAKES, FORMS, boardOf, crewSpots, drawBoard, type Form } from './board'
import { INK, canSpell, colourOf, headOf } from './blocks'
import { contrast, loud } from './brand-tone'
import { parseLookBack, type LookBackDoc } from './doc'
import { boardSpot } from './scenes'
import { formatCount, yearTitle } from './words'

type Scenes = Record<string, Record<string, unknown>>
const NONE = { state: 'none' }
function year(o: SampleOptions = {}, edit: (s: Scenes) => void = () => undefined): LookBackDoc {
  const raw = lookBackSample(o)
  const scenes = structuredClone(raw.scenes) as Scenes
  edit(scenes)
  const doc = parseLookBack({ ...raw, scenes })
  if (!doc) throw new Error('the sample was not read')
  return doc
}
/** Name, year, title, and what its tiles tell. */
const CASES: Array<[string, LookBackDoc, string, string[]]> = [
  ['twelve agents', year(), 'FULL CREW', ['night', 'shipped', 'hour', 'you', 'asked', 'talk']],
  ['one agent', year({ agents: 1 }), 'OPEN DOORS', ['night', 'days', 'hour', 'you', 'asked']],
  ['two agents and hardly a number', year({ agents: 2, member: true, quiet: true }, (s) => Object.assign(s.you, { messages: 7, days: 3 })), 'GOOD COMPANY', ['you', 'days']],
  ['five agents', year({ agents: 5 }), 'THEY TALK', ['night', 'together', 'hour', 'you', 'asked', 'shipped']],
  ['sixty agents', year({ agents: 60 }), 'FULL CREW', ['night', 'shipped', 'hour', 'you', 'asked', 'talk']],
  ['a Member', year({ member: true }), 'OPEN DOORS', ['you', 'days', 'hour', 'asked']],
  ['five digits', year({}, (s) => { s.you.messages = 24310 }), 'FULL CREW', ['night', 'shipped', 'hour', 'you', 'asked', 'talk']],
  ['more than half after hours', year({}, (s) => { s.night.percent = 58 }), 'UP LATE', ['shipped', 'together', 'hour', 'you', 'asked', 'talk']],
  ['a hundred answers', year({}, (s) => { Object.assign(s, { together: NONE, shipped: NONE }); s.talk.total = 6200 }), 'ASK ME FIRST', ['night', 'days', 'hour', 'you', 'talk']],
  ['forty days', year({}, (s) => { Object.assign(s, { together: NONE, shipped: NONE, asked: NONE }); s.talk.total = 900 }), 'HERE AGAIN', ['night', 'you', 'hour', 'talk']],
  ['good company', year({}, (s) => { Object.assign(s, { together: NONE, shipped: NONE, asked: NONE }); s.talk.total = 900; s.you.days = 31 }), 'GOOD COMPANY', ['night', 'days', 'hour', 'you', 'talk']],
  ['one message', year({ agents: 1, member: true, quiet: true }, (s) => Object.assign(s.you, { messages: 1, days: 1 })), 'GOOD COMPANY', ['you']],
  ['Apps and sites', year({ pages: 5 }), 'FULL CREW', ['night', 'shipped', 'sites', 'hour', 'you', 'asked', 'talk']],
  ['many of both', year({ pages: 1240 }, (s) => { s.shipped.apps = 1187; s.night.percent = 58 }), 'UP LATE', ['shipped', 'sites', 'hour', 'you', 'asked', 'talk']],
  ['five agents, Apps and sites', year({ agents: 5, pages: 5 }), 'THEY TALK', ['night', 'shipped', 'sites', 'hour', 'you', 'asked', 'together']],
  ['sites only', year({ pages: 5 }, (s) => { s.shipped.apps = 0 }), 'FULL CREW', ['night', 'sites', 'hour', 'you', 'asked', 'talk']],
  ['only the nights', year({}, (s) => { Object.assign(s, { you: NONE, talk: NONE, asked: NONE, shipped: NONE, together: NONE }); s.night.percent = 58 }), 'UP LATE', []],
]
const BOTH: Form[] = ['tall', 'wide']

/** A canvas that keeps every order it was given, with the state it was in. */
function recorder(letter = 0.55): { c: CanvasRenderingContext2D; orders: string[]; texts: string[]; fills: Array<{ box: number[]; colour: string }> } {
  let state: Record<string, unknown> = { font: '16px x', globalAlpha: 1, fillStyle: '' }
  const stack: Array<Record<string, unknown>> = []
  const orders: string[] = []
  const texts: string[] = []
  const fills: Array<{ box: number[]; colour: string }> = []
  const c = new Proxy({}, {
    get: (_, k: string) => {
      if (k in state) return state[k]
      if (k === 'measureText') return (s: string) => ({ width: s.length * letter * Number(/([\d.]+)px/.exec(String(state.font))?.[1]) })
      return (...a: unknown[]) => {
        if (k === 'save') stack.push({ ...state })
        if (k === 'restore') state = stack.pop() ?? state
        if (k === 'fillText') texts.push(String(a[0]))
        if (k === 'fillRect') fills.push({ box: a as number[], colour: String(state.fillStyle) })
        orders.push(`${k} ${JSON.stringify(a)} ${String(state.fillStyle)} ${String(state.globalAlpha)}`)
      }
    },
    set: (_, k: string, v) => {
      state[k] = v
      return true
    },
  })
  return { c: c as CanvasRenderingContext2D, orders, texts, fills }
}
const LOOK = { brand: { tone: { top: '#FA3647', bottom: '#FF9A1F' }, logo: null }, product: 'Acme', names: false }
beforeAll(() => void vi.stubGlobal('Path2D', class { constructor(readonly d: string) {} }))
afterAll(() => void vi.unstubAllGlobals())

describe.each(BOTH)('the board, %s', (form) => {
  const { w, h } = FORMS[form]
  it.each(CASES)('closes without a hole for %s', (_, doc, title, keys) => {
    const { hero, tiles, ...board } = boardOf(doc, form)
    expect(board.title).toBe(title)
    expect(tiles.map((t) => t.fact.key)).toEqual(keys)
    const edge = hero.x
    const all = [hero, ...tiles]
    expect(Math.max(...all.map((t) => t.x + t.w))).toBeCloseTo(w - edge, 6)
    expect(Math.max(...all.map((t) => t.y + t.h))).toBeCloseTo(h - edge - 34, 6)
    const rows = [...new Set(tiles.map((t) => t.y))].map((y) => tiles.filter((t) => t.y === y))
    rows.forEach((row, k) => {
      expect(row[0].x).toBeCloseTo(form === 'tall' ? edge : hero.x + hero.w + 14, 6)
      expect(row[row.length - 1].x + row[row.length - 1].w).toBeCloseTo(w - edge, 6)
      if (row.length > 1) expect(row[1].x - row[0].x - row[0].w).toBeCloseTo(14, 6)
      expect(row[0].h).toBeGreaterThan(120)
      const above = k > 0 ? rows[k - 1][0] : form === 'tall' ? hero : null
      if (above) expect(row[0].y - above.y - above.h).toBeCloseTo(14, 6)
    })
  })
  it.each(CASES)('says each number once for %s, and only numbers the server sent', (_, doc) => {
    const { tiles, say } = boardOf(doc, form)
    const s = doc.scenes
    const sent = [s.you?.messages, s.you?.days, s.talk?.total, s.asked?.total, s.shipped?.apps, s.shipped?.pages, s.together?.peak].flatMap((v) => (typeof v === 'number' ? [formatCount(v)] : []))
    if (s.night) sent.push(`${s.night.percent}%`)
    for (const t of tiles) {
      if (t.fact.key !== 'hour') expect(sent).toContain(t.fact.value)
      expect(say).not.toContain(t.fact.label)
    }
    expect(new Set(tiles.map((t) => t.fact.key)).size).toBe(tiles.length)
  })
  // Letters far wider than any real font's.
  it.each([0.45, 0.62, 0.9])('cuts no word in a font %s wide', (letter) => {
    for (const [, doc] of CASES) {
      const r = recorder(letter)
      drawBoard(r.c, doc, LOOK, form)
      expect(r.texts.filter((t) => t.includes('…'))).toEqual([])
    }
  })
  it('names nobody unless asked, then the two that talk', () => {
    const doc = year()
    const named = (names: boolean): string[] => {
      const r = recorder()
      drawBoard(r.c, doc, { ...LOOK, names }, form)
      return r.texts.filter((t) => doc.agents.some((a) => a.name === t))
    }
    expect(named(false)).toEqual([])
    const pair = doc.scenes.talk?.busiest
    expect(named(true)).toEqual([pair?.a, pair?.b].map((id) => doc.agents.find((a) => a.id === id)?.name))
    expect(boardOf(doc, form).nameable).toBe(true)
    // Nobody to name: no tick for it.
    expect(boardOf(year({}, (s) => { s.talk.busiest = null }), form).nameable).toBe(false)
  })
  it('shows a Member the team instead of its day, and nothing made from usage', () => {
    const doc = year({ member: true })
    const quiet = recorder()
    drawBoard(quiet.c, doc, LOOK, form)
    for (const a of doc.agents) expect(quiet.texts).not.toContain(a.name)
    const r = recorder()
    drawBoard(r.c, doc, { ...LOOK, names: true }, form)
    expect(boardOf(doc, form).crew).toBe(true)
    expect(r.texts.join('|')).not.toMatch(/after hours|by day|between my agents|at once/i)
    for (const a of doc.agents) expect(r.texts).toContain(a.name)
  })
  it.each(CASES)('ends on the screen as the saved picture for %s, and moves before', (_, doc) => {
    const at = (t?: number): string[] => {
      const r = recorder()
      drawBoard(r.c, doc, { ...LOOK, names: true }, form, t)
      return r.orders
    }
    expect(at(BOARD_TAKES)).toEqual(at())
    // All of it stands before the time is up: no jump at the end.
    expect(at(BOARD_TAKES * 0.95)).toEqual(at())
    expect(at(60)).toEqual(at())
    expect(at(0.5)).not.toEqual(at())
  })
  it('colours the bars by the same hours that count as after hours', () => {
    const r = recorder()
    const doc = year()
    drawBoard(r.c, doc, LOOK, form)
    const { hero } = boardOf(doc, form)
    // The bars stand on one line inside the hero, wider than the legend's squares.
    const inside = r.fills.filter(({ box: [x, y, bw] }) => x > hero.x && x < hero.x + hero.w && y > hero.y + 250 && y < hero.y + hero.h && bw > 40 && bw < 90)
    expect(inside).toHaveLength(12)
    // Midnight to 8 AM and from 6 PM: two hours a bar.
    expect(inside.map((b) => (b.colour === INK ? 'day' : 'late'))).toEqual([...Array(4).fill('late'), ...Array(5).fill('day'), ...Array(3).fill('late')])
    const base = Math.max(...inside.map(({ box: [, y, , bh] }) => y + bh))
    for (const { box: [, y, , bh] } of inside) expect(y + bh).toBeCloseTo(base, 6)
  })
})

describe('what the board tells', () => {
  it('knows no hour when two are equal, when too little was written, or from a server that does not say', () => {
    const has = (edit: (s: Scenes) => void): boolean => boardOf(year({}, edit), 'tall').tiles.some((t) => t.fact.key === 'hour')
    expect(has(() => undefined)).toBe(true)
    expect(has((s) => { s.you.hours = [...Array(23).fill(1), 5] })).toBe(true)
    expect(has((s) => { s.you.hours = [5, ...Array(22).fill(1), 5] })).toBe(false)
    expect(has((s) => { s.you.messages = 19 })).toBe(false)
    expect(has((s) => { delete s.you.hours })).toBe(false)
  })
  it('gives a title only at its number', () => {
    const title = (edit: (s: Scenes) => void, agents = 12): string => yearTitle(year({ agents }, edit)).title
    expect(title((s) => { s.night.percent = 50 })).toBe('UP LATE')
    expect(title((s) => { s.night.percent = 49 })).toBe('FULL CREW')
    expect(title((s) => { s.together.peak = 9 })).toBe('FULL CREW')
    expect(title((s) => { s.together.peak = 8 })).toBe('THEY TALK')
    expect(title((s) => { s.together.peak = 4 }, 5)).toBe('THEY TALK')
    // From here on without the ones before.
    const talk = (total: number, messages: number): string => title((s) => { s.together = NONE; s.talk.total = total; s.you.messages = messages })
    expect(talk(1000, 333)).toBe('THEY TALK')
    expect(talk(999, 333)).toBe('OPEN DOORS')
    expect(talk(1000, 334)).toBe('OPEN DOORS')
    const plain = (edit: (s: Scenes) => void): string => title((s) => { Object.assign(s, { together: NONE, talk: NONE }); edit(s) })
    expect(plain((s) => { s.shipped.apps = 5 })).toBe('OPEN DOORS')
    expect(plain((s) => { s.shipped.apps = 4; s.asked.total = 100 })).toBe('ASK ME FIRST')
    expect(plain((s) => { s.shipped.apps = 4; s.asked.total = 99; s.you.days = 40 })).toBe('HERE AGAIN')
    expect(plain((s) => { s.shipped.apps = 4; s.asked.total = 99; s.you.days = 39 })).toBe('GOOD COMPANY')
    expect(yearTitle(year()).say).toBe('11 of my agents at work at once')
    expect(yearTitle(year({ agents: 1, member: true, quiet: true }, (s) => { s.you.days = 2 })).say).toBe('One agent and me')
  })
  it('draws no pair when none wrote the most', () => {
    const draws = (edit: (s: Scenes) => void): Array<string | null> => boardOf(year({}, edit), 'tall').tiles.map((t) => t.draw)
    expect(draws(() => undefined)).toEqual([null, 'apps', 'hours', null, null, 'pair'])
    expect(draws((s) => { s.talk.busiest = null })).not.toContain('pair')
  })
  it('gives the share after hours, Apps and sites a tile each in one row, and leaves out what there is none of', () => {
    const board = (apps: number, pages: number | undefined, form: Form, edit: (s: Scenes) => void = () => undefined) => boardOf(year({ pages }, (s) => { s.shipped.apps = apps; edit(s) }), form)
    for (const form of BOTH) {
      const [night, apps, sites, hour] = board(3, 5, form).tiles
      expect([night, apps, sites].map((t) => `${t.fact.value} ${t.fact.label}`)).toEqual(['42% of my agents’ work after hours', '3 Apps online', '5 sites online'])
      expect([night.y, apps.y, sites.y]).toEqual([night.y, night.y, night.y])
      expect(hour.y).toBeGreaterThan(night.y)
      expect(sites.w).toBeCloseTo(apps.w, 6)
      expect(new Set([night, apps, sites].map((t) => t.skin[0])).size).toBe(3)
      expect(board(1, 1, form).tiles.slice(1, 3).map((t) => t.fact.label)).toEqual(['App online', 'site online'])
      // One of them, or a server that doesn't say: two tiles, as it always was.
      expect(board(9, 0, form)).toEqual(board(9, undefined, form))
      expect(board(9, 0, form).tiles.map((t) => t.fact.key)).toEqual(['night', 'shipped', 'hour', 'you', 'asked', 'talk'])
      expect(board(0, 5, form).tiles.map((t) => t.fact.key)).toEqual(['night', 'sites', 'hour', 'you', 'asked', 'talk'])
      // The share is the title: two tiles, one width.
      const [a, b] = board(3, 5, form, (s) => { s.night.percent = 58 }).tiles
      expect([a.fact.key, b.fact.key]).toEqual(['shipped', 'sites'])
      expect(a.w).toBeCloseTo(b.w, 6)
    }
    expect(yearTitle(year({ agents: 1, pages: 5 })).say).toBe('9 Apps and 5 sites online')
    expect(yearTitle(year({ agents: 1, pages: 1 })).say).toBe('9 Apps and 1 site online')
    expect(boardOf(year({ agents: 1, pages: 5 }), 'tall').tiles.map((t) => t.fact.key)).toEqual(['night', 'days', 'hour', 'you', 'asked'])
  })
  it('draws exactly one window and one sheet, whatever the number', () => {
    const drawn = (apps: number, pages: number, form: Form): [number, number] => {
      const doc = year({ pages }, (s) => { s.shipped.apps = apps })
      const r = recorder()
      drawBoard(r.c, doc, LOOK, form)
      const tile = boardOf(doc, form).tiles.find((t) => t.fact.key === 'shipped')
      const windows = tile ? r.fills.filter(({ box: [x, y, w, h] }) => x > tile.x + 30 && x < tile.x + tile.w && y > tile.y && y < tile.y + tile.h && Math.abs(w / h - 7 / 5) < 1e-6) : []
      // Three closed paths make a sheet; nothing else on the board closes one.
      return [windows.length, r.orders.filter((o) => o.startsWith('closePath')).length / 3]
    }
    for (const form of BOTH) for (const n of [1, 5, 12, 13, 1240]) {
      expect(drawn(n, 0, form), `${form} ${n} Apps`).toEqual([1, 0])
      expect(drawn(0, n, form), `${form} ${n} sites`).toEqual([0, 1])
      expect(drawn(n, n, form), `${form} ${n} of both`).toEqual([1, 1])
    }
  })
  it('closes without a hole, readable, for every combination of what may be missing', () => {
    const keys = ['you', 'talk', 'asked', 'night', 'together'] as const
    for (let bits = 0; bits < 32; bits++) for (const [apps, pages] of [[3, 5], [9, 0], [0, 5], [1187, 1240], [0, 0]]) for (const hours of [true, false]) for (const form of BOTH) {
      const doc = year({ pages }, (s) => {
        s.shipped.apps = apps
        keys.forEach((k, i) => { if (bits & (1 << i)) s[k] = NONE })
        if (!hours && s.you.state === 'ok') s.you.hours = undefined as never
      })
      const what = `${form} ${apps}/${pages} without ${keys.filter((_, i) => bits & (1 << i)).join(' ')} ${hours}`
      const { hero, tiles } = boardOf(doc, form)
      const { w, h } = FORMS[form]
      const area = (b: { w: number; h: number }): number => (b.w + 14) * (b.h + 14)
      const all = [hero, ...tiles]
      // The tiles and their gaps fill the board exactly, and none lies on another.
      const room = (w - hero.x * 2 + 14) * (h - hero.x - 34 - hero.y + 14)
      expect(all.reduce((a, b) => a + area(b), 0), what).toBeCloseTo(room, 3)
      all.forEach((a, i) => all.slice(i + 1).forEach((b) => expect(a.x + a.w <= b.x + 1e-6 || b.x + b.w <= a.x + 1e-6 || a.y + a.h <= b.y + 1e-6 || b.y + b.h <= a.y + 1e-6, what).toBe(true)))
      for (const t of tiles) {
        expect(t.w, what).toBeGreaterThan(230)
        expect(t.h, what).toBeGreaterThan(120)
      }
      expect(new Set(tiles.map((t) => t.fact.key)).size, what).toBe(tiles.length)
      const by = yearTitle(doc).by
      if (apps > 0 && pages > 0 && by !== 'shipped') {
        const first = doc.scenes.night && by !== 'night' ? ['night', 'shipped', 'sites'] : ['shipped', 'sites']
        expect(tiles.map((t) => t.fact.key).slice(0, first.length), what).toEqual(first)
      }
    }
  })
  it('keeps number, word and drawings of a tile apart and inside it', () => {
    for (const form of BOTH) for (const [apps, pages] of [[3, 5], [12, 12], [13, 48], [1187, 1240], [1, 12345], [0, 5], [0, 1240]]) {
      const doc = year({ pages }, (s) => { s.shipped.apps = apps })
      for (const tile of boardOf(doc, form).tiles.filter((t) => t.draw === 'apps' || t.draw === 'sites')) {
        const what = `${form} ${apps}/${pages} ${tile.fact.key}`
        const c = { font: '', fillStyle: '', globalAlpha: 1 } as Record<string, unknown>
        let [ox, sx] = [0, 1]
        const stack: Array<[number, number]> = []
        const number: number[] = []
        const small: number[] = []
        const words: number[] = []
        const inside = (x: number, y: number): boolean => x > tile.x + 20 && x < tile.x + tile.w && y > tile.y + 10 && y < tile.y + tile.h - 10
        const paper = new Proxy(c, {
          get: (o, k: string) => k in o ? o[k]
            : k === 'measureText' ? (s: string) => ({ width: s.length * 0.6 * Number(/([\d.]+)px/.exec(String(c.font))?.[1]) })
            : k === 'save' ? () => void stack.push([ox, sx])
            : k === 'restore' ? () => void ([ox, sx] = stack.pop() ?? [0, 1])
            : k === 'translate' ? (x: number, y: number) => { if (inside(x, y)) ox = x }
            : k === 'scale' ? (x: number) => void (sx = x)
            : k === 'fill' ? (p?: { d: string }) => { if (p && ox) number.push(ox + sx * Math.max(...[...p.d.matchAll(/M(\d+) \d+h(\d+)/g)].map((m) => Number(m[1]) + Number(m[2])))) }
            : k === 'fillRect' ? (x: number, y: number, w: number) => { if (inside(x, y) && w < 120) small.push(x, x + w) }
            : k === 'lineTo' || k === 'moveTo' ? (x: number, y: number) => { if (inside(x, y)) small.push(x) }
            : k === 'fillText' ? (s: string, x: number) => { if (s === tile.fact.label) words.push(x + s.length * 0.6 * Number(/([\d.]+)px/.exec(String(c.font))?.[1]), Number(/([\d.]+)px/.exec(String(c.font))?.[1])) }
            : () => undefined,
          set: (o, k: string, v) => { o[k] = v; return true },
        })
        drawBoard(paper as unknown as CanvasRenderingContext2D, doc, LOOK, form)
        expect(number.length, what).toBeGreaterThan(0)
        expect(small.length, what).toBeGreaterThan(0)
        expect(Math.max(...number), what).toBeLessThan(Math.min(...small) - 8)
        expect(Math.max(...small), what).toBeLessThanOrEqual(tile.x + tile.w - 25)
        expect(words[0], what).toBeLessThanOrEqual(tile.x + tile.w)
        expect(words[1], what).toBeGreaterThanOrEqual(24)
      }
    }
  })
  it('shows the first agent red beside the title, whoever it is', () => {
    const own = new Set(Array.from({ length: 12 }, (_, i) => colourOf(i)))
    const seen = new Set<number>()
    for (let k = 0; k < 40; k++) {
      const raw = lookBackSample({ agents: 1 })
      const doc = parseLookBack({ ...raw, agents: (raw.agents as object[]).map((a) => ({ ...a, id: `front${k}` })) })
      if (!doc) throw new Error('the sample was not read')
      seen.add(doc.agents[0].figure)
      const r = recorder()
      drawBoard(r.c, doc, LOOK, 'tall')
      // Its body is the only thing on this board in an agent's colour.
      const bodies = r.orders.filter((o) => o.startsWith('fill [')).map((o) => o.split(' ').at(-2) ?? '').filter((c) => own.has(c))
      expect(bodies, `front${k}`).toEqual(['#FA3647'])
    }
    expect(seen.size).toBeGreaterThan(8)
  })
  it('says since when, from the days of what is on it', () => {
    expect(boardOf(year(), 'tall').since).toBe('Counted since September 16, some of it only since October 12')
    expect(boardOf(year({ member: true }), 'tall').since).toBe('Counted since October 11')
    // The chart began last: said, whether its share is a tile or the title.
    for (const percent of [42, 58]) {
      const late = year({}, (s) => Object.assign(s.night, { since: '2026-11-20', percent }))
      for (const form of BOTH) expect(boardOf(late, form).since, `${percent}%, ${form}`).toBe('Counted since September 16, some of it only since November 20')
      for (const form of BOTH) expect(boardOf(year({ pages: 5 }, (s) => Object.assign(s.night, { since: '2026-11-20', percent })), form).since).toBe(`Counted since ${percent === 42 ? 'September 16' : 'October 11'}, some of it only since November 20`)
    }
  })
  it('shows only a logo that spells the name, and the name beside any other', () => {
    // Zeros and ones of our capitals: the first thing drawn beside the logo.
    const top = (logo: unknown, spelled: boolean, form: Form): { images: number; shapes: number } => {
      const r = recorder()
      drawBoard(r.c, year(), { ...LOOK, brand: { ...LOOK.brand, logo: logo as HTMLImageElement | null, spelled } }, form)
      const before = r.orders.findIndex((o) => o.startsWith('fillText'))
      const head = r.orders.slice(0, before)
      return { images: head.filter((o) => o.startsWith('drawImage')).length, shapes: head.filter((o) => o.startsWith('fill [')).length }
    }
    for (const form of BOTH) {
      // The year alone, or the name and the year.
      expect(top({}, true, form)).toEqual({ images: 1, shapes: 1 })
      expect(top({}, false, form)).toEqual({ images: 1, shapes: 2 })
      // The logo didn't load: the name is there.
      expect(top(null, true, form)).toEqual({ images: 0, shapes: 2 })
    }
  })
  it('spells every title in blocks, and writes a name it has no letters for', () => {
    for (const [, , title] of CASES) expect(canSpell(title)).toBe(true)
    expect(canSpell('MIDNIGHT')).toBe(true)
    expect(canSpell('ÄRZTE+')).toBe(false)
    const r = recorder()
    drawBoard(r.c, year(), { ...LOOK, product: 'Ärzte+' }, 'tall')
    expect(r.texts).toContain('Ärzte+')
  })
})

describe('where the team stands', () => {
  const ROOMS = { tall: { x: 0, y: 0, w: 828, h: 520 }, 'low tiles': { x: 0, y: 0, w: 828, h: 330 }, high: { x: 0, y: 0, w: 828, h: 900 }, wide: { x: 0, y: 0, w: 754, h: 498 }, across: { x: 0, y: 0, w: 1532, h: 498 } }
  const COUNTS = Array.from({ length: 60 }, (_, i) => i + 1)
  it.each(Object.entries(ROOMS))('has a place for everybody, on something, in %s', (_, b) => {
    for (const n of COUNTS) for (let front = 0; front < 12; front++) {
      const { big, others } = crewSpots(n, b, front)
      const top = headOf(front)
      const what = (p: unknown): string => `${n}, figure ${front}: ${JSON.stringify(p)}`
      expect(others, String(n)).toHaveLength(n - 1)
      for (const p of [big, ...others]) {
        expect(p.x - p.s * 0.4, what(p)).toBeGreaterThanOrEqual(0)
        expect(p.x + p.s * 0.4, what(p)).toBeLessThanOrEqual(b.w)
        expect(p.y - p.s, what(p)).toBeGreaterThan(-b.h * 0.05)
      }
      for (const p of others) {
        const floor = Math.abs(p.y - b.h) < 4
        const head = Math.abs(b.h - p.y - big.s * (top.high - 0.11)) < 1 && Math.abs(p.x - big.x) < big.s * 0.3 && Math.sign(p.x - big.x) === top.side
        const below = others.some((q) => Math.abs(q.x - p.x) < 1 && q.y > p.y && q.y - p.y < q.s)
        expect(floor || head || below, what(p)).toBe(true)
        // Its face isn't behind the big one.
        expect(head || Math.abs(p.x - big.x) > big.s * 0.42, what(p)).toBe(true)
      }
    }
  })
  /** The board of a Member with `n` agents, and how far the drawing of its team
   *  reaches: every corner of every outline and shadow, turned as it is drawn. */
  function reach(n: number, form: Form, ids: string): { room: number[]; left: number; right: number; top: number; strokes: number } {
    const raw = lookBackSample({ agents: n, member: true })
    const doc = parseLookBack({ ...raw, agents: (raw.agents as Array<{ id: string }>).map((a, i) => ({ ...a, id: `${ids}${i}` })) })
    if (!doc) throw new Error('the sample was not read')
    let m = [1, 0, 0, 1, 0, 0]
    let line = 1
    let room: number[] = []
    const stack: Array<[number[], number]> = []
    const out = { left: Infinity, right: -Infinity, top: Infinity, strokes: 0 }
    const times = (a: number, b: number, c: number, d: number, e: number, f: number): void => {
      m = [m[0] * a + m[2] * b, m[1] * a + m[3] * b, m[0] * c + m[2] * d, m[1] * c + m[3] * d, m[0] * e + m[2] * f + m[4], m[1] * e + m[3] * f + m[5]]
    }
    const does: Record<string, (...a: never[]) => unknown> = {
      save: () => stack.push([m, line]),
      restore: () => ([m, line] = stack.pop() ?? [m, line]),
      translate: (x: number, y: number) => times(1, 0, 0, 1, x, y),
      scale: (x: number, y: number) => times(x, 0, 0, y, 0, 0),
      rotate: (r: number) => times(Math.cos(r), Math.sin(r), -Math.sin(r), Math.cos(r), 0, 0),
      rect: (...box: number[]) => (room = room.length ? room : box),
      measureText: (s: string) => ({ width: s.length * 10 }),
      stroke: (path: { d: string }) => {
        // Only the team is drawn with outlines after the clip of its room.
        if (room.length === 0) return
        out.strokes++
        for (const [, x, y, way] of path.d.matchAll(/M(\d+) (\d+)([hv])1/g)) {
          const [x0, y0] = [Number(x), Number(y)]
          for (const px of [x0 - line / 2, x0 + (way === 'h' ? 1 : 0) + line / 2]) for (const py of [y0 - line / 2, y0 + (way === 'v' ? 1 : 0) + line / 2]) {
            const at = m[0] * px + m[2] * py + m[4]
            out.left = Math.min(out.left, at)
            out.right = Math.max(out.right, at)
            out.top = Math.min(out.top, m[1] * px + m[3] * py + m[5])
          }
        }
      },
    }
    const c = new Proxy({ globalAlpha: 1 } as Record<string, unknown>, {
      get: (o, k: string) => does[k] ?? o[k] ?? (() => undefined),
      set: (o, k: string, v) => {
        if (k === 'lineWidth') line = v as number
        o[k] = v
        return true
      },
    })
    drawBoard(c as unknown as CanvasRenderingContext2D, doc, LOOK, form)
    return { room, ...out }
  }
  // The feet are cut by the tile's edge on purpose: they stand behind it.
  it.each(BOTH)('cuts nobody at the side or the top, from one to sixty, %s', (form) => {
    for (const n of COUNTS) for (const ids of n <= 13 ? ['a', 'b', 'c', 'd', 'e', 'f'] : ['a']) {
      const { room: [x, y, w], left, right, top, strokes } = reach(n, form, ids)
      expect(strokes, `${n} ${ids}`).toBe(n * 2)
      expect(left, `${n} ${ids}: left`).toBeGreaterThanOrEqual(x)
      expect(right, `${n} ${ids}: right`).toBeLessThanOrEqual(x + w)
      expect(top, `${n} ${ids}: top`).toBeGreaterThanOrEqual(y)
    }
  })
  it('stands on the head beside a periscope, never behind it', () => {
    expect(headOf(11)).toEqual({ side: -1, high: 0.7 })
    expect(headOf(0)).toEqual({ side: 1, high: 0.8 })
  })
  it('stacks two in a high room, so it is filled', () => {
    for (const b of [ROOMS.high, { ...ROOMS.high, h: 600 }]) expect(Math.min(...crewSpots(2, b, 0).others.map((p) => p.y - p.s))).toBeLessThan(b.h * 0.2)
  })
})

describe('the board in the window', () => {
  it('is wide in a wide room and tall in a tall one, whole and in the middle', () => {
    for (const [w, h, form] of [[1300, 560, 'wide'], [358, 480, 'tall'], [900, 700, 'wide'], [900, 900, 'tall']] as const) {
      const g = boardSpot({ x: 20, y: 30, w, h })
      expect(g.form).toBe(form)
      const size = FORMS[g.form]
      expect(g.x).toBeGreaterThanOrEqual(20)
      expect(g.x + size.w * g.k).toBeLessThanOrEqual(20 + w + 1e-6)
      expect(g.y + size.h * g.k).toBeLessThanOrEqual(30 + h + 1e-6)
    }
  })
})

describe('whose figure it is', () => {
  it('is another one for each of sixty, twelve different shapes for twelve', () => {
    const { agents } = year({ agents: 60 })
    expect(new Set(agents.map((a) => a.figure)).size).toBe(60)
    for (let k = 0; k < 60; k += 12) expect(new Set(agents.slice(k, k + 12).map((a) => a.figure % 12)).size).toBe(12)
    const colours = agents.slice(0, 12).map((a) => colourOf(a.figure))
    expect(new Set(colours).size).toBe(12)
    // Bright, every one: no brown and no grey.
    for (const colour of colours) {
      const [r, g, b] = [1, 3, 5].map((k) => parseInt(colour.slice(k, k + 2), 16))
      expect((Math.max(r, g, b) - Math.min(r, g, b)) / Math.max(r, g, b), colour).toBeGreaterThan(0.6)
    }
  })
  it('stays the same when somebody new is after it, or a place further down is empty', () => {
    const figures = (n: number): number[] => year({ agents: n }).agents.map((a) => a.figure)
    expect(figures(12).slice(0, 5)).toEqual(figures(5))
  })
})

describe('the ground of the hero', () => {
  it('carries dark letters and cream bars in any brand’s colour', () => {
    for (const colour of ['#FF9A1F', '#1030FF', '#FFF200', '#112233', '#8C9BB0', '#00FF66', '#7A00CC']) {
      expect(contrast(loud(colour), INK), colour).toBeGreaterThanOrEqual(5.9)
      expect(contrast(loud(colour), INK), colour).toBeLessThanOrEqual(10.2)
    }
  })
})
