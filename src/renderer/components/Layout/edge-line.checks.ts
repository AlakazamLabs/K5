// The hidden sidebar's needs-you line at the window's very edge, as PIXELS in a
// real engine (edge-line.wktest.ts: WebKit, the Mac app's; the .chromium
// one: Chromium, the Windows app's). Glass draws the room's row 8px in from
// the window's edge (the window inset), and that row cuts off what spills out
// of it. The line lies in that inset, outside the row: it must show there
// all the same, also with something composited beside it (the terminal's
// WebGL canvas, an element with will-change) that gives the peek a
// compositing layer of its own. The live EdgePeek, its stylesheet; who needs
// you is held still.

import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { build, type Plugin } from 'esbuild'
import { chromium, webkit, type Browser, type Page } from 'playwright'
import { PNG } from 'pngjs'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'

const here = resolve(__dirname)
const renderer = resolve(__dirname, '../..')

/** A room in front, agent 0 waiting, no dialog, no Browser pages. */
const STUBS: Record<string, string> = {
  './edge-peek-needs-you': `export const useNeedsYouNames = () => window.__names ?? 'agent 0'; export const needsYouTip = (n) => (n ? 'Needs you: ' + n : undefined)`,
  './joined-agents': `export const useJoinedAgents = () => ({ ids: [], leaving: [], asking: false })`,
  '@/lib/page-layers': `export const setPageStrip = () => {}`,
  '@/stores/sidebar': `export const isSidebarResizing = () => false`,
  '@/lib/home-pick': `export const useHomePick = () => {}`,
  '@/stores/projects': `export const useProjectsStore = (sel) => sel({ activeWorkspaceId: null })`,
  '@/lib/desktop-mode/on-screen': `export const useDesktopOnScreen = () => true`,
  '@/components/DesktopMode/DesktopOverview': `export const useDesktopOverviewStore = (sel) => sel({ open: false })`,
  '@/hooks/useReducedMotion': `export const useReducedMotion = () => false`,
  '@/lib/tip': `export const useTip = () => (t) => t ?? undefined`,
  '@/lib/browser-overlay': `export const overlayClaims = () => []; export const subscribeOverlayClaims = () => () => {}; export const useBrowserOverlay = () => {}`,
  './NavTile': `import { createElement, forwardRef } from 'react'; export const NavTile = forwardRef((p, ref) => createElement('div', { ...p, ref, 'data-nav-tile': '' }))`,
}
const appPaths: Plugin = {
  name: 'edge-line-page',
  setup(b) {
    b.onResolve({ filter: /.*/ }, (args) => (args.path in STUBS ? { path: args.path, namespace: 'stub' } : undefined))
    // Typed against the real module, so tsc names an export it lacks.
    b.onResolve({ filter: /^@\/lib\/workspace-switch-focus$/ }, () => ({ path: resolve(here, 'edge-line.focus-stub.ts') }))
    b.onLoad({ filter: /.*/, namespace: 'stub' }, (args) => ({ contents: STUBS[args.path], loader: 'js', resolveDir: here }))
    b.onResolve({ filter: /^@\// }, (args) => b.resolve(`./${args.path.slice(2)}`, { resolveDir: renderer, kind: args.kind }))
  },
}

/** The app's shell as Layout draws it: the window's inset round the room's
 *  row, which cuts off what spills out of it; the peek first in that row; the
 *  room's area beside it, with `neighbour` in it (and one under the peek). */
export async function edgeLineBundle(): Promise<string> {
  const entry = `
    import { createElement as h } from 'react'
    import { createRoot } from 'react-dom/client'
    import { EdgePeek } from './EdgePeek'
    function Neighbour({ kind }) {
      if (kind === 'webgl') return h('canvas', { width: 400, height: 300, ref: (c) => { const g = c && (c.getContext('webgl2') || c.getContext('webgl')); if (g) { g.clearColor(0.1, 0.1, 0.12, 1); g.clear(g.COLOR_BUFFER_BIT) } }, style: { width: '400px', height: '300px', display: 'block' } })
      if (kind === 'will-change') return h('div', { style: { width: '400px', height: '300px', willChange: 'transform', background: 'black' } })
      return null
    }
    window.mountLine = ({ inset, neighbour }) => {
      createRoot(document.getElementById('root')).render(
        h('div', { style: { display: 'flex', flexDirection: 'column', height: '100%', overflow: 'hidden', padding: inset + 'px', boxSizing: 'border-box', background: 'black' } },
          h('div', { style: { height: '38px', flex: 'none' } }),
          h('div', { 'data-rail-hidden': '', style: { position: 'relative', display: 'flex', flex: '1', minHeight: 0, overflow: 'hidden', background: 'black' } },
            h(EdgePeek, { width: 260 }, h('div', null, 'sidebar')),
            h('div', { 'data-call-tile-area': '', style: { flex: '1', minWidth: '0', position: 'relative' } }, h(Neighbour, { kind: neighbour })))))
    }
  `
  const out = await build({
    stdin: { contents: entry, resolveDir: here, loader: 'ts' },
    bundle: true,
    write: false,
    format: 'iife',
    target: 'es2022',
    jsx: 'automatic',
    loader: { '.css': 'empty' },
    define: { 'process.env.NODE_ENV': '"production"', 'import.meta.env.DEV': 'false' },
    plugins: [appPaths],
  })
  return out.outputFiles[0].text
}

export const EDGE_LINE_CSS = `:root { --ny-edge: orange; }\n` + readFileSync(resolve(here, './edge-peek.css'), 'utf8')

/** Orange pixels at the window's edge (x 0 to 3) down the room's height. */
async function orangeAtEdge(page: Page): Promise<{ orange: number; seen: number }> {
  const png = PNG.sync.read(await page.screenshot({ clip: { x: 0, y: 120, width: 6, height: 300 } }))
  let orange = 0
  let seen = 0
  for (let y = 0; y < png.height; y++)
    for (let x = 0; x < Math.min(png.width, 3 * (png.width / 6)); x++) {
      const i = (y * png.width + x) * 4
      seen++
      const [r, g, b] = [png.data[i], png.data[i + 1], png.data[i + 2]]
      if (r > 200 && g > 120 && g < 200 && b < 60) orange++
    }
  return { orange, seen }
}

export function edgeLineSuite(engine: 'chromium' | 'webkit'): void {
  describe(`the hidden sidebar's needs-you line, as pixels (${engine})`, () => {
    let browser: Browser
    let script: string
    beforeAll(async () => {
      const exe = process.env.CHROMIUM_PATH
      browser = engine === 'chromium' ? await chromium.launch({ chromiumSandbox: true, ...(exe ? { executablePath: exe } : { channel: 'chromium' }) }) : await webkit.launch()
      script = await edgeLineBundle()
    }, 120_000)
    afterAll(async () => browser?.close())

    for (const inset of [8, 0])
      for (const neighbour of ['none', 'will-change', 'webgl'] as const)
        it(`guard: window inset ${inset}px, ${neighbour === 'none' ? 'nothing composited' : `a ${neighbour} neighbour`}: the line is drawn at the window's edge`, async () => {
          const page = await (await browser.newContext({ viewport: { width: 1000, height: 640 } })).newPage()
          const errors: string[] = []
          page.on('pageerror', (e) => errors.push(String(e)))
          await page.setContent(`<!doctype html><html><head><style>html,body,#root{height:100%;margin:0} ${EDGE_LINE_CSS}</style></head><body><div id="root"></div></body></html>`)
          await page.addScriptTag({ content: script })
          await page.evaluate((o) => (window as unknown as { mountLine: (o: unknown) => void }).mountLine(o), { inset, neighbour })
          await page.waitForSelector('[data-edge-peek-line]')
          await page.waitForTimeout(200)
          expect(errors).toEqual([])
          // On the page itself, never inside the row that cuts off its inset.
          expect(await page.evaluate(() => [document.querySelector('[data-edge-peek-line]')!.parentElement === document.body, !!document.querySelector('[data-rail-hidden] [data-edge-peek-line]')])).toEqual([true, false])
          const { orange, seen } = await orangeAtEdge(page)
          expect(orange / seen, `${orange} of ${seen} pixels orange`).toBeGreaterThan(0.9)
          await page.close()
        })
  })
}
