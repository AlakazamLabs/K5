// A Settings nav row's keyboard ring and highlight inside its column, on REAL
// boxes, in a real engine: the app's globals.css compiled by Tailwind, the
// list and rows' classes from settings-nav-row.ts (what Settings.tsx and
// ProfilePanel.tsx use), and the system's scroll bars left on, so the
// column's 6px bar lane is really there. Run in full Chromium
// (settings-nav-ring.chromium.wktest.ts) and in WebKit
// (settings-nav-ring.wktest.ts), in all four looks, wide, in the narrow
// window's list and with bars that always show; with the keyboard on the
// selected row, on a top-level row at the top of the list, on another row
// (the focus elsewhere), and on the last row with the list scrolled to its end.
//
// - The ring is the app's own and the same in both engines: outside Terminal
//   a solid 2px ring just inside the row's edge, in Terminal the cut ring 1px
//   out.
// - It keeps 2px or more from the column's edges on all four sides: the scroll
//   bar's track, the header's divider above the first row, the end of the
//   list (the column clips at its client edge: a ring past it was cut off on
//   the right). And it paints whole: as many ring pixels on the right as on
//   the left, at the bottom as at the top.
// - Outside Terminal it never lies on the selected row's fill from the next
//   row. (Terminal's cut ring reaches 1px onto it: rows touch, and a gap
//   would move every label.)
// - It reads at 3:1 or more on the panel and on the selected row's fill.
// - The highlight's insets from the column's two sides match (the lane plus
//   the right margin on one side, the left margin on the other), and the
//   labels sit 16px in (28px in a group) in every look; outside Terminal
//   6px or more inside the ring.

import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, resolve } from 'node:path'
import { chromium, webkit, type Browser, type Page } from 'playwright'
import { PNG } from 'pngjs'
import { compile } from 'tailwindcss'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'
import { NAV_LIST, NAV_ROW_PAD, NAV_ROW_PAD_NESTED, NAV_ROW_PLACE } from './settings-nav-row'

const require = createRequire(import.meta.url)
const renderer = resolve(__dirname, '../..')

const LOOKS = [
  { key: 'glass dark', style: 'glass', palette: 'obsidian', scheme: 'dark' },
  { key: 'glass light', style: 'glass', palette: 'veil', scheme: 'light' },
  { key: 'terminal dark', style: 'terminal', palette: 'charcoal', scheme: 'dark' },
  { key: 'terminal light', style: 'terminal', palette: 'paper', scheme: 'light' },
] as const
type Look = (typeof LOOKS)[number]
const LAYOUTS = ['wide', 'narrow', 'bars always shown'] as const
type Layout = (typeof LAYOUTS)[number]
/** Where the keyboard is: the selected row, a top-level row first in the
 *  list, another row, the last row with the list scrolled to its end. */
const STATES = [
  { key: 'selected', id: 'sel' },
  { key: 'top-level, first', id: 'top' },
  { key: 'focus elsewhere', id: 'r2' },
  { key: 'last, scrolled to the end', id: 'last' },
] as const

/** A row as the two nav buttons draw it. */
const row = (label: string, id: string, nested: boolean, narrow: boolean, selected: boolean): string =>
  `<button type="button" id="${id}" data-k2-chamfer="control" class="${NAV_ROW_PLACE} border-transparent rounded-[var(--radius-selector)] text-left flex items-center justify-between ${nested ? NAV_ROW_PAD_NESTED : NAV_ROW_PAD} ${narrow ? 'py-2.5 type-heading font-normal' : 'py-1.5 type-control'} no-drag cursor-pointer ${selected ? 'bg-[var(--color-bg-elevated)] text-[var(--color-text-primary)]' : 'text-[var(--color-text-secondary)]'}"><span>${label}</span></button>`

/** The list column as Settings and the profile panel build it: a tile, a
 *  header, and the scrolling list. */
function body(layout: Layout): string {
  const narrow = layout === 'narrow'
  return `<div style="position:absolute;inset:0;padding:var(--gap-pane);display:flex">
  <div id="col" data-material="tile" data-clip="" data-drill-pane="list" class="${narrow ? 'flex flex-1 w-full' : 'flex w-48 border-r border-[var(--color-border)]'} flex-shrink-0 bg-[var(--color-bg-surface)] flex-col min-h-0" style="height:380px">
    <div class="px-4 py-3 border-b border-[var(--color-border)] flex-shrink-0">Settings</div>
    <nav id="nav" class="${NAV_LIST}">
      ${row('General', 'top', false, narrow, false)}
      <div class="mt-2"><div class="px-4 pt-2 pb-1 type-section uppercase">Group</div>${row('Account', 'r0', true, narrow, false)}${row('Appearance', 'sel', true, narrow, true)}${row('Sounds', 'r2', true, narrow, false)}${row('Keyboard', 'last', true, narrow, false)}</div>
    </nav>
  </div></div>`
}

const CANDIDATES = new Set(
  (body('wide') + body('narrow')).match(/class="[^"]*"/g)!.flatMap((m) => m.slice(7, -1).split(/\s+/)),
)

async function appCss(): Promise<string> {
  const compiler = await compile(readFileSync(resolve(renderer, 'globals.css'), 'utf8'), {
    base: renderer,
    loadStylesheet: async (id: string, base: string) => {
      const path = id === 'tailwindcss' ? require.resolve('tailwindcss/index.css') : resolve(base, id)
      return { path, base: dirname(path), content: readFileSync(path, 'utf8') }
    },
  })
  return compiler.build([...CANDIDATES]).replace(/@font-face\s*\{[^}]*\}/g, '')
}

const doc = (look: Look, layout: Layout, css: string): string =>
  `<!doctype html><html data-style="${look.style}" data-palette="${look.palette}" data-scheme="${look.scheme}"${layout === 'bars always shown' ? ' data-bars-take-room=""' : ''}><head><meta charset="utf-8"><style>html,body{height:100%;margin:0;background:var(--color-bg)} ${css}</style></head><body>${body(layout)}</body></html>`

function luminance([r, g, b]: number[]): number {
  const c = [r, g, b].map((v) => {
    const s = v / 255
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4
  })
  return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}
const contrast = (a: number[], b: number[]): number => {
  const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p)
  return Math.round(((x + 0.05) / (y + 0.05)) * 100) / 100
}
const near = (a: number[], b: number[]): boolean => Math.abs(a[0] - b[0]) + Math.abs(a[1] - b[1]) + Math.abs(a[2] - b[2]) <= 60

type Box = { l: number; r: number; t: number; b: number }
interface Measure {
  focusVisible: boolean
  lane: number
  ring: { outline: string; after: string; color: number[] }
  label: number
  row: Box
  sel: Box
  clip: Box
  col: { l: number; r: number }
}

/** Keyboard focus on a row, as from Tab or the arrow keys. */
async function focusRow(page: Page, id: string): Promise<void> {
  await page.evaluate((i) => {
    const nav = document.getElementById('nav')!
    // The last row: a shorter column, scrolled to its end, as a long list is.
    document.getElementById('col')!.style.height = i === 'last' ? '200px' : '380px'
    nav.scrollTop = i === 'last' ? nav.scrollHeight : 0
    ;(document.activeElement as HTMLElement | null)?.blur()
  }, id)
  await page.mouse.move(1, 1)
  await page.keyboard.press('Shift')
  await page.evaluate((i) => (document.getElementById(i) as HTMLElement).focus({ preventScroll: true }), id)
  await page.waitForTimeout(150)
}

async function measure(page: Page, id: string): Promise<Measure> {
  return page.evaluate((i) => {
    const box = (e: Element): { l: number; r: number; t: number; b: number } => {
      const b = e.getBoundingClientRect()
      return { l: b.left, r: b.right, t: b.top, b: b.bottom }
    }
    const el = document.getElementById(i)!, nav = document.getElementById('nav')!, col = document.getElementById('col')!
    const n = nav.getBoundingClientRect(), c = col.getBoundingClientRect()
    const cs = getComputedStyle(el), after = getComputedStyle(el, '::after')
    const paint = document.createElement('canvas').getContext('2d')!
    paint.fillStyle = cs.outlineStyle !== 'none' ? cs.outlineColor : after.backgroundColor
    paint.fillRect(0, 0, 1, 1)
    return {
      focusVisible: el.matches(':focus-visible'),
      lane: nav.offsetWidth - nav.clientLeft - nav.clientWidth - parseFloat(getComputedStyle(nav).borderRightWidth),
      ring: {
        outline: `${cs.outlineStyle} ${cs.outlineWidth} ${cs.outlineOffset}`,
        after: `${after.content} ${after.inset}`,
        color: Array.from(paint.getImageData(0, 0, 1, 1).data.slice(0, 3)),
      },
      row: box(el),
      label: el.querySelector('span')!.getBoundingClientRect().left,
      sel: box(document.getElementById('sel')!),
      clip: { l: n.left + nav.clientLeft, r: n.left + nav.clientLeft + nav.clientWidth, t: n.top + nav.clientTop, b: n.top + nav.clientTop + nav.clientHeight },
      col: { l: c.left + col.clientLeft, r: c.left + col.clientLeft + col.clientWidth },
    }
  }, id)
}

export function navRingSuite(engine: 'chromium' | 'webkit'): void {
  describe(`a Settings nav row’s focus ring and highlight sit inside the column (${engine})`, () => {
    let browser: Browser
    let css: string
    beforeAll(async () => {
      const exe = process.env.CHROMIUM_PATH
      browser =
        engine === 'chromium'
          ? // Playwright hides scroll bars by default; the column's lane needs them.
            await chromium.launch({ chromiumSandbox: true, ...(exe ? { executablePath: exe } : { channel: 'chromium' }), ignoreDefaultArgs: ['--hide-scrollbars'] })
          : await webkit.launch()
      css = await appCss()
    }, 120_000)
    afterAll(async () => browser?.close())

    for (const look of LOOKS)
      for (const layout of LAYOUTS)
        it(`guard: ${look.key}, ${layout}: the ring is whole inside the column, reads at 3:1 on the panel and the selected row, and the highlight's insets match`, async () => {
          const width = layout === 'narrow' ? 430 : 320
          // Twice the pixels, so a ring cut by half a pixel shows.
          const page = await (await browser.newContext({ viewport: { width, height: 440 }, deviceScaleFactor: 2 })).newPage()
          const errors: string[] = []
          page.on('pageerror', (e) => errors.push(String(e)))
          await page.setContent(doc(look, layout, css))
          const terminal = look.style === 'terminal'
          for (const state of STATES) {
            await focusRow(page, state.id)
            const m = await measure(page, state.id)
            const say = JSON.stringify({ engine, look: look.key, layout, state: state.key, ...m })
            expect(m.focusVisible, say).toBe(true)
            expect(m.lane, say).toBe(6)

            // The app's own ring, the same in both engines.
            if (terminal) {
              expect(m.ring.outline.split(' ')[0], say).toBe('none')
              expect(m.ring.after, say).toBe('"" -1px')
            } else {
              expect(m.ring.outline, say).toBe('solid 2px -2px')
            }
            // How far past the row's edge the ring reaches.
            const reach = terminal ? 1 : 0
            const ringBox = { l: m.row.l - reach, r: m.row.r + reach, t: m.row.t - reach, b: m.row.b + reach }
            const gap = { l: ringBox.l - m.clip.l, r: m.clip.r - ringBox.r, t: ringBox.t - m.clip.t, b: m.clip.b - ringBox.b }

            // 2px or more from the scroll track and the column's left edge, and
            // from the header's divider and the list's end on the first and last row.
            expect(gap.l, say).toBeGreaterThanOrEqual(2)
            expect(gap.r, say).toBeGreaterThanOrEqual(2)
            expect(gap.t, say).toBeGreaterThanOrEqual(2)
            expect(gap.b, say).toBeGreaterThanOrEqual(2)
            // Not on the selected row's fill from another row.
            if (state.id !== 'sel') {
              const over = Math.min(ringBox.b, m.sel.b) - Math.max(ringBox.t, m.sel.t)
              expect(over, say).toBeLessThanOrEqual(terminal ? 1 : 0)
            }
            // The highlight sits evenly in the column (lane included).
            expect(Math.abs(m.row.l - m.col.l - (m.col.r - m.row.r)), say).toBeLessThanOrEqual(1)
            // The labels stay where they were, and outside Terminal 6px inside the ring.
            expect(Math.abs(m.label - m.col.l - (state.id === 'top' ? 16 : 28)), say).toBeLessThanOrEqual(0.5)
            if (!terminal) expect(m.label - (m.row.l + 2), say).toBeGreaterThanOrEqual(6)

            // And it paints whole: ring pixels along the row's middle lines,
            // as many on each side as on the one across from it.
            const png = PNG.sync.read(await page.screenshot())
            const k = png.width / width
            const px = (x: number, y: number): number[] => {
              const i = (Math.floor(y * k) * png.width + Math.floor(x * k)) * 4
              return [png.data[i], png.data[i + 1], png.data[i + 2]]
            }
            const run = (x0: number, x1: number, y0: number, y1: number): number => {
              let n = 0
              for (let y = Math.floor(y0 * k); y <= Math.floor(y1 * k); y++)
                for (let x = Math.floor(x0 * k); x <= Math.floor(x1 * k); x++) {
                  const i = (y * png.width + x) * 4
                  if (near([png.data[i], png.data[i + 1], png.data[i + 2]], m.ring.color)) n++
                }
              return n
            }
            const { row: r } = m
            const my = (r.t + r.b) / 2, mx = (r.l + r.r) / 2
            const side = { l: run(r.l - 8, r.l + 3, my, my), r: run(r.r - 3, r.r + 8, my, my), t: run(mx, mx, r.t - 8, r.t + 3), b: run(mx, mx, r.b - 3, r.b + 8) }
            const said = `${say} ${JSON.stringify(side)}`
            // 2px at twice the pixels; the cut ring's edge is smoothed, so 1 either way.
            const slack = terminal ? 1 : 0
            expect(side.l, said).toBeGreaterThanOrEqual(4 - slack)
            expect(Math.abs(side.l - side.r), said).toBeLessThanOrEqual(slack)
            expect(Math.abs(side.t - side.b), said).toBeLessThanOrEqual(slack)
            expect(Math.abs(side.l - side.t), said).toBeLessThanOrEqual(slack + 1)

            // 3:1 on the panel (beside the rows) and on the selected row's
            // fill, against the ring as painted (its band's middle).
            const ring = px(r.l - reach + 1, my)
            const panel = px(m.clip.l + 2, my)
            const fill = px(m.sel.l + 4, (m.sel.t + m.sel.b) / 2)
            const ratios = { panel: contrast(ring, panel), selected: contrast(ring, fill) }
            console.log(`RING ${JSON.stringify({ engine, look: look.key, layout, state: state.key, ring, ratios, gap, label: m.label - m.col.l })}`)
            expect(near(ring, m.ring.color), `${said} ring painted ${ring}`).toBe(true)
            expect(ratios.panel, `${said} ${JSON.stringify(ratios)}`).toBeGreaterThanOrEqual(3)
            expect(ratios.selected, `${said} ${JSON.stringify(ratios)}`).toBeGreaterThanOrEqual(3)
          }
          expect(errors).toEqual([])
          await page.close()
        })
  })
}
