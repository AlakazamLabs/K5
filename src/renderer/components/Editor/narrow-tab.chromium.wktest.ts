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
import { EditorStatusLine, SaveWord } from './EditorStatusLine'
import { SAVE_CSS } from './saveCss'
import { SaveNoticeBar } from './SaveNoticeBar'

const require = createRequire(import.meta.url)
const renderer = resolve(__dirname, '../..')

const FILE = 'price-list.md'
const barOf = (view: SaveNoticeView<string>): string => renderToStaticMarkup(h(SaveNoticeBar as FC<{ view: SaveNoticeView<string>; kind: string; onAction: () => void }>, { view, kind: 'k', onAction: () => undefined }))
const BARS: Record<string, string> = {
  'after Undo their save': barOf(saveNoticeView({ kind: 'undone' }, FILE)),
  'after a copy': barOf(saveNoticeView({ kind: 'copied', name: 'price-list (copy).md', held: true }, FILE)),
  'a copy failed': barOf(saveNoticeView({ kind: 'copy-failed', reason: 'the drive is full', held: true }, FILE)),
  'a merge': barOf(saveNoticeView({ kind: 'merged', kept: 1, comparing: false }, FILE)),
  'a refused live save': barOf(liveNoticeView({ kind: 'save-refused' }, FILE)),
}

const HELD = 'Not saved: the file still has their save'
const line = (o: { word: string; bad?: boolean; code?: boolean; narrow: boolean }): string =>
  renderToStaticMarkup(
    h(EditorStatusLine, {
      items: [
        ...(o.code ? [] : [{ id: 'words', node: '1247 words' }, { id: 'read', node: '6 min read' }]),
        { id: 'save', node: h(SaveWord, { word: o.word, tone: o.bad ? 'bad' : 'ok' }) },
        ...(o.code ? [{ id: 'pos', node: 'Ln 214, Col 37' }] : []),
      ],
      toggles: ['Full width', 'Wrap'].map((label) => ({ id: label, label, on: label === 'Wrap', onToggle: () => undefined })),
      facts: o.code ? ['TypeScript', 'UTF-8', 'LF'].map((f) => ({ id: f, node: f })) : [],
      narrow: o.narrow,
    }),
  )
const LINES: Record<string, string> = {
  'a long save word': line({ word: HELD, bad: true, narrow: true }),
  'the longest save word': line({ word: 'Not saved: a file with this name is there now', bad: true, narrow: true }),
  'saved': line({ word: 'Saved', narrow: true }),
  'code, with Ln and Col': line({ word: HELD, bad: true, code: true, narrow: true }),
}
const WIDE_LINE = line({ word: HELD, bad: true, narrow: false })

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
    const css = await appCss([...Object.values(BARS), ...Object.values(LINES), WIDE_LINE].join(''))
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

  describe('the bottom line', () => {
    interface Line {
      /** Buttons that stick out of the line. */
      out: string[]
      /** Each item: all of it in view, none of it, or cut. */
      items: Record<string, 'whole' | 'gone' | 'cut'>
      /** The save word ends in an ellipsis. */
      short: boolean
      text: string
      tip: string | null
      hit: boolean
    }
    const measure = (): Promise<Line> =>
      page.evaluate(() => {
        const row = document.querySelector('.ed-status')!
        const r = row.getBoundingClientRect()
        const buttons = [...row.querySelectorAll<HTMLElement>('button')]
        const first = buttons[0].getBoundingClientRect()
        const items: Record<string, 'whole' | 'gone' | 'cut'> = {}
        for (const el of row.querySelectorAll<HTMLElement>('[data-testid^="ed-stat-"]')) {
          const b = el.getBoundingClientRect()
          const inRow = b.top < r.bottom - 2 && b.bottom > r.top + 2
          const whole = inRow && b.left >= r.left - 0.5 && b.right <= first.left + 0.5
          items[el.dataset.testid!.slice(8)] = whole ? 'whole' : inRow ? 'cut' : 'gone'
        }
        const w = row.querySelector<HTMLElement>('[data-tone]')!
        const mid = { x: first.left + first.width / 2, y: first.top + first.height / 2 }
        return {
          out: buttons.filter((b) => b.getBoundingClientRect().right > r.right + 0.5 || b.getBoundingClientRect().left < r.left).map((b) => b.textContent ?? ''),
          items,
          short: w.scrollWidth > w.clientWidth && getComputedStyle(w).textOverflow === 'ellipsis',
          text: w.textContent ?? '',
          tip: w.getAttribute('title'),
          hit: buttons[0].contains(document.elementFromPoint(mid.x, mid.y)),
        }
      })

    for (const style of STYLES)
      for (const width of WIDTHS)
        for (const zoom of ZOOMS)
          it(`guard: ${style}, ${width} px at ${zoom * 100}%: the button stays inside, and no word is cut without an ellipsis`, async () => {
            for (const [name, html] of Object.entries(LINES)) {
              await draw(html, style, width, zoom)
              const m = await measure()
              expect([name, m.out, m.hit, Object.values(m.items).includes('cut'), m.items.save]).toEqual([name, [], true, false, 'whole'])
              // The whole text is there for the tip and for a screen reader.
              expect(m.tip).toBe(m.text)
              // The save word is shortened only once the words and the reading time are gone.
              if (m.short) expect([name, m.items.words ?? 'gone', m.items.read ?? 'gone']).toEqual([name, 'gone', 'gone'])
            }
            await draw(LINES.saved, style, width, zoom)
            expect((await measure()).items).toEqual({ words: 'whole', read: 'whole', save: 'whole' })
          })

    it('guard: the opened Display group stays inside a narrow tab', async () => {
      for (const style of STYLES)
        for (const width of WIDTHS) {
          await draw(LINES['code, with Ln and Col'].replace(/<\/div>$/, `<div class="ed-display">${WIDE_LINE.match(/<span class="ed-togs">.*?<\/button><\/span>/)![0]}<span class="ed-facts"><span class="ed-si">TypeScript</span><span class="ed-si">UTF-8</span><span class="ed-si">LF</span></span></div></div>`), style, width, 1)
          const b = await page.evaluate(() => {
            const r = document.querySelector('.ed-status')!.getBoundingClientRect()
            const d = document.querySelector('.ed-display')!.getBoundingClientRect()
            return d.left >= r.left && d.right <= r.right
          })
          expect([style, width, b]).toEqual([style, width, true])
        }
    })

    it('a wide tab shows everything, in order, whole', async () => {
      for (const style of STYLES) {
        await draw(WIDE_LINE, style, 1100, 1)
        const m = await measure()
        expect([m.items, m.short, m.out]).toEqual([{ words: 'whole', read: 'whole', save: 'whole' }, false, []])
        const lefts = await page.evaluate(() => [...document.querySelectorAll('[data-testid^="ed-stat-"]')].map((e) => e.getBoundingClientRect().left))
        expect(lefts).toEqual([...lefts].sort((a, b) => a - b))
      }
    })
  })
})
