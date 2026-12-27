// The editor in a narrow tab, on REAL boxes in full Chromium (jsdom has no
// layout): where the bars' buttons and the bottom line's words and buttons
// are, in both Styles, at 420 and 360 px and zoomed to 150%.
//
//   bun run test:chromium   (npx playwright install chromium first)
//
// CHROMIUM_PATH runs it in another build of Chrome.

import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, resolve } from 'node:path'
import { chromium, type Browser, type Page } from 'playwright'
import { createElement as h, type FC } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { compile } from 'tailwindcss'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'
import { liveNoticeView } from '@/lib/editor/live/live-notices'
import { saveNoticeView, type SaveNoticeView } from '@/lib/editor/save-model/notices'
import { EDITOR_CSS } from './editorCss'
import { SAVE_CSS } from './saveCss'
import { SaveNoticeBar } from './SaveNoticeBar'

const require = createRequire(import.meta.url)
const renderer = resolve(__dirname, '../..')

const FILE = 'price-list.md'
const barOf = (view: SaveNoticeView<string>): string => renderToStaticMarkup(h(SaveNoticeBar as FC<{ view: SaveNoticeView<string>; kind: string; onAction: () => void }>, { view, kind: 'k', onAction: () => undefined }))
const BARS: Record<string, string> = {
  'after Undo their save': barOf(saveNoticeView({ kind: 'undone' }, FILE)),
  'after a copy': barOf(saveNoticeView({ kind: 'copied', name: 'price-list (copy).md', held: true }, FILE)),
  'a merge': barOf(saveNoticeView({ kind: 'merged', kept: 1, comparing: false }, FILE)),
  'a refused live save': barOf(liveNoticeView({ kind: 'save-refused' }, FILE)),
}

async function appCss(markup: string): Promise<string> {
  const compiler = await compile(readFileSync(resolve(renderer, 'globals.css'), 'utf8'), {
    base: renderer,
    loadStylesheet: async (id: string, base: string) => {
      const path = id === 'tailwindcss' ? require.resolve('tailwindcss/index.css') : resolve(base, id)
      return { path, base: dirname(path), content: readFileSync(path, 'utf8') }
    },
  })
  const used = [...markup.matchAll(/class="([^"]*)"/g)].flatMap((m) => m[1].replace(/&gt;/g, '>').replace(/&amp;/g, '&').split(/\s+/))
  return compiler.build(used).replace(/@font-face\s*\{[^}]*\}/g, '')
}

const WIDTHS = [420, 360]
const ZOOMS = [1, 1.5]
const STYLES = ['terminal', 'glass']

describe('the editor in a narrow tab', () => {
  let browser: Browser
  let page: Page
  beforeAll(async () => {
    const exe = process.env.CHROMIUM_PATH
    browser = await chromium.launch({ chromiumSandbox: true, ...(exe ? { executablePath: exe } : { channel: 'chromium' }) })
    page = await browser.newPage({ viewport: { width: 1600, height: 900 } })
    const css = await appCss(Object.values(BARS).join(''))
    await page.setContent(`<!doctype html><html data-scheme="dark"><head><style>${css}</style><style>${EDITOR_CSS}${SAVE_CSS}</style><style>body{margin:0!important}</style></head><body><div id="at" class="ed-tab" style="position:absolute;left:20px;top:200px"></div></body></html>`)
  }, 120_000)
  afterAll(async () => browser?.close())

  const draw = (html: string, style: string, width: number, zoom: number): Promise<void> =>
    page.evaluate(([html, style, width, zoom]) => {
      document.documentElement.dataset.style = style as string
      const at = document.getElementById('at')!
      at.style.width = `${width}px`
      at.style.setProperty('zoom', String(zoom))
      at.toggleAttribute('data-narrow', (width as number) < 900)
      at.innerHTML = html as string
    }, [html, style, width, zoom] as const)

  describe('the bars’ buttons', () => {
    for (const style of STYLES)
      for (const [name, html] of Object.entries(BARS))
        it(`guard: ${name}, ${style}: every button inside, read in order, and at 420 the last never alone`, async () => {
          for (const width of WIDTHS)
            for (const zoom of ZOOMS) {
              await draw(html, style, width, zoom)
              const got = await page.evaluate(() => {
                const bar = document.querySelector('.ed-save-notice')!.getBoundingClientRect()
                const all = [...document.querySelectorAll('.ed-save-notice button')].map((b) => ({ r: b.getBoundingClientRect(), last: b === [...document.querySelectorAll('[data-action]')].pop() }))
                const mid = (r: DOMRect): number => r.top + r.height / 2
                const read = all.every((b, i) => i === 0 || mid(all[i - 1].r) < mid(b.r) - 5 || (Math.abs(mid(all[i - 1].r) - mid(b.r)) <= 5 && all[i - 1].r.right <= b.r.left))
                const last = all.find((b) => b.last)!
                return { inside: all.every((b) => b.r.left >= bar.left && b.r.right <= bar.right && b.r.bottom <= bar.bottom), read, beside: all.filter((b) => !b.last && Math.abs(mid(b.r) - mid(last.r)) <= 5).length }
              })
              expect([width, zoom, got.inside, got.read, width < 420 || got.beside > 0]).toEqual([width, zoom, true, true, true])
            }
        })
  })
})
