// A message in a pane, on REAL boxes in full Chromium (jsdom has no layout):
// the app's own Toast in panes of several widths, in both Styles. A long
// message sits at the pane's right like a short one, never wider than a
// message or its pane, and the space beside it belongs to the pane: a click
// there lands there.
//
//   bun run test:chromium   (npx playwright install chromium first)
//
// CHROMIUM_PATH runs it in another build of Chrome.

import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, resolve } from 'node:path'
import { build, type Plugin } from 'esbuild'
import { chromium, type Browser, type Page } from 'playwright'
import { compile } from 'tailwindcss'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'

const require = createRequire(import.meta.url)
const here = resolve(__dirname)
const renderer = resolve(__dirname, '../..')

/** The desktop shell's bridge is not here: every call answers nothing. */
const TAURI = `
  const nothing = () => Promise.resolve(() => {})
  const win = () => ({ label: 'main', listen: nothing, onFocusChanged: nothing, isFocused: () => Promise.resolve(true) })
  class Nothing {}
  module.exports = {
    invoke: nothing, listen: nothing, emit: nothing, emitTo: nothing, openUrl: nothing, readText: nothing,
    writeText: nothing, revealItemInDir: nothing, getAllWindows: () => Promise.resolve([]),
    getCurrentWindow: win, getCurrentWebviewWindow: win, Channel: Nothing, Window: Nothing,
  }
`

const appPaths: Plugin = {
  name: 'toast-page',
  setup(b) {
    b.onResolve({ filter: /^@tauri-apps\// }, (args) => ({ path: args.path, namespace: 'tauri' }))
    b.onLoad({ filter: /.*/, namespace: 'tauri' }, () => ({ contents: TAURI, loader: 'js' }))
    // `@/…` resolves to src/renderer, as in the app's Vite config.
    b.onResolve({ filter: /^@\// }, (args) => b.resolve(`./${args.path.slice(2)}`, { resolveDir: renderer, kind: args.kind }))
    b.onResolve({ filter: /^@shared\// }, (args) =>
      b.resolve(`./${args.path.slice(8)}`, { resolveDir: resolve(renderer, '../shared'), kind: args.kind }),
    )
  },
}

async function bundle(): Promise<{ js: string; sources: string[] }> {
  const entry = `
    import { createElement as h } from 'react'
    import { createRoot } from 'react-dom/client'
    import Toast from './Toast'
    import { useToastStore } from '@/stores/toast'
    createRoot(document.getElementById('root')).render(h(Toast))
    window.say = (words) => {
      useToastStore.setState({ toasts: [] })
      for (const w of words) useToastStore.getState().addToast(w, 'warning', 600000, { label: 'Undo', onClick: () => {} })
    }
  `
  const out = await build({
    stdin: { contents: entry, resolveDir: here, loader: 'ts' },
    bundle: true,
    write: false,
    metafile: true,
    format: 'iife',
    target: 'es2022',
    jsx: 'automatic',
    loader: { '.css': 'empty', '.svg': 'dataurl', '.png': 'dataurl' },
    define: { 'process.env.NODE_ENV': '"production"', 'import.meta.env': JSON.stringify({ DEV: false, PROD: true, MODE: 'production' }) },
    plugins: [appPaths],
    logLevel: 'silent',
  })
  const sources = Object.keys(out.metafile.inputs).filter((p) => /\.(tsx?|jsx?)$/.test(p) && !p.includes('node_modules'))
  return { js: out.outputFiles[0].text, sources }
}

/** The app's stylesheet with the classes the bundled files use. */
async function appCss(sources: string[]): Promise<string> {
  const compiler = await compile(readFileSync(resolve(renderer, 'globals.css'), 'utf8'), {
    base: renderer,
    loadStylesheet: async (id: string, base: string) => {
      const path = id === 'tailwindcss' ? require.resolve('tailwindcss/index.css') : resolve(base, id)
      return { path, base: dirname(path), content: readFileSync(path, 'utf8') }
    },
  })
  const words = new Set<string>()
  for (const s of sources) for (const w of readFileSync(resolve(process.cwd(), s), 'utf8').split(/[\s'"`{}]+/)) if (w) words.add(w)
  return compiler.build([...words]).replace(/@font-face\s*\{[^}]*\}/g, '')
}

const LONG = 'price-list.md was changed or removed outside the app while it was open, so what you typed was not written to it; it is kept on this computer.'
const SHORT = 'Link copied'
/** The stack's distance from the pane's edges, and a message's widest. */
const EDGE = 12
const WIDEST = 360

interface Got {
  boxes: Array<{ left: number; right: number; width: number }>
  pane: { left: number; right: number }
  /** What a click just left of the first message lands on. */
  beside: string | null
}

describe('messages in a pane', () => {
  let browser: Browser
  let page: Page
  const errors: string[] = []
  beforeAll(async () => {
    const exe = process.env.CHROMIUM_PATH
    browser = await chromium.launch({ chromiumSandbox: true, ...(exe ? { executablePath: exe } : { channel: 'chromium' }) })
    page = await browser.newPage({ viewport: { width: 1200, height: 700 } })
    page.on('pageerror', (e) => errors.push(String(e)))
    const { js, sources } = await bundle()
    await page.route('http://toast.test/', (r) => r.fulfill({ body: '<!doctype html><html data-scheme="dark"><body><div id="root"></div><div id="pane" data-toast-host="pane" style="position:absolute;left:100px;top:50px;height:500px"></div></body></html>', contentType: 'text/html' }))
    await page.goto('http://toast.test/')
    // As text, not markup: the sheet may hold a "</style>" in a string.
    await page.addStyleTag({ content: await appCss(sources) })
    await page.addScriptTag({ content: js })
  }, 120_000)
  afterAll(async () => browser?.close())

  const draw = async (style: string, width: number, words: string[]): Promise<Got> => {
    await page.evaluate(([style, width, words]) => {
      document.documentElement.dataset.style = style as string
      document.getElementById('pane')!.style.width = `${width}px`
      ;(window as unknown as { say(w: string[]): void }).say(words as string[])
    }, [style, width, words] as const)
    await page.waitForFunction((n) => document.querySelectorAll('#pane [data-toast-item]').length === n, words.length)
    return page.evaluate(() => {
      const at = (r: DOMRect): { left: number; right: number; width: number } => ({ left: r.left, right: r.right, width: r.width })
      const boxes = [...document.querySelectorAll('#pane [data-toast-item] > div')].map((b) => b.getBoundingClientRect())
      const pane = document.getElementById('pane')!.getBoundingClientRect()
      const x = boxes[0].left - 8
      const x2 = pane.left + 20
      const y = boxes[0].top + boxes[0].height / 2
      const hit = [x, x2].filter((v) => v > pane.left && v < boxes[0].left).map((v) => document.elementFromPoint(v, y)?.id ?? '')
      return { boxes: boxes.map(at), pane: { left: pane.left, right: pane.right }, beside: hit.find((id) => id !== 'pane') ?? (hit.length ? 'pane' : null) }
    })
  }

  for (const style of ['terminal', 'glass'])
    for (const width of [900, 760, 420, 300])
      it(`guard: ${style}, a pane of ${width} px: at the right, within the pane, and the space beside is the pane's`, async () => {
        for (const words of [[LONG], [SHORT], [LONG, SHORT]]) {
          const got = await draw(style, width, words)
          for (const b of got.boxes) {
            expect(Math.abs(got.pane.right - EDGE - b.right)).toBeLessThanOrEqual(1)
            expect(b.left).toBeGreaterThanOrEqual(got.pane.left + EDGE - 1)
            expect(b.width).toBeLessThanOrEqual(WIDEST + 1)
          }
          expect([words.length, got.beside]).toEqual([words.length, 'pane'])
        }
        // A long one is as wide as a message gets, or as its pane allows.
        expect(Math.round((await draw(style, width, [LONG])).boxes[0].width)).toBe(Math.min(WIDEST, width - 2 * EDGE))
        expect(errors).toEqual([])
      })
})
