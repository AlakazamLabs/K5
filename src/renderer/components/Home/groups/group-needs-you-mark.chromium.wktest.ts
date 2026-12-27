// The group bar's needs-you mark in a real browser: the live HomeGroupBar,
// lying (the open sidebar) and upright (the slim column of pictures), with
// the app's stylesheet and the bar's own, in all four looks. A group other
// than the one shown that holds somebody who needs you wears a small steady
// mark at its icon's top right: drawn whole inside its target (never cut by
// the bar's scroller), in the needs-you colour, round in Glass and square in
// Terminal; the group shown never does.
//
//   bun run test:chromium   (npx playwright install chromium first)
//
// CHROMIUM_PATH runs it in another build of Chrome.

import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, resolve } from 'node:path'
import { build, type Plugin } from 'esbuild'
import { chromium, type Browser, type Page } from 'playwright'
import { PNG } from 'pngjs'
import { compile } from 'tailwindcss'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'

const require = createRequire(import.meta.url)
const here = resolve(__dirname)
const renderer = resolve(__dirname, '../../..')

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
  name: 'group-mark-page',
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
    import HomeGroupBar from './HomeGroupBar'
    const groups = ['Bakery', 'Studio', 'Garden'].map((name, order) => ({ id: 'g' + order, name, icon: ['house', 'briefcase', 'leaf'][order], order, recentFirst: false, pinned: [] }))
    const noop = () => {}
    window.mountBar = () => {
      createRoot(document.getElementById('root')).render(
        h('div', { style: { display: 'flex', gap: '40px', padding: '40px' } },
          h('div', { 'data-bar': 'lying', style: { width: '240px' } },
            h(HomeGroupBar, { groups, currentId: 'g0', needsYou: new Set(['g0', 'g1']), onSelect: noop, onRename: () => 'saved', onSetIcon: noop, onCreate: () => null, onDelete: noop, onSetRecentFirst: noop, onReorderGroups: noop, swipe: null })),
          h('div', { 'data-bar': 'upright', style: { width: '48px' } },
            h(HomeGroupBar, { groups, currentId: 'g0', needsYou: new Set(['g0', 'g1']), orientation: 'vertical', onSelect: noop, onRename: () => 'saved', onSetIcon: noop, onCreate: () => null, onDelete: noop, onSetRecentFirst: noop, onReorderGroups: noop, swipe: null })),
        ),
      )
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

/** The app's stylesheet with the classes the bundled files use, and the
 *  bar's own sheet. */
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
  return compiler.build([...words]).replace(/@font-face\s*\{[^}]*\}/g, '') + readFileSync(resolve(here, 'home-groups.css'), 'utf8')
}

const LOOKS = [
  { key: 'glass light', style: 'glass', palette: 'veil', scheme: 'light' },
  { key: 'glass dark', style: 'glass', palette: 'yellow', scheme: 'dark' },
  { key: 'terminal light', style: 'terminal', palette: 'paper', scheme: 'light' },
  { key: 'terminal dark', style: 'terminal', palette: 'charcoal', scheme: 'dark' },
] as const

interface Mark {
  inside: boolean
  shown: boolean
  size: number[]
  radius: number
  pixel: number[]
  want: number[]
  label: string | null
  currentMarked: boolean
}

async function markOf(page: Page, bar: string): Promise<Mark> {
  const m = await page.evaluate((which) => {
    const root = document.querySelector(`[data-bar="${which}"]`)!
    const icon = root.querySelector('[data-group-id="g1"]') as HTMLElement
    const mark = icon.querySelector('[data-group-needs-you-mark]') as HTMLElement
    const scroller = root.querySelector('[data-group-bar-scroller]') as HTMLElement
    const r = mark.getBoundingClientRect()
    const t = icon.getBoundingClientRect()
    const s = scroller.getBoundingClientRect()
    const c = document.createElement('canvas').getContext('2d')!
    c.fillStyle = getComputedStyle(mark).backgroundColor
    c.fillRect(0, 0, 1, 1)
    return {
      box: [r.left, r.top, r.width, r.height],
      inside: r.left >= t.left && r.right <= t.right && r.top >= t.top && r.bottom <= t.bottom && r.top >= s.top && r.bottom <= s.bottom && r.left >= s.left && r.right <= s.right,
      shown: getComputedStyle(mark).visibility !== 'hidden' && getComputedStyle(mark).display !== 'none',
      radius: parseFloat(getComputedStyle(mark).borderTopLeftRadius),
      want: Array.from(c.getImageData(0, 0, 1, 1).data.slice(0, 3)),
      label: icon.getAttribute('aria-label'),
      currentMarked: !!root.querySelector('[data-group-id="g0"] [data-group-needs-you-mark]'),
    }
  }, bar)
  const [x, y, w, h] = m.box
  const png = PNG.sync.read(await page.screenshot({ clip: { x: x + w / 2 - 0.5, y: y + h / 2 - 0.5, width: 1, height: 1 } }))
  return { inside: m.inside, shown: m.shown, size: [Math.round(w), Math.round(h)], radius: m.radius, pixel: [png.data[0], png.data[1], png.data[2]], want: m.want, label: m.label, currentMarked: m.currentMarked }
}

describe('the group bar’s needs-you mark in a real browser', () => {
  let browser: Browser
  let js: string
  let css: string
  beforeAll(async () => {
    const exe = process.env.CHROMIUM_PATH
    browser = await chromium.launch({ chromiumSandbox: true, ...(exe ? { executablePath: exe } : { channel: 'chromium' }), args: ['--window-size=600,400'] })
    const b = await bundle()
    js = b.js
    css = await appCss(b.sources)
  }, 120_000)
  afterAll(async () => browser?.close())

  for (const look of LOOKS)
    it(`guard: ${look.key}: whole inside its icon, in the needs-you colour, ${look.style === 'glass' ? 'round' : 'square'}, lying and upright; the group shown has none`, async () => {
      const page = await (await browser.newContext({ viewport: { width: 600, height: 400 }, deviceScaleFactor: 2 })).newPage()
      const errors: string[] = []
      page.on('pageerror', (e) => errors.push(String(e)))
      await page.emulateMedia({ colorScheme: look.scheme })
      await page.addInitScript(([st, p, sc]) => {
        const keep: Record<string, string> = { 'k2.style.migrated-0-46-11-glass': '1', 'k2.style.migrated': '1', 'k2.style': st, 'k2.palette': p, ['k2.palette.' + sc]: p, 'k2.scheme': sc }
        for (const [k, v] of Object.entries(keep)) localStorage.setItem(k, v)
      }, [look.style, look.palette, look.scheme] as const)
      const html =
        `<!doctype html><html data-style="${look.style}" data-palette="${look.palette}" data-scheme="${look.scheme}"><head><style>html,body{margin:0;background:var(--color-bg)}</style></head>` +
        `<body><div id="root"></div></body></html>`
      await page.route('http://group-mark.test/', (r) => r.fulfill({ body: html, contentType: 'text/html' }))
      await page.goto('http://group-mark.test/')
      // As text, not markup: the sheet may hold a "</style>" in a string.
      await page.addStyleTag({ content: css })
      await page.addScriptTag({ content: js })
      await page.evaluate(() => (window as unknown as { mountBar(): void }).mountBar())
      await page.waitForSelector('[data-group-needs-you-mark]')
      await page.waitForTimeout(200)
      expect(errors).toEqual([])
      expect(await page.evaluate(() => [document.documentElement.dataset.style, document.documentElement.dataset.scheme])).toEqual([look.style, look.scheme])
      for (const bar of ['lying', 'upright']) {
        const m = await markOf(page, bar)
        const off = Math.max(...m.pixel.map((v, i) => Math.abs(v - m.want[i])))
        console.log(`MARK ${look.key} ${bar} ${JSON.stringify(m)}`)
        expect(m, bar).toMatchObject({ inside: true, shown: true, size: [5, 5], label: 'Studio, needs you', currentMarked: false })
        expect(off, `${bar} pixel ${m.pixel} want ${m.want}`).toBeLessThanOrEqual(3)
        if (look.style === 'glass') expect(m.radius, bar).toBeGreaterThan(2)
        else expect(m.radius, bar).toBe(0)
      }
      await page.close()
    })
})
