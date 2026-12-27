// The Sessions pane's quiet state word ("Idle 12m") on a hovered and on a
// keyboard-focused row, and the offer under the list, keep 4.5:1 against the
// painted fill, in all four looks, in full Chromium: the app's stylesheet and the pane's, the pane
// a frosted float on the Chat tab's tile as in the app. The fill is read
// back from the pixels (the frost and the row's wash are see-through), the
// word's colour from its computed style.
//
//   bun run test:chromium   (npx playwright install chromium first)
//
// CHROMIUM_PATH runs it in another build of Chrome.

import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, resolve } from 'node:path'
import { chromium, type Browser, type Page } from 'playwright'
import { PNG } from 'pngjs'
import { compile } from 'tailwindcss'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'

const require = createRequire(import.meta.url)
const here = resolve(__dirname)
const renderer = resolve(__dirname, '../..')

async function appCss(): Promise<string> {
  const compiler = await compile(readFileSync(resolve(renderer, 'globals.css'), 'utf8'), {
    base: renderer,
    loadStylesheet: async (id: string, base: string) => {
      const path = id === 'tailwindcss' ? require.resolve('tailwindcss/index.css') : resolve(base, id)
      return { path, base: dirname(path), content: readFileSync(path, 'utf8') }
    },
  })
  return compiler.build([]).replace(/@font-face\s*\{[^}]*\}/g, '') + readFileSync(resolve(here, 'sessions-pane.css'), 'utf8')
}

const LOOKS = [
  { key: 'glass dark', style: 'glass', palette: 'obsidian', scheme: 'dark' },
  { key: 'glass light', style: 'glass', palette: 'veil', scheme: 'light' },
  { key: 'terminal dark', style: 'terminal', palette: 'charcoal', scheme: 'dark' },
  { key: 'terminal light', style: 'terminal', palette: 'paper', scheme: 'light' },
] as const

const row = (id: string): string =>
  `<div data-session-row="" data-session="${id}" role="option" aria-selected="false"${id === 'a' ? ' data-active=""' : ''}>` +
  `<div style="flex:1;min-width:0"><div data-session-l1="">${id === 'a' ? 'docs' : 'reviewer'}</div>` +
  `<div data-session-l2=""><span data-session-state="">Idle 12m</span><span data-session-model="">Haiku 5.5</span></div></div></div>`
const PAGE = (look: { style: string; palette: string; scheme: string }, css: string): string =>
  `<!doctype html><html data-style="${look.style}" data-palette="${look.palette}" data-scheme="${look.scheme}"><head><style>html,body{height:100%;margin:0;background:var(--color-bg)} ${css}</style></head><body>
  <div data-tab-group-index="0" data-material="tile" style="position:absolute;inset:0">
    <aside data-sessions-pane="" data-material="frost" data-k2-chamfer="surface" style="top:40px;right:12px;width:200px">
      <div data-sessions-list="" role="listbox" tabindex="0" aria-label="Sessions">${row('a')}${row('b')}</div>
      <div data-sessions-foot="" data-sessions-let-admin=""><button type="button">Let <bdi>Kessel</bdi> answer these</button></div>
    </aside>
  </div></body></html>`

function luminance([r, g, b]: number[]): number {
  const c = [r, g, b].map((v) => {
    const s = v / 255
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4
  })
  return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}
const contrast = (a: number[], b: number[]): number => {
  const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p)
  return (x + 0.05) / (y + 0.05)
}

/** The row's fill: its most common painted colour. And the word's colour. */
async function measure(page: Page, id: string): Promise<{ fill: number[]; text: number[]; ratio: number }> {
  return measureAt(page, `[data-session-row][data-session="${id}"]`, '[data-session-state]')
}

async function measureAt(page: Page, sel: string, word: string): Promise<{ fill: number[]; text: number[]; ratio: number }> {
  const box = (await page.locator(sel).boundingBox())!
  const png = PNG.sync.read(await page.screenshot({ clip: { x: box.x + 2, y: box.y + 2, width: box.width - 4, height: box.height - 4 } }))
  const count = new Map<string, number>()
  for (let i = 0; i < png.data.length; i += 4) {
    const k = `${png.data[i]},${png.data[i + 1]},${png.data[i + 2]}`
    count.set(k, (count.get(k) ?? 0) + 1)
  }
  const fill = [...count.entries()].sort((a, b) => b[1] - a[1])[0][0].split(',').map(Number)
  const text = await page.evaluate((s) => {
    const el = document.querySelector(s)!
    const c = document.createElement('canvas').getContext('2d')!
    c.fillStyle = getComputedStyle(el).color
    c.fillRect(0, 0, 1, 1)
    return Array.from(c.getImageData(0, 0, 1, 1).data.slice(0, 3))
  }, `${sel} ${word}`)
  return { fill, text, ratio: Math.round(contrast(fill, text) * 100) / 100 }
}

describe('the quiet state word on a hovered or focused Sessions row', () => {
  let browser: Browser
  let css: string
  beforeAll(async () => {
    const exe = process.env.CHROMIUM_PATH
    browser = await chromium.launch({ chromiumSandbox: true, ...(exe ? { executablePath: exe } : { channel: 'chromium' }), args: ['--window-size=800,600', '--hide-scrollbars'] })
    css = await appCss()
  }, 120_000)
  afterAll(async () => browser?.close())

  for (const look of LOOKS)
    it(`guard: ${look.key}: 4.5:1 or more, hovered and focused`, async () => {
      const page = await (await browser.newContext({ viewport: { width: 800, height: 600 } })).newPage()
      await page.setContent(PAGE(look, css))
      // From the keyboard: the list takes the focus, its active row shows it.
      await page.keyboard.press('Tab')
      await page.mouse.move(5, 590)
      await page.waitForTimeout(400)
      const focused = await measure(page, 'a')
      await page.locator('[data-session-row][data-session="b"]').hover()
      await page.waitForTimeout(400)
      const hovered = await measure(page, 'b')
      console.log(`CONTRAST ${look.key} focused ${JSON.stringify(focused)} hovered ${JSON.stringify(hovered)}`)
      expect(await page.evaluate(() => document.activeElement?.hasAttribute('data-sessions-list'))).toBe(true)
      expect(focused.ratio, JSON.stringify(focused)).toBeGreaterThanOrEqual(4.5)
      expect(hovered.ratio, JSON.stringify(hovered)).toBeGreaterThanOrEqual(4.5)
      await page.close()
    })

  // The accent as it is falls short on the dark pane.
  for (const look of [...LOOKS, { key: 'glass dark, Dusk', style: 'glass', palette: 'yellow', scheme: 'dark' }])
    it(`guard: ${look.key}: the offer under the list reads at 4.5:1 or more`, async () => {
      const page = await (await browser.newContext({ viewport: { width: 800, height: 600 } })).newPage()
      await page.setContent(PAGE(look, css))
      await page.waitForTimeout(400)
      const offer = await measureAt(page, '[data-sessions-let-admin]', 'button')
      console.log(`CONTRAST offer ${look.key} ${JSON.stringify(offer)}`)
      expect(offer.ratio, JSON.stringify(offer)).toBeGreaterThanOrEqual(4.5)
      await page.close()
    })
})
