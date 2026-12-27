// The hidden sidebar's way back without the bars' » (EdgePeek.tsx), on REAL
// boxes in a real engine: the live Layout with the app's own sidebars in it
// (the Server view's list and tiles, Home's, and Desktop mode), their
// stylesheets and tokens, the bar's own left cluster, with a mouse attached.
// Run in full Chromium (edge-handle.chromium.wktest.ts) and in WebKit
// (edge-handle.wktest.ts), as the desktop app and as the web build (no
// native menu, no window of the app's own).
//
// - The bar has no "Show sidebar" », and nothing in it moves when the
//   sidebar is hidden or pinned open.
// - The keyboard reaches the edge's handle, "Show sidebar", after the bar
//   and before the page; it is drawn while focused and hidden otherwise,
//   and takes no pointer. Enter opens the sidebar with focus on its », a
//   second Enter pins it open; Esc gives focus back to the handle.
// - The mouse: resting at the edge opens it, and its » pins it open.
// - Its focus ring takes the look's shape (a pill in Glass, cut corners in
//   Terminal), whole and 3:1 on the page.
// - Where no input can hover (a touch-only device, Chromium only): the bar's »
//   is there, and the handle is drawn at rest.

import { readFileSync, readdirSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, join, resolve } from 'node:path'
import { build, type Plugin } from 'esbuild'
import { chromium, webkit, type Browser, type Page } from 'playwright'
import { PNG } from 'pngjs'
import { compile } from 'tailwindcss'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'
import { NO_GLOB } from './page-defines'

const require = createRequire(import.meta.url)
const renderer = resolve(__dirname, '../..')
const root = resolve(renderer, '../..')

/** Only what is beside the sidebar is held still; the bar is its real left cluster. */
const STUBS: Record<string, string> = {
  '../TopBar/TopBar': `import { createElement as h } from 'react'; import { TopBarLeftCluster } from '@/components/TopBar/TopBar?real'; import { usePageViewStore } from '@/stores/page-view'; export default function TopBar() { const onHome = usePageViewStore((s) => s.page === 'home'); return h('header', { 'data-top-bar': '', style: { height: '38px', flex: 'none', display: 'flex', alignItems: 'center' } }, h(TopBarLeftCluster, { onHome })) }`,
  './AnimatedDrawer': `export default () => null`,
  '@/components/Voice/CallPlace': `export const RoomCallBand = () => null`,
}
const plugin: Plugin = {
  name: 'edge-handle-page',
  setup(b) {
    b.onResolve({ filter: /.*/ }, (a) => (a.path in STUBS && /components\/Layout\/Layout\.tsx$/.test(a.importer) ? { path: a.path, namespace: 'stub' } : undefined))
    b.onLoad({ filter: /.*/, namespace: 'stub' }, (a) => ({ contents: STUBS[a.path], loader: 'js', resolveDir: __dirname }))
    b.onResolve({ filter: /\?real$/ }, (a) => b.resolve(a.path.replace(/\?real$/, ''), { resolveDir: a.resolveDir, kind: a.kind }))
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
  import { createElement as h } from 'react'
  import { createRoot } from 'react-dom/client'
  import Layout from '@/components/Layout/Layout'
  import Sidebar from '@/components/Sidebar/Sidebar'
  import HomeSidebar from '@/components/Home/HomeSidebar'
  import { useProjectsStore } from '@/stores/projects'
  import { useHomesStore } from '@/stores/homes'
  import { useConnectHostStore } from '@/stores/connect-host'
  import { useSidebarStore } from '@/stores/sidebar'
  import { usePageViewStore } from '@/stores/page-view'
  import { useCollapsedStyleStore } from '@/components/Layout/collapsed-style'
  window.pinned = () => !useSidebarStore.getState().isCollapsed
  window.collapse = (on) => useSidebarStore.setState({ isCollapsed: on })
  window.mountHidden = ({ view, tiles, desktop, style }) => {
    const projects = Array.from({ length: 6 }, (_, i) => ({
      id: 'p' + i, name: 'agent ' + i, handle: 'agent-' + i, path: '/w/a' + i, color: 'var(--color-accent)', tabOrder: i, worktreeMode: 0, iconUrl: null, focusGroupId: null,
      pinned: i < 2 ? 1 : 0, manuallyActive: 0, heartbeatEnabled: 0, agentMode: 'agent',
      workspaces: [{ id: 'w' + i, projectId: 'p' + i, type: 'branch', name: 'main', tabOrder: 0, navVisible: 1 }],
    }))
    useProjectsStore.setState({ projects, activeProjectId: 'p1', activeWorkspaceId: 'w1' })
    useConnectHostStore.setState({ connectionStatus: 'connected' })
    useHomesStore.setState({ homes: [{ id: 'g', name: 'Studio', icon: null, rows: projects.map((p, i) => ({ address: p.handle + '::local', workspaceId: p.id, label: p.name, ...(i < 2 ? { pinOrder: 'a' + i } : {}) })) }], selectedId: 'g' })
    usePageViewStore.getState().setPage(view === 'home' ? 'home' : 'agents')
    useSidebarStore.setState({ isCollapsed: true, width: 260, widthChosen: true })
    useCollapsedStyleStore.setState({ style })
    createRoot(document.getElementById('root')).render(
      h(Layout, {
        sidebar: view === 'home' ? h(HomeSidebar, { tiles }) : h(Sidebar),
        sidebarTiles: view !== 'home', tilesChosen: tiles, homeTiles: view === 'home' && tiles, isWorkspaceRoom: true, desktopMode: desktop,
      }, h('div', { 'data-room': '', style: { height: '100%' } }, h('button', { type: 'button', 'data-room-button': '' }, 'In the room'))),
    )
  }
`

async function bundle(web: boolean): Promise<string> {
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
    define: { 'process.env.NODE_ENV': '"production"', 'import.meta.env': JSON.stringify({ DEV: false, PROD: true, MODE: 'production', VITE_WEB: web }), 'import.meta.url': '"http://app.test/"', 'import.meta.hot': 'undefined', ...NO_GLOB },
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

/** The app's stylesheet for the parts drawn here: every class word in their
 *  sources, as Tailwind's own scan would find them, and their own sheets. */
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
  for (const dir of ['Layout', 'Sidebar', 'Home', 'Home/groups', 'DesktopMode', 'TopBar', 'icons', 'ui', 'AgentStatus', 'SetupChecklist', 'common'])
    for (const f of readdirSync(join(renderer, 'components', dir))) {
      const path = join(renderer, 'components', dir, f)
      if (/\.tsx?$/.test(f) && !/test\.tsx?$/.test(f)) for (const w of readFileSync(path, 'utf8').split(/[\s"'`]+/)) words.add(w)
      else if (/\.css$/.test(f)) own.push(readFileSync(path, 'utf8'))
    }
  return [compiler.build([...words]).replace(/@font-face\s*\{[^}]*\}/g, ''), ...own].join('\n')
}

export const VIEWS = [
  { key: 'Home', view: 'home', tiles: false, desktop: false },
  { key: 'the Server view, list', view: 'server', tiles: false, desktop: false },
  { key: 'the Server view, tiles', view: 'server', tiles: true, desktop: false },
  { key: 'Desktop mode', view: 'server', tiles: true, desktop: true },
] as const
export type View = (typeof VIEWS)[number]

export interface Opened {
  page: Page
  errors: string[]
}

/** A page with the live Layout, the sidebar collapsed and hidden. */
export async function openHidden(
  browser: Browser,
  scripts: { app: string; web: string },
  css: string,
  v: View,
  o: { web?: boolean; style?: 'terminal' | 'glass'; light?: boolean; touch?: boolean; width?: number; pictures?: boolean } = {},
): Promise<Opened> {
  const context = await browser.newContext({
    viewport: { width: o.width ?? 1200, height: 800 },
    deviceScaleFactor: 2,
    ...(o.touch ? { isMobile: true, hasTouch: true } : {}),
  })
  const page = await context.newPage()
  page.on('close', () => void context.close().catch(() => {}))
  const errors: string[] = []
  page.on('pageerror', (e) => errors.push(String(e.stack ?? e).slice(0, 600)))
  await page.route('**/*', (r) => r.fulfill({ status: 200, contentType: 'text/html', body: '<!doctype html><html><body></body></html>' }))
  await page.goto('http://app.test/')
  const style = o.style ?? 'terminal'
  const scheme = o.light ? 'light' : 'dark'
  const palette = { terminal: { dark: 'charcoal', light: 'paper' }, glass: { dark: 'obsidian', light: 'veil' } }[style][scheme]
  await page.evaluate(([style, palette, scheme]) => {
    for (const [k, v] of Object.entries({ 'k2.style.migrated-0-46-11-glass': '1', 'k2.style.migrated': '1', 'k2.style': style, 'k2.palette': palette, [`k2.palette.${scheme}`]: palette, 'k2.scheme': scheme })) localStorage.setItem(k, v)
  }, [style, palette, scheme])
  await page.setContent(`<!doctype html><html data-style="${style}" data-scheme="${scheme}" data-palette="${palette}"><head><style>html,body,#root{height:100%;margin:0} ${css}</style></head><body><div id="root"></div></body></html>`)
  await page.evaluate((web) => {
    const never = (): Promise<never> => new Promise(() => {})
    // The desktop app has its own window; the web build has none.
    if (!web) Object.assign(window, { __TAURI_INTERNALS__: { invoke: never, transformCallback: () => 0, metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main', windowLabel: 'main' } } } })
    Object.assign(window, { fetch: never })
  }, !!o.web)
  await page.addScriptTag({ content: o.web ? scripts.web : scripts.app })
  await page.evaluate((a) => (window as unknown as { mountHidden: (a: unknown) => void }).mountHidden(a), { view: v.view, tiles: v.tiles, desktop: v.desktop, style: o.pictures ? 'pictures' : 'hidden' })
  await page.waitForSelector('[data-edge-peek-handle]', { state: 'attached' })
  await page.waitForTimeout(200)
  return { page, errors }
}

export async function assets(): Promise<{ scripts: { app: string; web: string }; css: string }> {
  const [app, web, css] = await Promise.all([bundle(false), bundle(true), appCss()])
  return { scripts: { app, web }, css }
}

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

/** How many elements match (a number, so a failure prints small). */
const count = (page: Page, sel: string): Promise<number> => page.evaluate((s) => document.querySelectorAll(s).length, sel)

/** The handle's box, and whether it has the focus. */
const handleNow = (page: Page): Promise<{ w: number; h: number; focused: boolean; hit: string | null }> =>
  page.evaluate(() => {
    const el = document.querySelector<HTMLElement>('[data-edge-peek-handle]')!
    const r = el.getBoundingClientRect()
    const at = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2)
    return { w: r.width, h: r.height, focused: document.activeElement === el, hit: at?.hasAttribute('data-edge-peek-handle') ? 'handle' : at?.getAttribute('data-edge-peek-zone') !== null ? 'zone' : at?.tagName ?? null }
  })

/** Where focus is: the handle, the », the room, the bar, or something else. */
const focusIs = (page: Page): Promise<string> =>
  page.evaluate(() => {
    const a = document.activeElement
    if (!a || a === document.body) return 'body'
    if (a.hasAttribute('data-edge-peek-handle')) return 'handle'
    if (a.closest('[data-edge-peek-box]') && a.hasAttribute('data-nav-collapse')) return 'pin'
    if (a.closest('[data-edge-peek-box]')) return 'in-sidebar'
    if (a.closest('[data-call-tile-area]')) return 'room'
    if (a.closest('[data-top-bar], [data-desktop-bar]')) return 'bar'
    return a.tagName
  })

/** The bar's items' left edges (the top bar, or Desktop mode's bottom bar). */
const barPlaces = (page: Page): Promise<number[]> =>
  page.evaluate(() => {
    const cluster = document.querySelector('[data-top-bar], [data-desktop-bar]')?.querySelector('div[class*="[&>*]:shrink-0"]')
    return cluster ? Array.from(cluster.children).map((c) => Math.round(c.getBoundingClientRect().left * 100) / 100) : []
  })

export function edgeHandleSuite(engine: 'chromium' | 'webkit'): void {
  // WebKit's Tab skips buttons unless the system asks otherwise (macOS's
  // keyboard navigation); Option-Tab reaches every control, as there.
  const TAB = engine === 'webkit' ? 'Alt+Tab' : 'Tab'
  describe(`the hidden sidebar without the bars' » (${engine})`, () => {
    let browser: Browser
    let a: Awaited<ReturnType<typeof assets>>
    beforeAll(async () => {
      const exe = process.env.CHROMIUM_PATH
      browser = engine === 'chromium' ? await chromium.launch({ chromiumSandbox: true, ...(exe ? { executablePath: exe } : { channel: 'chromium' }) }) : await webkit.launch()
      a = await assets()
    }, 240_000)
    afterAll(async () => browser?.close())

    for (const v of VIEWS)
      for (const web of [false, true])
        it(`guard: ${v.key}${web ? ', the web build' : ''}: no » in the bar and nothing in it moves; Tab reaches the handle before the page, drawn only while focused; Enter opens with focus on », Enter pins; Esc gives focus back`, async () => {
          const { page, errors } = await openHidden(browser, a.scripts, a.css, v, { web })
          expect(errors).toEqual([])
          expect(await count(page, '[data-show-sidebar]'), 'no » in the bar').toBe(0)
          const hiddenPlaces = await barPlaces(page)
          expect(hiddenPlaces.length).toBeGreaterThan(1)

          // At rest: hidden, takes no pointer.
          const rest = await handleNow(page)
          expect([rest.w, rest.h], JSON.stringify(rest)).toEqual([1, 1])
          // The keyboard: after the bar, before the page.
          const seen: string[] = []
          for (let i = 0; i < 80 && (await focusIs(page)) !== 'handle'; i++) {
            await page.keyboard.press(TAB)
            seen.push(await focusIs(page))
          }
          expect(seen[seen.length - 1], seen.join(' ')).toBe('handle')
          expect(seen, 'nothing in the page before it').not.toContain('room')
          if (!v.desktop) expect(seen, 'the bar comes first').toContain('bar')
          const focused = await handleNow(page)
          expect([focused.w, focused.h], JSON.stringify(focused)).toEqual([20, 56])
          expect(focused.hit, 'drawn, it still takes no pointer').not.toBe('handle')

          await page.keyboard.press('Enter')
          await page.waitForSelector('[data-edge-peek-panel][data-shown]')
          expect(await focusIs(page)).toBe('pin')
          // Esc: closed, focus back on the handle (drawn again).
          await page.keyboard.press('Escape')
          await page.waitForFunction(() => !document.querySelector('[data-edge-peek-panel][data-shown]'))
          expect(await focusIs(page)).toBe('handle')
          await page.waitForFunction(() => !document.querySelector('[data-edge-peek-box]'))
          expect((await handleNow(page)).w).toBe(20)
          // Enter again, then Enter on »: pinned open.
          await page.keyboard.press('Enter')
          await page.waitForSelector('[data-edge-peek-panel][data-shown]')
          expect(await focusIs(page)).toBe('pin')
          await page.keyboard.press('Enter')
          await page.waitForFunction(() => (window as unknown as { pinned: () => boolean }).pinned())
          // Out already, the open sidebar takes its place when it is at rest.
          await page.waitForFunction(() => !document.querySelector('[data-edge-peek]'))
          expect(await count(page, '[data-edge-peek-handle]')).toBe(0)
          expect(await barPlaces(page), 'the bar keeps its places pinned open').toEqual(hiddenPlaces)
          expect(errors).toEqual([])
          await page.close()
        })

    for (const v of VIEWS)
      it(`guard: ${v.key}: with the mouse, resting at the edge opens it, its » pins it open; the handle stays hidden`, async () => {
        const { page, errors } = await openHidden(browser, a.scripts, a.css, v)
        const y = 400
        await page.mouse.move(600, y)
        await page.mouse.move(4, y, { steps: 4 })
        await page.waitForTimeout(40)
        await page.mouse.move(4, y + 1)
        await page.waitForSelector('[data-edge-peek-panel][data-shown]')
        expect((await handleNow(page)).w).toBe(1)
        await page.click('[data-edge-peek-box] [data-nav-collapse]')
        await page.waitForFunction(() => (window as unknown as { pinned: () => boolean }).pinned())
        expect(errors).toEqual([])
        await page.close()
      })

    it('guard: a window under 640px follows the same rules (hidden even as pictures): Tab, Enter, Enter', async () => {
      const { page, errors } = await openHidden(browser, a.scripts, a.css, VIEWS[1], { width: 600, pictures: true })
      expect(await count(page, '[data-pictures-rail]'), 'pictures chosen, too narrow for the rail').toBe(0)
      expect(await count(page, '[data-show-sidebar]')).toBe(0)
      for (let i = 0; i < 80 && (await focusIs(page)) !== 'handle'; i++) await page.keyboard.press(TAB)
      expect(await focusIs(page)).toBe('handle')
      await page.keyboard.press('Enter')
      await page.waitForSelector('[data-edge-peek-panel][data-shown]')
      expect(await focusIs(page)).toBe('pin')
      await page.keyboard.press('Enter')
      await page.waitForFunction(() => (window as unknown as { pinned: () => boolean }).pinned())
      expect(errors).toEqual([])
      await page.close()
    })

    for (const look of [
      { key: 'glass dark', style: 'glass', light: false },
      { key: 'glass light', style: 'glass', light: true },
      { key: 'terminal dark', style: 'terminal', light: false },
      { key: 'terminal light', style: 'terminal', light: true },
    ] as const)
      it(`guard: ${look.key}: the focused handle's ring takes the look's shape (a pill in Glass, cut corners in Terminal), whole, and 3:1 on the page`, async () => {
        const { page, errors } = await openHidden(browser, a.scripts, a.css, VIEWS[1], { style: look.style, light: look.light })
        for (let i = 0; i < 80 && (await focusIs(page)) !== 'handle'; i++) await page.keyboard.press(TAB)
        expect(await focusIs(page)).toBe('handle')
        await page.waitForTimeout(100)
        const ring = await page.evaluate(() => {
          const el = document.querySelector<HTMLElement>('[data-edge-peek-handle]')!
          const cs = getComputedStyle(el)
          const after = getComputedStyle(el, '::after')
          const r = el.getBoundingClientRect()
          const paint = document.createElement('canvas').getContext('2d')!
          paint.fillStyle = cs.outlineStyle !== 'none' ? cs.outlineColor : after.backgroundColor
          paint.fillRect(0, 0, 1, 1)
          return { outline: cs.outlineStyle, offset: parseFloat(cs.outlineOffset), width: parseFloat(cs.outlineWidth), radius: parseFloat(cs.borderTopLeftRadius), after: after.content, afterInset: after.inset, afterClip: after.clipPath, left: r.left, top: r.top, w: r.width, h: r.height, color: Array.from(paint.getImageData(0, 0, 1, 1).data.slice(0, 3)) }
        })
        const say = JSON.stringify(ring)
        let reach: number
        if (look.style === 'glass') {
          expect(ring.outline, say).toBe('solid')
          // A pill: the radius is at least half the 20px width.
          expect(ring.radius, say).toBeGreaterThanOrEqual(10)
          reach = ring.offset + ring.width
        } else {
          expect(ring.outline, say).toBe('none')
          expect(ring.after, say).toBe('""')
          expect(ring.afterClip, say).toContain('polygon')
          reach = -parseFloat(ring.afterInset)
        }
        expect(ring.left - reach, `whole on the left: ${say}`).toBeGreaterThanOrEqual(0)
        // 3:1: the ring as painted against the page beside it.
        const png = PNG.sync.read(await page.screenshot())
        const k = png.width / 1200
        const px = (x: number, y: number): number[] => {
          const i = (Math.floor(y * k) * png.width + Math.floor(x * k)) * 4
          return [png.data[i], png.data[i + 1], png.data[i + 2]]
        }
        const band = look.style === 'glass' ? ring.top - ring.offset - ring.width / 2 : ring.top
        const painted = px(ring.left + ring.w / 2, band)
        const ground = px(ring.left + ring.w + 12, ring.top + ring.h / 2)
        const ratio = contrast(painted, ground)
        console.log(`HANDLE RING ${JSON.stringify({ engine, look: look.key, painted, ground, ratio, reach })}`)
        expect(ratio, `${say} painted ${painted} ground ${ground}`).toBeGreaterThanOrEqual(3)
        expect(errors).toEqual([])
        await page.close()
      })

    if (engine === 'chromium')
      it('guard: touch only (no input can hover): the bar has its », which pins the sidebar open, and the handle is drawn at rest', async () => {
        const { page, errors } = await openHidden(browser, a.scripts, a.css, VIEWS[1], { touch: true })
        expect(await page.evaluate(() => matchMedia('(any-hover: none)').matches)).toBe(true)
        const rest = await handleNow(page)
        expect([rest.w, rest.h]).toEqual([20, 56])
        await page.tap('[data-show-sidebar]')
        await page.waitForFunction(() => (window as unknown as { pinned: () => boolean }).pinned())
        expect(errors).toEqual([])
        await page.close()
      })
  })
}
