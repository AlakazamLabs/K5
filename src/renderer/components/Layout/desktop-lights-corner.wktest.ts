// Desktop mode's window buttons in the window's corner, above the sidebar, on
// REAL boxes, in WebKit (the Mac and Linux app's engine) and full Chromium:
// the live Layout with the Server view's own sidebar, its stylesheets and
// tokens, at app zoom 50, 100, 150 and 200 %.
//   - the pictures' column is as wide in Desktop mode as out of it;
//   - the sidebar's tile starts under the buttons' strip, collapsed to its
//     pictures, slid out, pinned open (a list and tiles) and, chosen Hidden,
//     slid in;
//   - nothing of the desktop lies under the buttons: macOS's native ones (a
//     stand-in box: they don't zoom, they end the spacer's width past the
//     row's start), and Linux's own squares.
//   - macOS full screen (no buttons): the strip goes in every sidebar state,
//     the tile and the desktop take the window's top, and a filled window
//     follows at once;
//   - Hidden (macOS): the buttons go with the sidebar: away, no strip and
//     the desktop from the top; slid in, the corner's own ground under the
//     buttons over the desktop, which doesn't move; the corner is the
//     sidebar's: a jump onto the buttons, the strip, a press or drag there
//     keep it open; onto the page or out of the window, it closes.
//
//   bun run test:webkit   (npx playwright install webkit chromium first)

import { readFileSync, readdirSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, join, resolve } from 'node:path'
import { build, type Plugin } from 'esbuild'
import { chromium, webkit, type Browser, type BrowserType, type Page } from 'playwright'
import { compile } from 'tailwindcss'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'
import { NO_GLOB } from './page-defines'

const require = createRequire(import.meta.url)
const renderer = resolve(__dirname, '../..')
const root = resolve(renderer, '../..')

/** Only what is beside the sidebar is held still. */
const STUBS: Record<string, string> = {
  '../TopBar/TopBar': `import { createElement as h } from 'react'; export default () => h('header', { 'data-top-bar': '', style: { height: '38px', flex: 'none' } }); export const TopBarLeftCluster = () => null; export const TopBarRightCluster = () => null`,
  './AnimatedDrawer': `export default () => null`,
  '@/components/Voice/CallPlace': `export const RoomCallBand = () => null`,
}
const plugin: Plugin = {
  name: 'desktop-lights-corner-page',
  setup(b) {
    b.onResolve({ filter: /.*/ }, (a) => (a.path in STUBS && /components\/Layout\/Layout\.tsx$/.test(a.importer) ? { path: a.path, namespace: 'stub' } : undefined))
    b.onLoad({ filter: /.*/, namespace: 'stub' }, (a) => ({ contents: STUBS[a.path], loader: 'js', resolveDir: __dirname }))
    b.onResolve({ filter: /\?raw$/ }, async (a) => {
      const r = await b.resolve(a.path.replace(/\?raw$/, ''), { resolveDir: a.resolveDir, kind: a.kind })
      return r.errors.length ? { errors: r.errors } : { path: r.path, namespace: 'raw' }
    })
    b.onLoad({ filter: /.*/, namespace: 'raw' }, (a) => ({ contents: readFileSync(a.path, 'utf8'), loader: 'text' }))
    b.onResolve({ filter: /\?(url|worker)/ }, (a) => ({ path: a.path, namespace: 'none' }))
    b.onLoad({ filter: /.*/, namespace: 'none' }, () => ({ contents: `export default ''`, loader: 'js' }))
  },
}

const ENTRY = `
  import { createElement as h, useEffect, useRef, useState } from 'react'
  import { createRoot } from 'react-dom/client'
  import { slotPx } from '@/lib/desktop-mode/geometry'
  import { setMacFullscreen } from '@/lib/mac-fullscreen'
  import Layout from '@/components/Layout/Layout'
  import Sidebar from '@/components/Sidebar/Sidebar'
  import { useProjectsStore } from '@/stores/projects'
  import { useConnectHostStore } from '@/stores/connect-host'
  import { useSidebarStore } from '@/stores/sidebar'
  import { usePageViewStore } from '@/stores/page-view'
  import { useCollapsedStyleStore } from '@/components/Layout/collapsed-style'
  import { applyAppZoomToDocument } from '@/lib/app-zoom'
  import { stoplightSpacerPx } from '@/lib/traffic-lights'
  window.collapse = (on) => useSidebarStore.setState({ isCollapsed: on })
  window.fullscreen = (on) => setMacFullscreen(on)
  // A window the person filled (maximised), placed by the desktop's own
  // geometry in the room's area, followed as that area changes.
  function Filled() {
    const ref = useRef(null)
    const [size, setSize] = useState({ w: 0, h: 0 })
    useEffect(() => {
      const el = ref.current
      const ro = new ResizeObserver(() => setSize({ w: el.clientWidth, h: el.clientHeight }))
      ro.observe(el)
      return () => ro.disconnect()
    }, [])
    const p = slotPx('max', size.w, size.h)
    return h('div', { ref, style: { position: 'relative', height: '100%' } },
      h('div', { 'data-filled-window': '', style: { position: 'absolute', left: p.x, top: p.y, width: p.w, height: p.h } }))
  }
  // The app zoom, and the spacer the native buttons' controller writes with it.
  window.zoomTo = (z) => {
    window.__k2Zoom = z
    applyAppZoomToDocument(z)
    const inset = parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--inset-window')) || 0
    document.documentElement.style.setProperty('--k2-stoplight-spacer', stoplightSpacerPx(z, inset) + 'px')
  }
  window.mount = ({ desktop, tiles, collapsed, style }) => {
    const projects = Array.from({ length: 8 }, (_, i) => ({
      id: 'p' + i, name: 'agent ' + i, handle: 'agent-' + i, path: '/w/a' + i, color: 'var(--color-accent)', tabOrder: i, worktreeMode: 0, iconUrl: null, focusGroupId: null,
      pinned: i < 2 ? 1 : 0, manuallyActive: 0, heartbeatEnabled: 0, agentMode: 'agent',
      workspaces: [{ id: 'w' + i, projectId: 'p' + i, type: 'branch', name: 'main', tabOrder: 0, navVisible: 1 }],
    }))
    useProjectsStore.setState({ projects, activeProjectId: 'p1', activeWorkspaceId: 'w1' })
    useConnectHostStore.setState({ connectionStatus: 'connected' })
    usePageViewStore.getState().setPage('agents')
    useSidebarStore.setState({ isCollapsed: collapsed, width: 260, widthChosen: true })
    useCollapsedStyleStore.setState({ style })
    createRoot(document.getElementById('root')).render(
      h(Layout, { sidebar: h(Sidebar), sidebarTiles: true, tilesChosen: tiles, isWorkspaceRoom: true, desktopMode: desktop }, h(Filled)),
    )
  }
`

async function bundle(): Promise<string> {
  const out = await build({
    stdin: { contents: ENTRY, resolveDir: renderer, loader: 'ts' },
    bundle: true,
    write: false,
    format: 'iife',
    target: 'es2022',
    jsx: 'automatic',
    logLevel: 'silent',
    outdir: root,
    loader: { '.css': 'empty', '.png': 'dataurl', '.svg': 'dataurl', '.wasm': 'empty', '.woff': 'empty', '.woff2': 'empty' },
    define: { 'process.env.NODE_ENV': '"production"', 'import.meta.env': JSON.stringify({ DEV: false, PROD: true, MODE: 'production' }), 'import.meta.url': '"http://app.test/"', 'import.meta.hot': 'undefined', ...NO_GLOB },
    alias: {
      '@': renderer,
      '@shared': resolve(root, 'src/shared'),
      '@k2/activity': resolve(root, 'sdk/activity/src/core.ts'),
      '@k2/mail-reader': resolve(root, 'sdk/mail-reader/src/index.ts'),
      '@k2/mpc-client': resolve(root, 'vendor/k2-mpc-base/client/src/index.ts'),
    },
    plugins: [plugin],
  })
  return out.outputFiles.find((f) => f.path.endsWith('.js'))!.text
}

/** The app's stylesheet for the parts drawn here. */
async function appCss(): Promise<string> {
  const compiler = await compile(readFileSync(resolve(renderer, 'globals.css'), 'utf8'), {
    base: renderer,
    loadStylesheet: async (id: string, base: string) => {
      const path = id === 'tailwindcss' ? require.resolve('tailwindcss/index.css') : resolve(base, id)
      return { path, base: dirname(path), content: readFileSync(path, 'utf8') }
    },
  })
  const words = new Set<string>()
  const own: string[] = []
  for (const dir of ['Layout', 'Sidebar', 'DesktopMode', 'TopBar', 'icons', 'ui', 'AgentStatus', 'SetupChecklist', 'common'])
    for (const f of readdirSync(join(renderer, 'components', dir))) {
      const path = join(renderer, 'components', dir, f)
      if (/\.tsx?$/.test(f) && !/test\.tsx?$/.test(f)) for (const w of readFileSync(path, 'utf8').split(/[\s"'`]+/)) words.add(w)
      else if (/\.css$/.test(f)) own.push(readFileSync(path, 'utf8'))
    }
  for (const w of readFileSync(join(renderer, 'lib/tab-strip.ts'), 'utf8').split(/[\s"'`]+/)) words.add(w)
  return [compiler.build([...words]).replace(/@font-face\s*\{[^}]*\}/g, ''), ...own].join('\n')
}

interface Rect { left: number; top: number; right: number; bottom: number }
interface Facts {
  zoom: number
  /** The desktop, in window px. */
  desktop: Rect | null
  /** The strip that holds the buttons, in window px. */
  strip: Rect | null
  /** The sidebar's tile that shows (open, slim, slid out or slid in). */
  tile: Rect | null
  /** The pictures' column, CSS px. */
  rail: number | null
  /** Linux's own squares, window px. */
  squares: Rect | null
  inset: number
  /** The filled (maximised) window, and the shell's own box, window px. */
  filled: Rect | null
  shell: Rect | null
}

const facts = (page: Page): Promise<Facts> =>
  page.evaluate(() => {
    const zoom = (window as unknown as { __k2Zoom?: number }).__k2Zoom ?? 1
    // Window px whichever way the engine reports boxes under the zoom.
    const probe = document.createElement('div')
    probe.style.cssText = 'position:fixed;left:0;top:0;width:100px;height:1px;visibility:hidden'
    document.body.appendChild(probe)
    const k = zoom / (probe.getBoundingClientRect().width / 100)
    probe.remove()
    const box = (sel: string): Rect | null => {
      const el = Array.from(document.querySelectorAll(sel)).find((e) => getComputedStyle(e).display !== 'none' && e.getBoundingClientRect().height > 0)
      if (!el) return null
      const r = el.getBoundingClientRect()
      return { left: r.left * k, top: r.top * k, right: r.right * k, bottom: r.bottom * k }
    }
    const rail = document.querySelector('[data-pictures-rail]')
    return {
      zoom,
      desktop: box('[data-call-tile-area]'),
      strip: box('[data-desktop-sidebar-top]'),
      tile: box('[data-edge-peek-panel] [data-nav-tile], [data-rail-panel] > [data-nav-tile], [data-desktop-shell] > [data-nav-tile], [data-nav-tile]'),
      rail: rail ? rail.getBoundingClientRect().width * k / zoom : null,
      squares: box('[aria-label="Window controls"]'),
      filled: box('[data-filled-window]'),
      shell: box('[data-desktop-shell]'),
      inset: parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--inset-window')) || 0,
    }
  })

/** macOS's buttons: they don't zoom; the cluster (9px in, three 14px
 *  buttons, 9px apart) ends 69px past the window's inset, centred on the
 *  strip. A stand-in box for them, window px. */
function macButtons(f: Facts): Rect {
  const mid = (f.strip!.top + f.strip!.bottom) / 2
  return { left: 0, top: mid - 7, right: 69 + f.inset, bottom: mid + 7 }
}
const overlaps = (a: Rect, b: Rect): boolean => a.left < b.right - 0.5 && b.left < a.right - 0.5 && a.top < b.bottom - 0.5 && b.top < a.bottom - 0.5

const ENGINES: Array<[string, BrowserType]> = [['WebKit', webkit], ['Chromium', chromium]]
const ZOOMS = [0.5, 1, 1.5, 2]

for (const [engine, type] of ENGINES)
  describe(`${engine}: Desktop mode's window buttons stand above the sidebar, on real boxes`, () => {
    let browser: Browser
    let script: string
    let css: string
    beforeAll(async () => {
      browser = await type.launch(type === chromium ? { channel: 'chromium' } : {})
      ;[script, css] = await Promise.all([bundle(), appCss()])
    }, 180_000)
    afterAll(async () => browser?.close())

    interface Opts { style: 'terminal' | 'glass'; os: 'mac' | 'linux' | null; desktop: boolean; tiles?: boolean; collapsed: boolean; hidden?: boolean; zoom: number }
    async function open(o: Opts): Promise<Page> {
      const context = await browser.newContext({ viewport: { width: 1600, height: 1000 } })
      const page = await context.newPage()
      page.on('close', () => void context.close().catch(() => {}))
      const errors: string[] = []
      page.on('pageerror', (e) => errors.push(String(e.stack ?? e).slice(0, 600)))
      await page.route('**/*', (r) => r.fulfill({ status: 200, contentType: 'text/html', body: '<!doctype html><html><body></body></html>' }))
      await page.goto('http://app.test/')
      const palette = o.style === 'terminal' ? 'charcoal' : 'obsidian'
      await page.evaluate(([style, palette]) => {
        for (const [k, v] of Object.entries({ 'k2.style.migrated-0-46-11-glass': '1', 'k2.style.migrated': '1', 'k2.style': style, 'k2.palette': palette, 'k2.palette.dark': palette, 'k2.scheme': 'dark' })) localStorage.setItem(k, v)
      }, [o.style, palette])
      await page.setContent(`<!doctype html><html data-style="${o.style}" data-scheme="dark" data-palette="${palette}"><head><style>html,body,#root{height:100%;margin:0} ${css}</style></head><body><div id="root"></div></body></html>`)
      await page.evaluate(() => {
        const never = (): Promise<never> => new Promise(() => {})
        // The app's answer to "where is the pointer": the test says
        // (`__cursor`, window px; scale 1, the content at the screen's
        // origin). Unset: the call fails.
        const w = window as unknown as { __cursor?: { x: number; y: number } }
        const invoke = (cmd: string): Promise<unknown> => {
          if (cmd === 'plugin:window|cursor_position') return w.__cursor ? Promise.resolve(w.__cursor) : Promise.reject(new Error('no cursor'))
          if (cmd === 'plugin:window|inner_position') return Promise.resolve({ x: 0, y: 0 })
          if (cmd === 'plugin:window|scale_factor') return Promise.resolve(1)
          if (cmd === 'plugin:window|primary_monitor') return Promise.resolve({ name: 'stand-in', scaleFactor: 1, position: { x: 0, y: 0 }, size: { width: 1600, height: 1000 }, workArea: { position: { x: 0, y: 0 }, size: { width: 1600, height: 1000 } } })
          return never()
        }
        // A stand-in for the app's own buttons: the page hears nothing over
        // it (installed before the app, so nothing of the app's sees it).
        for (const type of ['pointermove', 'pointerover', 'pointerenter', 'pointerdown', 'pointerup', 'mousemove', 'mouseover', 'mousedown', 'mouseup', 'click'])
          window.addEventListener(type, (e) => { if (e.target instanceof Element && e.target.closest('[data-native-buttons]')) e.stopImmediatePropagation() }, true)
        Object.assign(window, {
          __TAURI_INTERNALS__: { invoke, transformCallback: () => 0, metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main', windowLabel: 'main' } } },
          fetch: never,
        })
      })
      if (o.os)
        await page.evaluate((os) => {
          const [platform, agent] = os === 'mac' ? ['MacIntel', 'Macintosh; Intel Mac OS X 10_15_7'] : ['Linux x86_64', 'X11; Linux x86_64']
          Object.defineProperty(navigator, 'platform', { value: platform })
          Object.defineProperty(navigator, 'userAgent', { value: `Mozilla/5.0 (${agent})` })
        }, o.os)
      await page.addScriptTag({ content: script })
      await page.evaluate((z) => (window as unknown as { zoomTo: (z: number) => void }).zoomTo(z), o.zoom)
      await page.evaluate((a) => (window as unknown as { mount: (a: unknown) => void }).mount(a), { desktop: o.desktop, tiles: !!o.tiles, collapsed: o.collapsed, style: o.hidden ? 'hidden' : 'pictures' })
      await page.waitForSelector('[data-agent-row-avatar], .dsl-pic, [data-edge-peek-zone]')
      await page.waitForTimeout(200)
      expect(errors).toEqual([])
      return page
    }

    /** Slide the sidebar out (or in, Hidden): a rest at the left edge. */
    async function slideOut(page: Page, f: Facts, hidden: boolean): Promise<void> {
      const y = (f.desktop!.top + f.desktop!.bottom) / 2
      const x = hidden ? 1 : Math.max(2, (f.rail ?? 61) * f.zoom * 0.5)
      await page.mouse.move(800, y)
      await page.mouse.move(x + 20, y, { steps: 3 })
      await page.mouse.move(x, y, { steps: 2 })
      await page.waitForTimeout(40)
      await page.mouse.move(x, y + 1)
      await page.waitForFunction(() => document.querySelector('[data-rail-open], [data-edge-peek-panel][data-shown]'), undefined, { timeout: 5000 })
      await page.waitForTimeout(500)
    }

    for (const style of ['terminal', 'glass'] as const)
      for (const zoom of ZOOMS)
        it(`guard: ${style}, ${zoom * 100}%: the pictures' column is as wide in Desktop mode as out of it; on macOS the tile starts under the buttons in every state, and nothing of the desktop is under them`, async () => {
          const normal = await open({ style, os: 'mac', desktop: false, collapsed: true, zoom })
          const plain = await facts(normal)
          await normal.close()

          const page = await open({ style, os: 'mac', desktop: true, collapsed: true, zoom })
          const slim = await facts(page)
          const what = (state: string, f: Facts): string => `${state}: ${JSON.stringify(f)}`
          expect(slim.rail, what('column', slim)).toBeCloseTo(plain.rail!, 1)
          expect(slim.strip!.bottom - slim.strip!.top, what('strip', slim)).toBeGreaterThan(10)
          const check = (state: string, f: Facts): void => {
            expect(f.tile!.top, what(state, f)).toBeGreaterThanOrEqual(f.strip!.bottom - 0.5)
            expect(overlaps(f.desktop!, macButtons(f)), what(`${state}: desktop under the buttons`, f)).toBe(false)
          }
          check('slim', slim)
          await slideOut(page, slim, false)
          check('slid out', await facts(page))
          await page.evaluate(() => (window as unknown as { collapse: (on: boolean) => void }).collapse(false))
          await page.waitForTimeout(200)
          check('pinned open, a list', await facts(page))
          await page.close()

          const tiles = await open({ style, os: 'mac', desktop: true, tiles: true, collapsed: false, zoom })
          check('pinned open, tiles', await facts(tiles))
          await tiles.close()

          // Hidden: the buttons go with the sidebar (hidden natively while it
          // is away): no strip, the desktop from the window's top.
          const hidden = await open({ style, os: 'mac', desktop: true, collapsed: true, hidden: true, zoom })
          const away = await facts(hidden)
          expect(away.tile, what('hidden, away', away)).toBeNull()
          expect(away.strip, what('hidden, away: no strip', away)).toBeNull()
          expect(Math.abs(away.desktop!.top - away.shell!.top), what('hidden, away: desktop from the top', away)).toBeLessThan(0.6)
          // Slid in: the buttons show in the corner, on its own ground over the
          // desktop; the tile under it; the desktop doesn't move.
          await slideOut(hidden, away, true)
          const slid = await facts(hidden)
          expect(slid.tile!.top, what('hidden, slid in: the tile under the corner', slid)).toBeGreaterThanOrEqual(slid.strip!.bottom - 0.5)
          const b = macButtons(slid)
          // From the frame's own edge (Glass floats the frame `inset` px in) past the green button.
          expect(slid.strip!.left <= slid.shell!.left + 0.5 && slid.strip!.right >= b.right - 0.5 && slid.strip!.bottom >= b.bottom - 0.5, what('hidden, slid in: the corner ground under the buttons', slid)).toBe(true)
          expect(slid.desktop, what('hidden, slid in: the desktop keeps its place', slid)).toEqual(away.desktop)
          await hidden.close()
        })

    for (const style of ['terminal', 'glass'] as const)
      it(`guard: ${style}: Linux's own squares stand in the same corner, the tile under them, nothing of the desktop under them`, async () => {
        for (const collapsed of [true, false]) {
          const page = await open({ style, os: 'linux', desktop: true, collapsed, zoom: 1 })
          const f = await facts(page)
          const what = JSON.stringify(f)
          expect(f.squares, what).not.toBeNull()
          expect(f.tile!.top, what).toBeGreaterThanOrEqual(f.strip!.bottom - 0.5)
          expect(overlaps(f.desktop!, f.squares!), what).toBe(false)
          expect(f.desktop!.left, what).toBeGreaterThanOrEqual(f.squares!.right)
          await page.close()
        }
      })
  
    const fullscreen = async (page: Page, on: boolean): Promise<void> => {
      await page.evaluate((on) => (window as unknown as { fullscreen: (on: boolean) => void }).fullscreen(on), on)
      await page.waitForTimeout(250)
    }

    for (const style of ['terminal', 'glass'] as const)
      for (const zoom of ZOOMS)
        it(`guard: ${style}, ${zoom * 100}%: macOS full screen: the strip goes in every sidebar state; the tile and the desktop take the window's top, and a filled window follows at once; windowed too, every state starts at the top`, async () => {
          const states: Array<[string, Omit<Opts, 'style' | 'zoom'>]> = [
            ['open', { os: 'mac', desktop: true, collapsed: false }],
            ['pictures', { os: 'mac', desktop: true, collapsed: true }],
            ['hidden', { os: 'mac', desktop: true, collapsed: true, hidden: true }],
          ]
          for (const [state, o] of states) {
            const page = await open({ ...o, style, zoom })
            const win = await facts(page)
            const what = (s: string, f: Facts): string => `${state} ${s}: ${JSON.stringify(f)}`
            // A filled window starts at the desktop's top.
            expect(Math.abs(win.filled!.top - win.desktop!.top), what('windowed', win)).toBeLessThan(0.6)
            // Every state starts at the window's top (Hidden: the buttons go with the sidebar).
            expect(Math.abs(win.desktop!.top - win.shell!.top), what('windowed', win)).toBeLessThan(0.6)
            await fullscreen(page, true)
            const full = await facts(page)
            expect(full.strip, what('full screen: no strip', full)).toBeNull()
            expect(Math.abs(full.desktop!.top - full.shell!.top), what('full screen: desktop at the top', full)).toBeLessThan(0.6)
            expect(Math.abs(full.filled!.top - full.desktop!.top), what('full screen: filled window follows', full)).toBeLessThan(0.6)
            expect(Math.abs(full.filled!.bottom - full.desktop!.bottom), what('full screen: filled window follows', full)).toBeLessThan(0.6)
            if (state !== 'hidden') expect(Math.abs(full.tile!.top - full.shell!.top), what('full screen: tile at the top', full)).toBeLessThan(0.6)
            else {
              await slideOut(page, full, true)
              const slid = await facts(page)
              expect(Math.abs(slid.tile!.top - slid.shell!.top), what('full screen: tile slid in at the top', slid)).toBeLessThan(0.6)
            }
            if (state === 'pictures') expect(full.desktop!.left, what('full screen: desktop beside the column', full)).toBeLessThanOrEqual(win.desktop!.left + 0.5)
            await fullscreen(page, false)
            const back = await facts(page)
            expect(Math.abs(back.desktop!.top - win.desktop!.top), what('back', back)).toBeLessThan(0.6)
            expect(Math.abs(back.filled!.top - back.desktop!.top), what('back: filled window follows', back)).toBeLessThan(0.6)
            await page.close()
          }
        })
  
    // The corner above the slid-in sidebar belongs to it. Over the native
    // buttons the page hears nothing (a stand-in swallows the page's pointer
    // events there, as the app's own buttons do); before it closes, the
    // sidebar asks where the pointer really is (`__cursor`).
    for (const style of ['terminal', 'glass'] as const)
      for (const zoom of ZOOMS)
        it(`guard: ${style}, ${zoom * 100}%: Hidden, slid in: a one-frame jump onto the buttons, the strip's right side, a press and a drag on the strip keep it open; from the buttons onto the page or out of the window, it closes`, async () => {
          const page = await open({ style, os: 'mac', desktop: true, collapsed: true, hidden: true, zoom })
          const away = await facts(page)
          await slideOut(page, away, true)
          const slid = await facts(page)
          const b = macButtons(slid)
          const what = (s: string): string => `${s}: ${JSON.stringify(slid)}`
          await page.evaluate((r) => {
            const el = document.createElement('div')
            el.setAttribute('data-native-buttons', '')
            Object.assign(el.style, { position: 'fixed', left: `${r.left}px`, top: `${r.top}px`, width: `${r.right - r.left}px`, height: `${r.bottom - r.top}px`, zIndex: '2147483647' })
            document.body.appendChild(el)
          }, b)
          const to = async (x: number, y: number, steps = 1): Promise<void> => {
            await page.evaluate((p) => { (window as unknown as { __cursor: unknown }).__cursor = p }, { x, y })
            await page.mouse.move(x, y, { steps })
          }
          const shown = async (): Promise<boolean> => !!(await page.$('[data-edge-peek-panel][data-shown]'))
          const inPanel = { x: slid.tile!.left + (slid.tile!.right - slid.tile!.left) / 2, y: (slid.tile!.top + slid.tile!.bottom) / 2 }
          const green = { x: b.right - 7, y: (b.top + b.bottom) / 2 }
          const stripRight = { x: slid.strip!.right - 6, y: (slid.strip!.top + slid.strip!.bottom) / 2 }
          const reopen = async (): Promise<void> => {
            if (!(await shown())) await slideOut(page, away, true)
            await to(inPanel.x, inPanel.y, 3)
            await page.waitForTimeout(100)
          }

          // A one-frame jump from inside it onto the green button.
          await to(inPanel.x, inPanel.y, 3)
          await to(green.x, green.y)
          await page.waitForTimeout(900)
          expect(await shown(), what('a jump onto the buttons')).toBe(true)
          // From the buttons onto the page: it closes.
          await to(900, inPanel.y)
          await page.waitForTimeout(900)
          expect(await shown(), what('from the buttons onto the page')).toBe(false)

          // The strip's right side, past the buttons.
          await reopen()
          await to(stripRight.x, stripRight.y, 3)
          await page.waitForTimeout(900)
          expect(await shown(), what('the strip\'s right side')).toBe(true)
          // A press and a drag on the strip (the window would move with it).
          await page.mouse.down()
          await to(stripRight.x - 30, stripRight.y, 3)
          await page.mouse.up()
          await page.waitForTimeout(900)
          expect(await shown(), what('a press and a drag on the strip')).toBe(true)

          // From the buttons out of the window (the page hears nothing): it closes.
          await to(green.x, green.y)
          await page.waitForTimeout(500)
          expect(await shown(), what('on the buttons again')).toBe(true)
          await page.evaluate(() => { (window as unknown as { __cursor: unknown }).__cursor = { x: -40, y: -30 } })
          await page.waitForTimeout(900)
          expect(await shown(), what('out of the window')).toBe(false)
          await page.close()
        })
  })
