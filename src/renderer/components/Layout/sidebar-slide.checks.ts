// Closing and opening the sidebar on REAL boxes, in a real engine: the live
// Layout with the app's own sidebars (Home's, the Server view's list and
// tiles, Desktop mode), both collapsed styles, and a room that is costly to
// lay out beside it: a long Thread (text that wraps to the room's width), a
// terminal (a grid that redraws itself to its width, as a terminal's fit
// does) and a Browser page's stand-in (placed again on every
// `k2:desktop-window-moved`). Every frame is timed, and every width the
// room takes is written down with its time.
//
// Run in full Chromium (sidebar-slide.chromium.wktest.ts) and in WebKit
// (sidebar-slide.wktest.ts):
// - « (and the store's collapse) slides the sidebar away in both styles: it
//   is still drawn and moving after the press, and the room takes its new
//   width once, at the start. Opening slides it out first and the room gives
//   way once, at the end, so the terminal redraws once.
// - Pressed again half way, it turns round from where it is.
// - Closed under a resting pointer, it doesn't come back out until the
//   pointer has left and come back.
// - With Reduce Motion, at once.
// - Over a live Browser page (peek-keys.ts): slid out under a resting
//   pointer it takes no keys; pressed in, K5's page takes the window's keys.

import { readFileSync, readdirSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, join, resolve } from 'node:path'
import { build, type Plugin } from 'esbuild'
import { chromium, webkit, type Browser, type Page } from 'playwright'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'
import { compile } from 'tailwindcss'
import { NO_GLOB } from './page-defines'

const require = createRequire(import.meta.url)
const renderer = resolve(__dirname, '../..')
const root = resolve(renderer, '../..')

const STUBS: Record<string, string> = {
  '../TopBar/TopBar': `import { createElement as h } from 'react'; export default () => h('header', { 'data-top-bar': '', style: { height: '38px', flex: 'none' } })`,
  './AnimatedDrawer': `export default () => null`,
  '@/components/Voice/CallPlace': `export const RoomCallBand = () => null`,
}
const plugin: Plugin = {
  name: 'sidebar-slide-page',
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
  import Layout from '@/components/Layout/Layout'
  import Sidebar from '@/components/Sidebar/Sidebar'
  import HomeSidebar from '@/components/Home/HomeSidebar'
  import { useProjectsStore } from '@/stores/projects'
  import { useHomesStore } from '@/stores/homes'
  import { useConnectHostStore } from '@/stores/connect-host'
  import { useSidebarStore } from '@/stores/sidebar'
  import { usePageViewStore } from '@/stores/page-view'
  import { useCollapsedStyleStore } from '@/components/Layout/collapsed-style'
  window.sidebar = { collapse: () => useSidebarStore.getState().collapse(), expand: () => useSidebarStore.getState().expand(), toggle: () => useSidebarStore.getState().toggle(), collapsed: () => useSidebarStore.getState().isCollapsed }
  window.log = { widths: [], placed: [], grids: 0 }
  const WORDS = 'the agent read the plan and wrote back that the second step needs a key from the vault before it can go on with the rest of the work '.split(' ')
  const text = (i) => Array.from({ length: 60 }, (_, j) => WORDS[(i * 7 + j) % WORDS.length]).join(' ')
  // A terminal: as many columns as fit, redrawn whenever its width changes.
  function Terminal() {
    const ref = useRef(null)
    const [cols, setCols] = useState(80)
    useEffect(() => {
      const ro = new ResizeObserver(() => { const w = ref.current.clientWidth; window.log.grids++; setCols(Math.max(10, Math.floor(w / 8))) })
      ro.observe(ref.current)
      return () => ro.disconnect()
    }, [])
    return h('div', { ref, 'data-terminal': '', style: { height: '240px', overflow: 'hidden', font: '13px monospace', whiteSpace: 'pre', background: 'var(--color-bg)' } },
      Array.from({ length: 40 }, (_, r) => h('div', { key: r }, ('$ ' + text(r)).slice(0, cols))))
  }
  // A Browser page's stand-in: placed again (measured) when told it moved.
  function BrowserPage() {
    const ref = useRef(null)
    useEffect(() => {
      const place = () => { const r = ref.current.getBoundingClientRect(); window.log.placed.push([performance.now(), Math.round(r.left), Math.round(r.width)]) }
      window.addEventListener('k2:desktop-window-moved', place)
      return () => window.removeEventListener('k2:desktop-window-moved', place)
    }, [])
    return h('div', { ref, 'data-browser-page': '', style: { height: '120px', background: 'var(--color-bg-elevated)' } })
  }
  function Room() {
    const ref = useRef(null)
    useEffect(() => {
      const ro = new ResizeObserver(() => window.log.widths.push([performance.now(), Math.round(ref.current.getBoundingClientRect().width)]))
      ro.observe(ref.current)
      return () => ro.disconnect()
    }, [])
    return h('div', { ref, 'data-room': '', style: { height: '100%', display: 'flex', flexDirection: 'column', overflow: 'hidden' } },
      h(BrowserPage),
      h(Terminal),
      h('div', { 'data-thread': '', style: { flex: '1', overflow: 'auto', padding: '12px', font: '14px/1.5 system-ui' } },
        Array.from({ length: window.paragraphs ?? 400 }, (_, i) => h('p', { key: i, style: { margin: '0 0 8px' } }, text(i)))))
  }
  window.mountSlide = ({ view, tiles, desktop, style, collapsed, paragraphs }) => {
    window.paragraphs = paragraphs
    const projects = Array.from({ length: 8 }, (_, i) => ({
      id: 'p' + i, name: 'agent ' + i, handle: 'agent-' + i, path: '/w/a' + i, color: 'var(--color-accent)', tabOrder: i, worktreeMode: 0, iconUrl: null, focusGroupId: null,
      pinned: i < 2 ? 1 : 0, manuallyActive: 0, heartbeatEnabled: 0, agentMode: 'agent',
      workspaces: [{ id: 'w' + i, projectId: 'p' + i, type: 'branch', name: 'main', tabOrder: 0, navVisible: 1 }],
    }))
    useProjectsStore.setState({ projects, activeProjectId: 'p1', activeWorkspaceId: 'w1' })
    useConnectHostStore.setState({ connectionStatus: 'connected' })
    useHomesStore.setState({ homes: [{ id: 'g', name: 'Studio', icon: null, rows: projects.map((p, i) => ({ address: p.handle + '::local', workspaceId: p.id, label: p.name, ...(i < 2 ? { pinOrder: 'a' + i } : {}) })) }], selectedId: 'g' })
    usePageViewStore.getState().setPage(view === 'home' ? 'home' : 'agents')
    useSidebarStore.setState({ isCollapsed: collapsed, width: 260, widthChosen: true })
    useCollapsedStyleStore.setState({ style })
    createRoot(document.getElementById('root')).render(
      h(Layout, {
        sidebar: view === 'home' ? h(HomeSidebar, { tiles }) : h(Sidebar),
        sidebarTiles: view !== 'home', tilesChosen: tiles, homeTiles: view === 'home' && tiles, isWorkspaceRoom: true, desktopMode: desktop,
      }, h(Room)),
    )
  }
`

export async function slideAssets(): Promise<{ script: string; css: string }> {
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
  const css = [compiler.build([...words]).replace(/@font-face\s*\{[^}]*\}/g, ''), ...own].join('\n')
  return { script: out.outputFiles.find((f) => f.path.endsWith('.js'))!.text, css }
}

export const SLIDE_VIEWS = [
  { key: 'Home', view: 'home', tiles: false, desktop: false },
  { key: 'the Server view, list', view: 'server', tiles: false, desktop: false },
  { key: 'the Server view, tiles', view: 'server', tiles: true, desktop: false },
  { key: 'Desktop mode', view: 'server', tiles: true, desktop: true },
] as const
export type SlideView = (typeof SLIDE_VIEWS)[number]
export type CollapsedStyleName = 'hidden' | 'pictures'

export async function openSlide(
  browser: Browser,
  a: { script: string; css: string },
  v: SlideView,
  o: { style: CollapsedStyleName; collapsed: boolean; look?: 'terminal' | 'glass'; light?: boolean; reduced?: boolean; paragraphs?: number },
): Promise<{ page: Page; errors: string[] }> {
  const context = await browser.newContext({ viewport: { width: 1200, height: 800 }, reducedMotion: o.reduced ? 'reduce' : 'no-preference' })
  const page = await context.newPage()
  page.on('close', () => void context.close().catch(() => {}))
  const errors: string[] = []
  page.on('pageerror', (e) => errors.push(String(e.stack ?? e).slice(0, 600)))
  await page.route('**/*', (r) => r.fulfill({ status: 200, contentType: 'text/html', body: '<!doctype html><html><body></body></html>' }))
  await page.goto('http://app.test/')
  const look = o.look ?? 'glass'
  const scheme = o.light ? 'light' : 'dark'
  const palette = { terminal: { dark: 'charcoal', light: 'paper' }, glass: { dark: 'obsidian', light: 'veil' } }[look][scheme]
  await page.evaluate(([style, palette, scheme]) => {
    for (const [k, v] of Object.entries({ 'k2.style.migrated-0-46-11-glass': '1', 'k2.style.migrated': '1', 'k2.style': style, 'k2.palette': palette, [`k2.palette.${scheme}`]: palette, 'k2.scheme': scheme })) localStorage.setItem(k, v)
  }, [look, palette, scheme])
  await page.setContent(`<!doctype html><html data-style="${look}" data-scheme="${scheme}" data-palette="${palette}"><head><style>html,body,#root{height:100%;margin:0} ${a.css}</style></head><body><div id="root"></div></body></html>`)
  await page.evaluate(() => {
    const never = (): Promise<never> => new Promise(() => {})
    // Every native command asked for is written down (it never answers).
    const asked: string[] = []
    const invoke = (cmd: string): Promise<never> => {
      asked.push(cmd)
      return never()
    }
    Object.assign(window, { asked, __TAURI_INTERNALS__: { invoke, transformCallback: () => 0, metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main', windowLabel: 'main' } } }, fetch: never })
  })
  await page.addScriptTag({ content: a.script })
  await page.evaluate((m) => (window as unknown as { mountSlide: (m: unknown) => void }).mountSlide(m), { view: v.view, tiles: v.tiles, desktop: v.desktop, style: o.style, collapsed: o.collapsed, paragraphs: o.paragraphs ?? 400 })
  await page.waitForSelector('[data-thread]')
  await page.waitForTimeout(400)
  return { page, errors }
}

/** What a motion did, frame by frame. */
export interface Recording {
  /** Every frame's length (ms). */
  frames: number[]
  /** The room's width at each change, ms from the press. */
  widths: Array<[number, number]>
  /** The sidebar's right edge as drawn on each frame (its panel or rail, or
   *  the pinned tile), ms from the press; null: none drawn. */
  edges: Array<[number, number | null]>
  /** Browser page placements, ms from the press: [t, left, width]. */
  placed: Array<[number, number, number]>
  /** The terminal redrew its grid this often. */
  grids: number
}

/** Do `act` in the page and record what follows for `ms`. */
export async function record(page: Page, act: string, ms = 900): Promise<Recording> {
  return page.evaluate(
    async ([act, ms]) => {
      const w = window as unknown as { log: { widths: Array<[number, number]>; placed: Array<[number, number, number]>; grids: number }; sidebar: Record<string, () => unknown> }
      w.log.widths = []
      w.log.placed = []
      w.log.grids = 0
      const edge = (): number | null => {
        const el = document.querySelector('[data-edge-peek-panel], [data-rail-panel], [data-nav-tile]:not([data-edge-peek-panel] *):not([data-rail-panel] *)')
        if (!el) return null
        const r = el.getBoundingClientRect()
        return r.width > 0 ? Math.round(r.right * 10) / 10 : null
      }
      const frames: number[] = []
      const edges: Array<[number, number | null]> = []
      const start = performance.now()
      let last = start
      const done = new Promise<void>((res) => {
        const tick = (now: number): void => {
          frames.push(now - last)
          last = now
          edges.push([Math.round(now - start), edge()])
          if (now - start < (ms as number)) requestAnimationFrame(tick)
          else res()
        }
        requestAnimationFrame(tick)
      })
      if (act === 'click-collapse') (document.querySelector('[data-nav-tile] [data-nav-collapse]') as HTMLElement).click()
      else w.sidebar[act as string]()
      await done
      return {
        frames: frames.slice(1).map((f) => Math.round(f * 10) / 10),
        widths: w.log.widths.map(([t, x]) => [Math.round(t - start), x] as [number, number]),
        edges,
        placed: w.log.placed.map(([t, l, x]) => [Math.round(t - start), l, x] as [number, number, number]),
        grids: w.log.grids,
      }
    },
    [act, ms] as const,
  )
}

export function summary(r: Recording): string {
  const long = r.frames.filter((f) => f > 32)
  const moving = r.edges.filter(([, e], i) => i > 0 && e !== r.edges[i - 1][1]).length
  return JSON.stringify({ maxFrame: Math.max(...r.frames), over32: long.length, frames: r.frames.length, widths: r.widths, edgeMoves: moving, firstEdge: r.edges[0]?.[1], lastEdge: r.edges[r.edges.length - 1]?.[1], placed: r.placed.length, grids: r.grids })
}

/** The distinct places the sidebar's edge was drawn at, in order. */
const places = (r: Recording): Array<number | null> => r.edges.map(([, e]) => e).filter((e, i, all) => i === 0 || e !== all[i - 1])

export function sidebarSlideSuite(engine: 'chromium' | 'webkit'): void {
  describe(`closing and opening the sidebar slides (${engine})`, () => {
    let browser: Browser
    let a: { script: string; css: string }
    beforeAll(async () => {
      const exe = process.env.CHROMIUM_PATH
      browser = engine === 'chromium' ? await chromium.launch({ chromiumSandbox: true, ...(exe ? { executablePath: exe } : { channel: 'chromium' }) }) : await webkit.launch()
      a = await slideAssets()
    }, 240_000)
    afterAll(async () => browser?.close())

    for (const v of SLIDE_VIEWS)
      for (const style of ['hidden', 'pictures'] as const)
        it(`guard: ${v.key}, ${style}: « slides it away (still drawn and moving after the press) and the room takes its width once, at the start; opening slides it out and the room gives way once, at the end`, async () => {
          const { page, errors } = await openSlide(browser, a, v, { style, collapsed: false })
          const close = await record(page, 'click-collapse')
          const shut = places(close)
          const say = summary(close)
          expect(shut[0], say).toBe(268)
          expect(shut.length, `drawn on its way: ${say}`).toBeGreaterThanOrEqual(4)
          if (style === 'hidden') expect(shut[shut.length - 1], say).toBeNull()
          else expect(shut[shut.length - 1] as number, say).toBeLessThan(120)
          expect(close.widths.length, `the room's width once: ${say}`).toBe(1)
          expect(close.widths[0][0], say).toBeLessThan(120)
          expect(close.grids, say).toBe(1)

          await page.mouse.move(900, 500)
          await page.waitForTimeout(300)
          const open = await record(page, 'expand')
          const out = places(open)
          const said = summary(open)
          expect(out.length, `drawn on its way: ${said}`).toBeGreaterThanOrEqual(4)
          expect(out[out.length - 1], said).toBe(268)
          expect(open.widths.length, `the room's width once: ${said}`).toBe(1)
          // At the end: after the sidebar's edge has (almost) arrived.
          const arrived = open.edges.find(([, e]) => e !== null && e >= 260)?.[0] ?? Infinity
          expect(open.widths[0][0], said).toBeGreaterThanOrEqual(arrived)
          expect(open.grids, said).toBe(1)
          expect(await page.evaluate(() => (window as unknown as { sidebar: { collapsed: () => boolean } }).sidebar.collapsed())).toBe(false)
          expect(errors).toEqual([])
          await page.close()
        })

    for (const style of ['hidden', 'pictures'] as const) {
      it(`guard: the Server view, ${style}: slid out under a resting pointer it takes no keys from a Browser page under it; pressed in, the app's page takes the window's keys, once`, async () => {
        const { page, errors } = await openSlide(browser, a, SLIDE_VIEWS[1], { style, collapsed: true })
        const taken = (): Promise<number> => page.evaluate(() => (window as unknown as { asked: string[] }).asked.filter((c) => c === 'ui_webview_make_first_responder').length)
        const x = style === 'hidden' ? 4 : 30
        await page.mouse.move(700, 400, { steps: 3 })
        await page.mouse.move(x, 400, { steps: 4 })
        await page.waitForTimeout(40)
        await page.mouse.move(x, 401)
        await page.waitForFunction(() => !!document.querySelector('[data-edge-peek-panel][data-shown], [data-rail-open]'))
        await page.waitForTimeout(400)
        expect(await taken(), 'only slid out').toBe(0)
        // A press in it, where nothing else happens (its top row's name).
        const at = await page.evaluate(() => {
          const el = document.querySelector('[data-edge-peek-box] [data-picker-name], [data-rail-panel] [data-picker-name]') ?? document.querySelector('[data-edge-peek-panel], [data-rail-panel]')!
          const b = el.getBoundingClientRect()
          return { x: b.left + Math.min(20, b.width / 2), y: b.top + b.height / 2 }
        })
        await page.mouse.move(at.x, at.y)
        await page.mouse.down()
        await page.mouse.up()
        await page.mouse.down()
        await page.mouse.up()
        await page.waitForTimeout(100)
        expect(await taken(), 'pressed in').toBe(1)
        expect(errors).toEqual([])
        await page.close()
      })

      it(`guard: the Server view, ${style}: pressed again half way, it turns round from where it is and ends pinned open`, async () => {
        const { page, errors } = await openSlide(browser, a, SLIDE_VIEWS[1], { style, collapsed: false })
        const r = await page.evaluate(async () => {
          const w = window as unknown as { sidebar: { collapse: () => void; expand: () => void } }
          const edge = (): number | null => {
            const el = document.querySelector('[data-edge-peek-panel], [data-rail-panel], [data-nav-tile]')
            const b = el?.getBoundingClientRect()
            return b && b.width > 0 ? Math.round(b.right) : null
          }
          const seen: Array<number | null> = []
          w.sidebar.collapse()
          const frame = (): Promise<void> => new Promise((res) => requestAnimationFrame(() => res()))
          // Until it has gone a good part of the way.
          for (let i = 0; i < 60; i++) {
            await frame()
            seen.push(edge())
            const e = seen[seen.length - 1]
            if (e !== null && e < 200) break
          }
          const turnedAt = seen[seen.length - 1]
          w.sidebar.expand()
          const after: Array<number | null> = []
          for (let i = 0; i < 60; i++) {
            await frame()
            after.push(edge())
          }
          return { turnedAt, after }
        })
        const say = JSON.stringify(r)
        expect(r.turnedAt, say).not.toBeNull()
        expect(r.turnedAt as number, say).toBeLessThan(260)
        // From where it was, not a jump to open.
        expect(Math.abs((r.after[0] ?? 0) - (r.turnedAt as number)), say).toBeLessThan(80)
        expect(r.after[r.after.length - 1], say).toBe(268)
        expect(await page.evaluate(() => (window as unknown as { sidebar: { collapsed: () => boolean } }).sidebar.collapsed())).toBe(false)
        expect(errors).toEqual([])
        await page.close()
      })

      it(`guard: the Server view, ${style}: closed with the pointer resting where « was, it doesn't come back out until the pointer has left and come back`, async () => {
        const { page, errors } = await openSlide(browser, a, SLIDE_VIEWS[1], { style, collapsed: false })
        const at = await page.evaluate(() => {
          const b = document.querySelector('[data-nav-tile] [data-nav-collapse]')!.getBoundingClientRect()
          return { x: b.left + b.width / 2, y: b.top + b.height / 2 }
        })
        await page.mouse.move(at.x, at.y)
        await page.mouse.down()
        await page.mouse.up()
        await page.waitForTimeout(900)
        const openNow = (): Promise<boolean> => page.evaluate(() => !!document.querySelector('[data-edge-peek-panel][data-shown], [data-rail-open]'))
        expect(await openNow(), 'closed under the resting pointer').toBe(false)
        // A tiny move where it rests: still not.
        await page.mouse.move(at.x, at.y + 1)
        await page.waitForTimeout(400)
        expect(await openNow()).toBe(false)
        // Away, and back to where it opens (the edge, or the rail).
        const back = style === 'hidden' ? 4 : 30
        await page.mouse.move(700, 400, { steps: 4 })
        await page.mouse.move(back, 400, { steps: 4 })
        await page.waitForTimeout(40)
        await page.mouse.move(back, 401)
        await page.waitForFunction(() => !!document.querySelector('[data-edge-peek-panel][data-shown], [data-rail-open]'))
        expect(errors).toEqual([])
        await page.close()
      })

      it(`guard: the Server view, ${style}: with Reduce Motion, closing and opening are at once`, async () => {
        const { page, errors } = await openSlide(browser, a, SLIDE_VIEWS[1], { style, collapsed: false, reduced: true })
        const close = await record(page, 'collapse', 400)
        const shut = places(close)
        expect(shut.length, summary(close)).toBeLessThanOrEqual(2)
        expect(close.widths.length).toBe(1)
        const open = await record(page, 'expand', 400)
        const out = places(open)
        expect(out[0], summary(open)).toBe(268)
        expect(out.length, summary(open)).toBe(1)
        expect(open.widths.length).toBe(1)
        expect(errors).toEqual([])
        await page.close()
      })
    }
  })
}
