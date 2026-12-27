// Home's collapsed sidebar on REAL boxes, in full Chromium: the live Layout
// (with Home's props: its own sidebar, no tiles), EdgePeek, their stylesheets
// and Desktop mode's grid. Collapsed, nothing is drawn at the left: the room's
// area starts at the content row's left edge (x ≈ 0), a point a few px in is
// the room's, and a rest at the window's edge slides Home's own open sidebar
// in. Boxes faked in jsdom can't show a rail that takes width, so this
// measures the browser's own.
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

/** What Layout and the peek read from the app, held still: collapsed, a
 *  room in front, nobody needing you, no dialog, no Browser pages, no top
 *  bar's insides. Layout, the peek, its box, its rules, the collapsed style
 *  and the zoom helpers are the real ones. */
const SIDEBAR = `
  export const useSidebarDisplayWidth = () => 260
  export const useSidebarStore = (sel) => sel({ isCollapsed: true })
  export const isSidebarResizing = () => false
`
const STUBS: Record<string, string> = {
  '../../stores/sidebar': SIDEBAR,
  '@/stores/sidebar': SIDEBAR,
  '../../stores/panels': `export const usePanelsStore = (sel) => sel({ leftPanelOpen: false, rightPanelOpen: false })`,
  '../TopBar/TopBar': `import { createElement as h } from 'react'; export default () => h('header', { 'data-top-bar': '', style: { height: '38px', flex: 'none' } })`,
  './AnimatedDrawer': `export default () => null`,
  './sidebar-floor-motion': `export const useSidebarFloorMotion = () => {}`,
  './sidebar-moves-pages': `export const useSidebarMovesPages = () => {}`,
  './GapEdge': `export const GapEdgeLayer = ({ children }) => children`,
  '@/components/Voice/CallPlace': `export const RoomCallBand = () => null`,
  '@/components/DesktopMode/DesktopShell': `
    import { createElement as h } from 'react'
    export const DESKTOP_ROW_CLASS = 'flex-1 overflow-hidden'
    export const DesktopBottomBar = () => h('div', { 'data-desktop-bar': '', style: { height: '48px' } })
    export const DesktopSidebarTop = () => h('div', { 'data-desktop-sidebar-top': '', 'data-stoplight-spacer': '', style: { height: '38px' } })
    export const desktopLightsPlace = () => 'sidebar'
    export const hasDesktopSidebarTop = () => true
    export const desktopLightsOverSidebar = () => true
    export const desktopLightsAway = () => false
  `,
  '@/components/DesktopMode/DesktopSidebarTiles': `import { createElement as h } from 'react'; export const DesktopSidebarTiles = () => h('div', { 'data-tiles': '' })`,
  '@/lib/desktop-mode/sidebar-tiles': `export const TILE_OPEN_EXTRA_PX = 8`,
  '@/stores/sidebar-tiles-extra': `export const useSidebarTilesExtraStore = { getState: () => ({ set: () => {} }) }`,
  './edge-peek-needs-you': `export const useNeedsYouNames = () => ''; export const needsYouTip = () => undefined`,
  './joined-agents': `export const useJoinedAgents = () => ({ ids: [], leaving: [], asking: false })`,
  '@/lib/page-layers': `export const setPageStrip = () => {}`,
  // Hidden is the style measured here; the pictures rail has its own page.
  './collapsed-style': `export const useCollapsedStyle = () => 'hidden'; export const collapsedHidesSidebar = () => true`,
  './PicturesRail': `export const PICTURES_RAIL_PX = 61; export const PicturesRail = () => null`,
  '@/lib/home-pick': `export const useHomePick = () => {}`,
  '@/stores/projects': `export const useProjectsStore = (sel) => sel({ activeWorkspaceId: null })`,
  '@/lib/desktop-mode/on-screen': `export const useDesktopOnScreen = () => true`,
  '@/components/DesktopMode/DesktopOverview': `export const useDesktopOverviewStore = (sel) => sel({ open: false })`,
  '@/lib/workspace-switch-focus': `export const isModalOpen = () => false`,
  '@/lib/page-held': `export const pageHeld = () => false; export const elementAt = () => null`,
  '@/hooks/useReducedMotion': `export const useReducedMotion = () => false`,
  '@/lib/tip': `export const useTip = () => (t) => t ?? undefined`,
  '@/lib/browser-overlay': `export const overlayClaims = () => []; export const subscribeOverlayClaims = () => () => {}; export const useBrowserOverlay = () => {}`,
  './NavTile': `import { createElement, forwardRef } from 'react'; export const NavTile = forwardRef((p, ref) => createElement('div', { ...p, ref, 'data-nav-tile': '' }))`,
}

const appPaths: Plugin = {
  name: 'peek-everywhere-page',
  setup(b) {
    b.onResolve({ filter: /.*/ }, (args) => (args.path in STUBS ? { path: args.path, namespace: 'stub' } : undefined))
    b.onLoad({ filter: /.*/, namespace: 'stub' }, (args) => ({ contents: STUBS[args.path], loader: 'js', resolveDir: here }))
    // `@/…` resolves to src/renderer, as in the app's Vite config.
    b.onResolve({ filter: /^@\// }, (args) => b.resolve(`./${args.path.slice(2)}`, { resolveDir: renderer, kind: args.kind }))
  },
}

async function bundle(): Promise<string> {
  const entry = `
    import { createElement as h } from 'react'
    import { createRoot } from 'react-dom/client'
    import Layout from './Layout'
    window.mountLayout = (desktop) => {
      createRoot(document.getElementById('root')).render(
        h(Layout, {
          sidebar: h('div', { 'data-home-sidebar': '' }, 'Home nav'),
          sidebarTiles: false,
          desktopMode: desktop,
          isWorkspaceRoom: true,
        }, h('div', { 'data-room': '', style: { height: '100%' } })),
      )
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
    define: { 'process.env.NODE_ENV': '"production"', 'import.meta.env': JSON.stringify({ DEV: false, PROD: true, MODE: 'production' }) },
    plugins: [appPaths],
  })
  return out.outputFiles[0].text
}

async function appCss(): Promise<string> {
  const compiler = await compile(readFileSync(resolve(renderer, 'globals.css'), 'utf8'), {
    base: renderer,
    loadStylesheet: async (id: string, base: string) => {
      const path = id === 'tailwindcss' ? require.resolve('tailwindcss/index.css') : resolve(base, id)
      return { path, base: dirname(path), content: readFileSync(path, 'utf8') }
    },
  })
  // Layout's own classes (Layout.tsx), so the row is the flex row it is in the app.
  const classes = ['flex', 'h-full', 'w-full', 'flex-col', 'overflow-hidden', 'relative', 'flex-1', 'min-w-0', 'min-h-0', 'gap-[var(--gap-pane)]', 'p-[var(--inset-window)]', 'bg-[var(--color-bg-canvas)]', 'pointer-events-none', 'absolute', 'inset-0']
  const own = ['../DesktopMode/desktop-mode.css', '../DesktopMode/desktop-lights.css', './edge-peek.css'].map((p) => readFileSync(resolve(here, p), 'utf8'))
  return [compiler.build(classes).replace(/@font-face\s*\{[^}]*\}/g, ''), ...own].join('\n')
}

interface Boxes {
  row: { left: number; top: number }
  area: { left: number; top: number; width: number; height: number }
  /** What a point 10px in from the row's left edge, half way down the area, is. */
  hitIsRoom: boolean
  /** Anything drawn with a width in the row before the room's area. */
  before: string[]
}

async function measure(page: Page): Promise<Boxes> {
  return page.evaluate(() => {
    const row = document.querySelector('[data-rail-hidden]')!.getBoundingClientRect()
    const area = document.querySelector('[data-call-tile-area]')!.getBoundingClientRect()
    const hit = document.elementFromPoint(row.left + 10, area.top + area.height / 2)
    const before: string[] = []
    for (const el of Array.from(document.querySelector('[data-rail-hidden]')!.children)) {
      if (el.hasAttribute('data-call-tile-area')) break
      const r = el.getBoundingClientRect()
      if (r.width > 0) before.push(el.outerHTML.slice(0, 80))
    }
    return {
      row: { left: row.left, top: row.top },
      area: { left: area.left, top: area.top, width: area.width, height: area.height },
      hitIsRoom: !!hit?.closest('[data-call-tile-area]'),
      before,
    }
  })
}

describe("Home's collapsed sidebar on real boxes: no rail, the page from x 0, the peek at the edge", () => {
  let browser: Browser
  let script: string
  let css: string
  beforeAll(async () => {
    const exe = process.env.CHROMIUM_PATH
    browser = await chromium.launch({ chromiumSandbox: true, ...(exe ? { executablePath: exe } : { channel: 'chromium' }), args: ['--window-size=1200,800', '--hide-scrollbars'] })
    script = await bundle()
    css = await appCss()
  }, 120_000)
  afterAll(async () => browser?.close())

  async function open(desktop: boolean, width = 1200): Promise<Page> {
    const page = await (await browser.newContext({ viewport: { width, height: 800 } })).newPage()
    const errors: string[] = []
    page.on('pageerror', (e) => errors.push(String(e)))
    await page.setContent(`<!doctype html><html data-style="terminal"><head><style>html,body,#root{height:100%;margin:0} ${css}</style></head><body><div id="root"></div></body></html>`)
    await page.addScriptTag({ content: script })
    await page.evaluate((d) => (window as unknown as { mountLayout: (d: boolean) => void }).mountLayout(d), desktop)
    await page.waitForSelector('[data-edge-peek-zone]')
    await page.waitForTimeout(100)
    expect(errors).toEqual([])
    return page
  }

  for (const desktop of [false, true])
    it(`guard: ${desktop ? 'Desktop mode' : 'Home'}: nothing drawn at the left, the room from the row's left edge, and a rest at the edge opens Home's own sidebar`, async () => {
      const page = await open(desktop)
      const m = await measure(page)
      const what = JSON.stringify(m)
      expect(m.before, what).toEqual([])
      expect(m.area.width, what).toBeGreaterThan(1000)
      expect(Math.abs(m.area.left - m.row.left), what).toBeLessThan(1)
      expect(m.area.left, what).toBeLessThan(20) // the window's inset at most
      expect(m.hitIsRoom, what).toBe(true)
      expect(await page.$('[data-home-sidebar]')).toBeNull()

      // In the window, then a rest at the edge, half way down the room's area.
      const y = m.area.top + m.area.height / 2
      await page.mouse.move(400, y)
      await page.mouse.move(3, y)
      await page.waitForTimeout(400)
      expect(await page.$('[data-edge-peek-box] [data-home-sidebar]')).not.toBeNull()
      expect(await page.$('[data-edge-peek-panel][data-shown]')).not.toBeNull()
      // Over the page: the room's area kept its place.
      const after = await measure(page)
      expect(Math.abs(after.area.left - m.area.left), JSON.stringify(after)).toBeLessThan(1)
      await page.close()
    })

  it('guard: a window narrower than the sidebar: the peek is never wider than the window, its right edge on screen', async () => {
    const page = await open(false, 220)
    const m = await measure(page)
    const y = m.area.top + m.area.height / 2
    await page.mouse.move(150, y)
    await page.mouse.move(3, y)
    await page.waitForTimeout(400)
    const boxes = await page.evaluate(() => {
      const r = (sel: string): { left: number; right: number } => {
        const b = document.querySelector(sel)!.getBoundingClientRect()
        return { left: b.left, right: b.right }
      }
      return { box: r('[data-edge-peek-box]'), nav: r('[data-edge-peek-panel] > [data-nav-tile]'), width: document.documentElement.clientWidth }
    })
    const what = JSON.stringify(boxes)
    expect(boxes.box.right, what).toBeLessThanOrEqual(boxes.width)
    expect(boxes.nav.right, what).toBeLessThanOrEqual(boxes.width)
    expect(boxes.nav.right - boxes.nav.left, what).toBeGreaterThan(150)
    await page.close()
  })
})
