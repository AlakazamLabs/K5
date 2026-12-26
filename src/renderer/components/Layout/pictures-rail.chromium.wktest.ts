// The collapsed sidebar as pictures on REAL boxes, in full Chromium: the live
// Layout with the app's own sidebars in it (the Server view's list and tiles,
// Home's list and tiles), their stylesheets and tokens, in both Styles. jsdom
// has no layout, and this is all about where things are:
//   - each picture is at the same place and size slim, slid out and with the
//     sidebar pinned open (as a list), and the page beside it never moves;
//   - slim, nothing shows but the pictures and the column's controls;
//   - with tiles, slim is one straight column of 32px pictures;
//   - the needs-you ring and the unread dot are whole;
//   - the Server view: one that isn't pinned joins under the last pin while
//     it needs you, never under a resting pointer; with nobody pinned, all;
//   - Desktop mode: the column keeps its width under the window's buttons;
//   - turned round half way, nothing jumps; with reduced motion nothing slides.
//
//   bun run test:chromium   (npx playwright install chromium first)
//
// CHROMIUM_PATH runs it in another build of Chrome.

import { readFileSync, readdirSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, join, resolve } from 'node:path'
import { build, type Plugin } from 'esbuild'
import { chromium, type Browser, type Page } from 'playwright'
import { compile } from 'tailwindcss'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'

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
  name: 'pictures-rail-page',
  setup(b) {
    b.onResolve({ filter: /.*/ }, (a) => (a.path in STUBS && /components\/Layout\/Layout\.tsx$/.test(a.importer) ? { path: a.path, namespace: 'stub' } : undefined))
    b.onLoad({ filter: /.*/, namespace: 'stub' }, (a) => ({ contents: STUBS[a.path], loader: 'js', resolveDir: __dirname }))
    // A file asked for as text, as Vite gives it; one asked for by its
    // address (`x.woff?url`) isn't needed here.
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
  import { useGrokBotsStore } from '@/stores/grokbots'
  import { useConnectHostStore } from '@/stores/connect-host'
  import { useSidebarStore } from '@/stores/sidebar'
  import { usePageViewStore } from '@/stores/page-view'
  import { useUnreadStore } from '@/stores/unread'
  import { useFocusGroupsStore } from '@/stores/focus-groups'
  import { useActiveStore } from '@/stores/active'
  import { useFirstRunStore } from '@/stores/first-run'
  import { useCollapsedStyleStore } from '@/components/Layout/collapsed-style'
  import { __seedActivityForTests } from '@/stores/activity'
  import { primaryScope as here } from '@/kessel/server-scope'
  const counts = { working: 0, monitoring: 0, waiting: 0, idle: 0, unverifiable: 0 }
  window.pinAllAndSelect = (i) => useProjectsStore.setState((s) => ({ projects: s.projects.map((p) => ({ ...p, pinned: 1 })), activeProjectId: 'p' + i, activeWorkspaceId: 'w' + i }))
  // These agents wait on you now (the first by a card, the others by a question).
  window.needs = (ids) => {
    __seedActivityForTests(here(), { workspaces: Array.from({ length: 14 }, (_, i) => 'p' + i).map((id) => ({ projectId: id, workspacePath: null, display: ids.slice(1).includes(id) ? 'waiting' : 'idle', counts: { ...counts, waiting: ids.slice(1).includes(id) ? 1 : 0 }, since: null })) })
    useUnreadStore.setState({ byKey: ids[0] ? { 'thread:c': { kind: 'thread', id: 'c', projectId: ids[0], lastReadSeq: 1, lastSeq: 1, unread: 0, waiting: 1, muted: false, mutedUntil: null } } : {}, total: 0, waitingTotal: ids[0] ? 1 : 0, loaded: true })
  }
  window.active = () => useProjectsStore.getState().activeProjectId
  window.collapse = (on) => useSidebarStore.setState({ isCollapsed: on })
  window.mountRail = ({ view, tiles, pins, collapsed, n, desktop, away, active, groups }) => {
    const projects = Array.from({ length: n }, (_, i) => ({
      id: 'p' + i, name: 'agent ' + i, handle: 'agent-' + i, path: '/w/a' + i, color: 'var(--color-accent)', tabOrder: i, worktreeMode: 0, iconUrl: null, focusGroupId: away.length === 0 ? null : away.includes('p' + i) ? 'g2' : 'g1',
      pinned: i < pins ? 1 : 0, manuallyActive: active[0] === 'p' + i ? 1 : 0, heartbeatEnabled: 0, agentMode: 'agent',
      workspaces: [{ id: 'w' + i, projectId: 'p' + i, type: 'branch', name: 'main', tabOrder: 0, navVisible: 1 }],
    }))
    useProjectsStore.setState({ projects, activeProjectId: 'p1', activeWorkspaceId: 'w1' })
    useConnectHostStore.setState({ connectionStatus: 'connected' })
    useFocusGroupsStore.setState({ focusGroupsEnabled: away.length > 0, activeFocusGroupId: away.length > 0 ? 'g1' : null, focusGroups: [{ id: 'g1', name: 'One', color: null }, { id: 'g2', name: 'Two', color: null }] })
    useActiveStore.setState({ activeProjectIds: new Set(active) })
    window.elsewhere = () => useHomesStore.setState((s) => ({ homes: s.homes.map((g) => g.id === 'g' ? { ...g, rows: [{ address: 'ledger::harbor.example.k2.dev', workspaceId: 'r1', label: 'ledger', pinOrder: 'a' }, ...g.rows] } : g) }))
    window.setup = () => useFirstRunStore.setState({ entries: { [here().id]: { doc: { enabled: true, hidden: false, finished: false, rows: [{ id: 'tunnel', state: 'done' }, { id: 'phone', state: 'todo' }, { id: 'tour', state: 'todo' }] }, error: null } } })
    window.bot = (on) => useGrokBotsStore.setState({ open: on ? { hostKey: 'here', agentId: 'bot' } : null })
  window.select = (id) => useProjectsStore.setState({ activeProjectId: id, activeWorkspaceId: 'w' + id.slice(1) })
  window.showGroup = (id) => useFocusGroupsStore.setState({ activeFocusGroupId: id })
  window.drop = (id, how) => useProjectsStore.setState((s) => ({ projects: how === 'removed' ? s.projects.filter((p) => p.id !== id) : s.projects.map((p) => (p.id === id ? { ...p, retired: { at: 1, by: 'alex' } } : p)) }))
  window.hide = () => useCollapsedStyleStore.setState({ style: 'hidden' })
  window.widen = (width) => useSidebarStore.setState({ width })
    window.group = (id) => useFocusGroupsStore.setState({ activeFocusGroupId: id })
    useHomesStore.setState({ homes: [{ id: 'g', name: 'Studio', icon: null, rows: projects.map((p, i) => ({ address: p.handle + '::local', workspaceId: p.id, label: p.name, ...(i < pins ? { pinOrder: 'a' + i } : {}) })) }, ...Array.from({ length: groups - 1 }, (_, i) => ({ id: 'h' + i, name: 'Home ' + i, icon: ['star', 'heart', 'flag'][i % 3], rows: [] }))], selectedId: 'g' })
    __seedActivityForTests(here(), { workspaces: [{ projectId: 'p0', workspacePath: null, display: 'waiting', counts: { ...counts, waiting: 1 }, since: null }] })
    useUnreadStore.setState({ byKey: { 'thread:c': { kind: 'thread', id: 'c', projectId: 'p0', lastReadSeq: 1, lastSeq: 3, unread: 2, waiting: 0, muted: false, mutedUntil: null } }, total: 2, waitingTotal: 0, loaded: true })
    usePageViewStore.getState().setPage(view === 'home' ? 'home' : 'agents')
    useSidebarStore.setState({ isCollapsed: collapsed, width: 260, widthChosen: true })
    useCollapsedStyleStore.setState({ style: 'pictures' })
    createRoot(document.getElementById('root')).render(
      h(Layout, {
        sidebar: view === 'home' ? h(HomeSidebar, { tiles }) : h(Sidebar),
        sidebarTiles: view !== 'home', tilesChosen: tiles, homeTiles: view === 'home' && tiles, isWorkspaceRoom: true, desktopMode: desktop,
      }, h('div', { 'data-room': '', style: { height: '100%' } })),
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
    define: { 'process.env.NODE_ENV': '"production"', 'import.meta.env': JSON.stringify({ DEV: false, PROD: true, MODE: 'production' }), 'import.meta.url': '"http://app.test/"', 'import.meta.hot': 'undefined' },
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
 *  sources, as Tailwind's own scan would find them. */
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
  for (const dir of ['Layout', 'Sidebar', 'Home', 'Home/groups', 'DesktopMode', 'icons', 'ui', 'AgentStatus', 'SetupChecklist', 'common'])
    for (const f of readdirSync(join(renderer, 'components', dir))) {
      const path = join(renderer, 'components', dir, f)
      if (/\.tsx?$/.test(f) && !/test\.tsx?$/.test(f)) for (const w of readFileSync(path, 'utf8').split(/[\s"'`]+/)) words.add(w)
      else if (/\.css$/.test(f)) own.push(readFileSync(path, 'utf8'))
    }
  for (const w of readFileSync(join(renderer, 'lib/tab-strip.ts'), 'utf8').split(/[\s"'`]+/)) words.add(w)
  return [compiler.build([...words]).replace(/@font-face\s*\{[^}]*\}/g, ''), ...own].join('\n')
}

interface Box { x: number; y: number; w: number; h: number }
type Boxes = Record<string, Box>
const PICTURES = '[data-rail-inner] :is(.dsl-pic, [data-agent-row-avatar]), [data-nav-tile] [data-agent-row-avatar]'

/** Every agent's picture that shows, by agent. */
const pictures = (page: Page): Promise<Boxes> =>
  page.evaluate((sel) => {
    const out: Boxes = {}
    for (const el of Array.from(document.querySelectorAll(sel))) {
      if (el.closest('[data-picture-flight]') || getComputedStyle(el).visibility === 'hidden') continue
      const owner = el.closest('[data-home-row], [data-project-id]')
      const id = owner?.getAttribute('data-home-row') ?? owner?.getAttribute('data-project-id')
      const r = el.getBoundingClientRect()
      if (id && r.width > 0) out[id] = { x: r.x, y: r.y, w: r.width, h: r.height }
    }
    return out
  }, PICTURES)
const pageLeft = (page: Page): Promise<number> => page.evaluate(() => document.querySelector('[data-call-tile-area]')!.getBoundingClientRect().left)
const railOpen = (page: Page): Promise<boolean> => page.evaluate(() => document.querySelector('[data-pictures-rail]')!.hasAttribute('data-rail-open'))
const settled = (page: Page): Promise<unknown> => page.waitForFunction(() => !document.querySelector('[data-rail-moving], [data-picture-flight]'))
async function rest(page: Page, y = 600): Promise<void> {
  await page.mouse.move(700, y)
  await page.mouse.move(34, y, { steps: 3 })
  await page.waitForTimeout(30)
  await page.mouse.move(34, y + 1)
  await page.waitForFunction(() => document.querySelector('[data-rail-open]'))
}

describe('the collapsed sidebar as pictures, on real boxes', () => {
  let browser: Browser
  let script: string
  let css: string
  beforeAll(async () => {
    const exe = process.env.CHROMIUM_PATH
    browser = await chromium.launch({ ...(exe ? { executablePath: exe } : { channel: 'chromium' }), args: ['--window-size=1200,800'] })
    ;[script, css] = await Promise.all([bundle(), appCss()])
  }, 120_000)
  afterAll(async () => browser?.close())

  interface Opts { view: 'server' | 'home'; tiles?: boolean; style?: 'terminal' | 'glass'; light?: boolean; pins?: number; agents?: number; reduced?: boolean; collapsed?: boolean; desktop?: 'mac' | 'linux'; away?: string[]; active?: string[]; groups?: number }
  async function open(o: Opts): Promise<Page> {
    const context = await browser.newContext({ viewport: { width: 1200, height: 800 }, reducedMotion: o.reduced ? 'reduce' : 'no-preference' })
    const page = await context.newPage()
    page.on('close', () => void context.close().catch(() => {}))
    const errors: string[] = []
    page.on('pageerror', (e) => errors.push(String(e.stack ?? e).slice(0, 600)))
    await page.route('**/*', (r) => r.fulfill({ status: 200, contentType: 'text/html', body: '<!doctype html><html><body></body></html>' }))
    await page.goto('http://app.test/')
    const style = o.style ?? 'terminal'
    const scheme = o.light ? 'light' : 'dark'
    const palette = { terminal: { dark: 'charcoal', light: 'paper' }, glass: { dark: 'obsidian', light: 'veil' } }[style][scheme]
    // The look as the app keeps it: its own store puts it on the page.
    await page.evaluate(([style, palette, scheme]) => {
      for (const [k, v] of Object.entries({ 'k2.style.migrated-0-46-11-glass': '1', 'k2.style.migrated': '1', 'k2.style': style, 'k2.palette': palette, [`k2.palette.${scheme}`]: palette, 'k2.scheme': scheme })) localStorage.setItem(k, v)
    }, [style, palette, scheme])
    await page.setContent(`<!doctype html><html data-style="${style}" data-scheme="${scheme}" data-palette="${palette}"><head><style>html,body,#root{height:100%;margin:0} ${css}</style></head><body><div id="root"></div></body></html>`)
    await page.evaluate(() => {
      const never = (): Promise<never> => new Promise(() => {})
      Object.assign(window, {
        __TAURI_INTERNALS__: { invoke: never, transformCallback: () => 0, metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main', windowLabel: 'main' } } },
        fetch: never,
      })
    })
    if (o.desktop)
      await page.evaluate((os) => {
        const [platform, agent] = os === 'mac' ? ['MacIntel', 'Macintosh; Intel Mac OS X 10_15_7'] : ['Linux x86_64', 'X11; Linux x86_64']
        Object.defineProperty(navigator, 'platform', { value: platform })
        Object.defineProperty(navigator, 'userAgent', { value: `Mozilla/5.0 (${agent})` })
      }, o.desktop)
    await page.addScriptTag({ content: script })
    expect(errors, 'the page loads').toEqual([])
    await page.evaluate((a) => (window as unknown as { mountRail: (a: unknown) => void }).mountRail(a), { view: o.view, tiles: !!o.tiles, pins: o.pins ?? 4, n: o.agents ?? 14, collapsed: o.collapsed ?? true, desktop: !!o.desktop, away: o.away ?? [], active: o.active ?? [], groups: o.groups ?? 1 })
    await page.waitForSelector('[data-agent-row-avatar], .dsl-pic')
    await page.waitForTimeout(150)
    expect(errors).toEqual([])
    expect(await page.evaluate(() => [document.documentElement.dataset.style, document.documentElement.dataset.palette])).toEqual([style, palette])
    return page
  }
  const near = (a: Box, b: Box, what: string): void => {
    for (const k of ['x', 'y', 'w', 'h'] as const) expect(Math.abs(a[k] - b[k]), `${what} ${k}: ${JSON.stringify([a, b])}`).toBeLessThan(0.51)
  }

  for (const style of ['terminal', 'glass'] as const)
    for (const view of ['server', 'home'] as const)
      it(`guard: ${style}, ${view}: a list's pictures are 32px and in the same place slim and slid out, in the same column pinned open; the page keeps its place`, async () => {
        const page = await open({ view, style })
        const slim = await pictures(page)
        expect(Object.keys(slim)).toHaveLength(14)
        for (const b of Object.values(slim)) expect([b.w, b.h]).toEqual([32, 32])
        expect(new Set(Object.values(slim).map((b) => b.x)).size).toBe(1)
        const left = await pageLeft(page)
        // Every frame of the slide.
        const watch = page.evaluate(async () => {
          const lefts = new Set<number>()
          const xs = new Set<number>()
          const until = performance.now() + 1500
          while (performance.now() < until && !(document.querySelector('[data-rail-open]') && !document.querySelector('[data-rail-moving]'))) {
            await new Promise((r) => requestAnimationFrame(r))
            lefts.add(document.querySelector('[data-call-tile-area]')!.getBoundingClientRect().left)
            const r = document.querySelector('[data-rail-inner] [data-agent-row-avatar]')!.getBoundingClientRect()
            xs.add(r.x * 10000 + r.y)
          }
          return { lefts: [...lefts], places: xs.size }
        })
        await rest(page)
        const seen = await watch
        expect(seen.lefts).toEqual([left])
        expect(seen.places).toBe(1)
        await settled(page)
        const out = await pictures(page)
        for (const [id, b] of Object.entries(slim)) near(b, out[id], `${id} slid out`)
        await page.evaluate(() => (window as unknown as { collapse: (on: boolean) => void }).collapse(false))
        // The list glides up to its place.
        await page.waitForTimeout(500)
        const pinned = await pictures(page)
        // Pinned open, the same column of pictures; the list starts higher, as
        // the row over it ("…") is the slid-out sidebar's alone.
        const up = Object.values(slim)[0].y - Object.values(pinned)[0].y
        expect(up).toBeCloseTo(view === 'server' ? 36 : 9, 0)
        for (const [id, b] of Object.entries(slim)) near(b, { ...pinned[id], y: pinned[id].y + up }, `${id} pinned open`)
        await page.close()
      })

  for (const view of ['server', 'home'] as const)
    it(`guard: ${view}: slim, nothing shows but the pictures and the column's controls; slid out, the rest does`, async () => {
      const page = await open({ view, active: ['p1'] })
      const shown = (): Promise<{ words: string[]; buttons: string[] }> =>
        page.evaluate(() => {
          const visible = (el: Element): boolean => {
            const s = getComputedStyle(el)
            if (s.visibility === 'hidden' || s.display === 'none') return false
            for (let p: Element | null = el; p && !p.hasAttribute('data-rail-box'); p = p.parentElement) if (Number(getComputedStyle(p).opacity) < 0.05) return false
            return el.getBoundingClientRect().width > 0
          }
          const rail = document.querySelector('[data-rail-box]')!
          const words: string[] = []
          const walk = document.createTreeWalker(rail, NodeFilter.SHOW_TEXT)
          for (let n = walk.nextNode(); n; n = walk.nextNode()) {
            const el = n.parentElement!
            if (n.textContent!.trim() && !el.closest('[data-k2-avatar], style') && visible(el)) words.push(n.textContent!.trim())
          }
          const buttons = Array.from(rail.querySelectorAll('button, input')).filter((b) => !b.matches('[data-agent-row]') && visible(b)).map((b) => b.getAttribute('aria-label') ?? '')
          return { words, buttons }
        })
      const slim = await shown()
      if (view === 'server') expect(slim).toEqual({ words: ['1'], buttons: ['Show sidebar', 'Agent settings', 'agent 1, Shortcut 1', 'Search agents (⌘K)', 'Add'] })
      else expect(slim).toEqual({ words: ['1'], buttons: ['Show sidebar', 'Edit groups (Studio)', 'Studio', 'Search agents (⌘K)', 'Add to Home'] })
      await rest(page)
      await settled(page)
      const out = await shown()
      expect(out.words).toContain('agent 0')
      expect(out.buttons.filter((b) => b === 'Show sidebar')).toHaveLength(1)
      expect(out.buttons.length).toBeGreaterThan(1)
      await page.close()
    })

  for (const style of ['terminal', 'glass'] as const)
    for (const view of ['server', 'home'] as const)
      it(`guard: ${style}, ${view}: slim is the same with tiles as with the list: place, size, letters, edge`, async () => {
        const look = async (tiles: boolean): Promise<unknown> => {
          const page = await open({ view, tiles, style })
          const got = await page.evaluate(() =>
            Array.from(document.querySelectorAll('[data-rail-inner] [data-agent-row-avatar]'))
              .filter((el) => getComputedStyle(el).visibility !== 'hidden')
              .map((el) => {
                const face = el.querySelector('[data-k2-avatar]')!
                const [r, s] = [face.getBoundingClientRect(), getComputedStyle(face)]
                return [r.x, r.y, r.width, r.height, face.textContent, s.fontSize, s.boxShadow, s.borderRadius, s.clipPath, face.querySelectorAll('.dsl-rim').length]
              }),
          )
          await page.close()
          return got
        }
        const list = (await look(false)) as unknown[][]
        expect(list.length).toBeGreaterThan(3)
        for (const f of list) expect([f[2], f[3], f[4]]).toEqual([32, 32, 'A'])
        expect(await look(true)).toEqual(list)
      })

  for (const style of ['terminal', 'glass'] as const)
    for (const view of ['server', 'home'] as const) for (const tiles of [true, false])
      it(`guard: ${style}, ${view}: the ${tiles ? "tiles'" : "list's"} move, its controls too: each ends in its place; no word lies across a picture, no two pictures cross, none is cut off, both ways`, async () => {
        const page = await open({ view, tiles, style, groups: 4, active: ['p1', 'p2'], away: view === 'server' ? ['p7', 'p10'] : [] })
        // Two joined: one that has a tile of its own, one that hasn't.
        if (view === 'server') await needs(page, 'p10', 'p7')
        const parts = view === 'home' ? ['part:edit', 'part:group:g', 'part:group:h0', 'part:group:h1', 'part:group:h2', 'part:search', 'part:add'] : ['p7', 'p10', 'part:edit', 'part:search', 'part:add', 'part:active:p1', 'part:active:p2']
        // Held at each moment: every word that can be seen, against every picture that isn't its own.
        const at = (share: number): Promise<{ bad: string[]; pictures: number; words: number; ids: string[]; off: string[] }> =>
          page.evaluate((share) => {
            const rail = document.querySelector('[data-pictures-rail]')!
            const anims = rail.getAnimations({ subtree: true }).filter((a) => Number(a.effect!.getComputedTiming().duration) < 1000)
            const end = Math.max(...anims.map((a) => Number(a.effect!.getComputedTiming().endTime)))
            for (const a of anims) {
              a.pause()
              a.currentTime = end * share
            }
            const seen = (el: Element): number => {
              let o = 1
              for (let p: Element | null = el; p && p !== rail; p = p.parentElement) {
                const s = getComputedStyle(p)
                if (p === el && s.visibility === 'hidden') return 0
                o *= Number(s.opacity)
              }
              return o
            }
            // What shows of it: a list cuts off what it scrolls.
            const seenPart = (el: Element, r = el.getBoundingClientRect()): DOMRect => {
              const list = el.closest('[data-picture-flight-list]')
              if (!list) {
                let [y0, y1] = [r.top, r.bottom]
                for (let p: Element | null = el; p && p !== rail; p = p.parentElement) {
                  if (getComputedStyle(p).overflowY === 'visible') continue
                  const b = p.getBoundingClientRect()
                  // Home's open list runs on under the group icons, faded.
                  const under = p.matches('[data-home-list-stage]') && !p.closest('[data-rail-slim]') ? 26 : 0
                  ;[y0, y1] = [Math.max(y0, b.top), Math.min(y1, b.bottom - under)]
                }
                return new DOMRect(r.x, y0, r.width, Math.max(0, y1 - y0))
              }
              const [top, , bottom] = getComputedStyle(list).clipPath.match(/-?[\d.]+(?=px)/g)!.map(Number)
              const l = list.getBoundingClientRect()
              const [y0, y1] = [Math.max(r.top, l.top + top), Math.min(r.bottom, l.bottom - bottom)]
              return new DOMRect(r.x, y0, r.width, Math.max(0, y1 - y0))
            }
            const own = (el: Element): Element | null => el.closest('[data-picture-flyer]') ?? el.closest('.dsl-pic, [data-agent-row-avatar]')
            const pics = [
              ...Array.from(document.querySelectorAll('[data-picture-flyer]')).map((el) => ({ el, r: seenPart(el) })).filter((p) => p.r.height > 0),
              ...Array.from(document.querySelectorAll('[data-rail-inner] :is(.dsl-pic, [data-agent-row-avatar])'))
                .filter((el) => !el.closest('[data-picture-flyer]') && seen(el) > 0.05)
                .map((el) => ({ el, r: seenPart(el) }))
                .filter((p) => p.r.height > 0),
            ]
            const cross = (a: DOMRect, b: DOMRect): number => Math.min(Math.min(a.right, b.right) - Math.max(a.left, b.left), Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top))
            const bad: string[] = []
            const panel = document.querySelector('[data-rail-panel]')!.getBoundingClientRect()
            const flyers = pics.filter((p) => p.el.hasAttribute('data-picture-flyer'))
            flyers.forEach((p, i) => {
              if (p.r.right > panel.right + 1) bad.push(`${p.el.getAttribute('data-picture-flyer')} is cut off by ${p.r.right - panel.right}`)
              flyers.slice(i + 1).forEach((q, j) => cross(p.r, q.r) > 1 && bad.push(`${p.el.getAttribute('data-picture-flyer')} and ${q.el.getAttribute('data-picture-flyer')} cross by ${cross(p.r, q.r)}`))
            })
            // Its letters are the one look's or the other's, never part of both.
            for (const el of Array.from(document.querySelectorAll('[data-picture-flyer]'))) {
              const looks = Array.from(el.children).map((c) => Number(getComputedStyle(c).opacity)).sort()
              if (looks.join() !== '0,1') bad.push(`${el.getAttribute('data-picture-flyer')} shows looks ${looks}`)
            }
            let words = 0
            const walk = document.createTreeWalker(rail, NodeFilter.SHOW_TEXT)
            for (let n = walk.nextNode(); n; n = walk.nextNode()) {
              const el = n.parentElement!
              if (!n.textContent!.trim() || el.closest('style, [data-k2-avatar], [data-show-sidebar]') || seen(el) < 0.05) continue
              words++
              const range = document.createRange()
              range.selectNodeContents(n)
              const r = seenPart(el, range.getBoundingClientRect())
              if (r.height <= 0) continue
              // A label going out with the old tiles is on its own picture only while that hasn't left its tile.
              const tile = el.closest('[data-picture-flight-still] .dsl-pic')?.getBoundingClientRect()
              const its = (p: { el: Element; r: DOMRect }): boolean => own(el) === p.el || (!!tile && ['left', 'top', 'width'].every((k) => Math.abs(tile[k as 'left'] - p.r[k as 'left']) < 1))
              for (const p of pics) if (!its(p) && cross(r, p.r) > 1) bad.push(`"${n.textContent}" lies across ${p.el.getAttribute('data-picture-flyer') ?? 'a picture'} by ${cross(r, p.r)}`)
            }
            // Where each is going: its real one, unseen until it is there.
            const centre = (r: DOMRect): number[] => [r.x + r.width / 2, r.y + r.height / 2]
            const real = Array.from(document.querySelectorAll('[data-rail-inner]:not([data-picture-flight-still]) [data-picture-flying]')).map((el) => centre(el.getBoundingClientRect()))
            const all = Array.from(document.querySelectorAll('[data-picture-flyer]'))
            const off = all.filter((el) => !real.some((c) => Math.hypot(c[0] - centre(el.getBoundingClientRect())[0], c[1] - centre(el.getBoundingClientRect())[1]) < 0.75)).map((el) => el.getAttribute('data-picture-flyer')!)
            return { bad, pictures: flyers.length, words, ids: all.map((el) => el.getAttribute('data-picture-flyer')!), off }
          }, share)
        const go = (): Promise<void> =>
          page.evaluate(() => {
            for (const a of document.querySelector('[data-pictures-rail]')!.getAnimations({ subtree: true })) if (a.playState === 'paused') a.finish()
          })
        const through = async (way: string): Promise<void> => {
          await page.waitForSelector('[data-picture-flight]', { state: 'attached' })
          await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))))
          let some = 0
          for (const share of [0, 0.1, 0.2, 0.25, 0.3, 0.4, 0.5, 0.6, 0.7, 0.75, 0.8, 0.9, 1]) {
            const m = await at(share)
            expect(m.bad.join('; '), `${way} at ${share}`).toBe('')
            expect(m.pictures, `${way} at ${share}`).toBeGreaterThan(3)
            expect(m.ids, `${way} at ${share}`).toEqual(expect.arrayContaining(parts))
            if (share === 1) expect(m.off, `${way}: at its place at the end`).toEqual([])
            some += m.words
          }
          expect(some, 'words were seen at some moment').toBeGreaterThan(0)
          await go()
          await settled(page)
        }
        await rest(page)
        await through('growing back')
        await page.keyboard.press('Escape')
        await through('folding')
        await page.close()
      })

  for (const style of ['terminal', 'glass'] as const)
    for (const tiles of [false, true])
      it(`guard: ${style}: keyboard focus on a slim picture and on a ${tiles ? 'tile' : 'row'}: the app's own ring, whole and inside, never the browser's`, async () => {
        const page = await open({ view: 'home', tiles, style })
        const ring = (): Promise<Record<string, unknown>> =>
          page.evaluate(() => {
            const el = document.activeElement!
            const [r, s, after] = [el.getBoundingClientRect(), getComputedStyle(el), getComputedStyle(el, '::after')]
            const probe = document.createElement('i')
            probe.style.color = 'var(--color-accent-text)'
            document.body.appendChild(probe)
            const accent = getComputedStyle(probe).color
            probe.remove()
            const panel = document.querySelector('[data-rail-panel]')!.getBoundingClientRect()
            return {
              agent: el.matches('[data-agent-row], .dsl-tile'),
              shown: el.matches(':focus-visible'),
              browser: s.outlineStyle,
              drawn: after.content !== 'none' && after.position === 'absolute',
              ours: after.backgroundColor === accent || after.boxShadow.includes(accent),
              cut: after.clipPath.startsWith('polygon'),
              inside: r.left >= panel.left - 0.5 && r.right <= panel.right + 0.5,
            }
          })
        const want = { agent: true, shown: true, browser: 'none', drawn: true, ours: true, cut: style === 'terminal', inside: true }
        await page.evaluate(() => (document.querySelector('[data-rail-inner] [data-agent-row]') as HTMLElement).focus())
        await page.waitForFunction(() => document.querySelector('[data-rail-open]'))
        await settled(page)
        expect(await ring()).toEqual(want)
        await page.keyboard.press('Escape')
        await settled(page)
        expect(await railOpen(page)).toBe(false)
        expect(await ring()).toEqual(want)
        await page.close()
      })

  for (const style of ['terminal', 'glass'] as const)
    for (const light of [false, true])
      it(`guard: ${style}, ${light ? 'light' : 'dark'}: the empty Workspaces section's words are 4.5:1`, async () => {
        const page = await open({ view: 'server', style, light, agents: 4, pins: 4, collapsed: false })
        const lines = await page.evaluate(() => {
          const rgba = (c: string): number[] => {
            const el = document.createElement('canvas')
            const g = el.getContext('2d', { willReadFrequently: true })!
            g.fillStyle = c
            g.fillRect(0, 0, 1, 1)
            const d = g.getImageData(0, 0, 1, 1).data
            return [d[0], d[1], d[2], d[3] / 255]
          }
          const over = (a: number[], b: number[]): number[] => [0, 1, 2].map((i) => a[i] * a[3] + b[i] * (1 - a[3])).concat(1)
          const lum = (c: number[]): number => c.slice(0, 3).map((v) => (v / 255 <= 0.03928 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4)).reduce((t, v, i) => t + v * [0.2126, 0.7152, 0.0722][i], 0)
          return Array.from(document.querySelectorAll('[data-agents-nav-list] p')).map((p) => {
            const chain: Element[] = []
            for (let e: Element | null = p; e; e = e.parentElement) chain.unshift(e)
            let bg = [255, 255, 255, 1]
            let fade = 1
            for (const e of chain) {
              bg = over(rgba(getComputedStyle(e).backgroundColor), bg)
              fade *= Number(getComputedStyle(e).opacity)
            }
            const ink = rgba(getComputedStyle(p).color)
            const [a, b] = [lum(over([ink[0], ink[1], ink[2], ink[3] * fade], bg)), lum(bg)]
            return { text: p.textContent, ratio: (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05) }
          })
        })
        expect(lines.map((l) => l.text)).toEqual(['No workspaces in this group', 'Assign workspaces in Settings'])
        for (const l of lines) expect(l.ratio, JSON.stringify(lines)).toBeGreaterThanOrEqual(4.5)
        await page.close()
      })

  for (const view of ['server', 'home'] as const)
    it(`guard: ${view}: tiles fold into one straight column of 32px pictures, evenly spaced, and grow back`, async () => {
      const page = await open({ view, tiles: true, style: 'glass' })
      const slim = Object.values(await pictures(page))
      expect(slim).toHaveLength(14)
      expect(new Set(slim.map((b) => `${b.x}|${b.w}|${b.h}`)).size).toBe(1)
      expect(slim[0].w).toBe(32)
      const pins = slim.slice(0, 4).map((b) => b.y)
      const steps = pins.slice(1).map((y, i) => y - pins[i])
      expect(Math.max(...steps) - Math.min(...steps), steps.join()).toBeLessThan(1.5)
      const left = await pageLeft(page)
      await rest(page)
      await settled(page)
      const out = Object.values(await pictures(page))
      expect(new Set(out.slice(0, 3).map((b) => Math.round(b.x))).size).toBe(3)
      expect(out[0].w).toBeGreaterThan(40)
      expect(await pageLeft(page)).toBe(left)
      await page.keyboard.press('Escape')
      await settled(page)
      expect(Object.values(await pictures(page))).toEqual(slim)
      await page.close()
    })

  for (const style of ['terminal', 'glass'] as const)
    it(`guard: ${style}: the needs-you ring and the unread dot are whole, inside the rail and clear of each other`, async () => {
      const page = await open({ view: 'home', style })
      const m = await page.evaluate(() => {
        const row = document.querySelector('[data-rail-inner] [data-needs-you]')!
        const a = row.querySelector('[data-agent-row-avatar]')!
        const ring = getComputedStyle(a, '::after')
        const pic = a.getBoundingClientRect()
        const out = -parseFloat(ring.top)
        const dot = a.querySelector('[data-rail-unread]')!
        // The nearest edges that cut things off: the row, the list, the tile.
        let clip = { left: -1e9, top: -1e9, right: 1e9, bottom: 1e9 }
        for (let p: Element | null = a.parentElement; p; p = p.parentElement) {
          const s = getComputedStyle(p)
          if (s.overflowX === 'visible' && s.overflowY === 'visible') continue
          const r = p.getBoundingClientRect()
          clip = { left: Math.max(clip.left, r.left), top: Math.max(clip.top, r.top), right: Math.min(clip.right, r.right), bottom: Math.min(clip.bottom, r.bottom) }
        }
        const d = dot.getBoundingClientRect()
        const b = parseFloat(getComputedStyle(row).borderLeftWidth)
        return { bar: { w: b, right: row.getBoundingClientRect().left + b }, content: ring.content, ring: { left: pic.left - out, top: pic.top - out, right: pic.right + out, bottom: pic.bottom + out }, dot: { left: d.left, top: d.top, right: d.right, bottom: d.bottom, opacity: getComputedStyle(dot).opacity, width: d.width }, clip }
      })
      const what = JSON.stringify(m)
      expect(m.content, what).not.toBe('none')
      expect(m.dot.opacity, what).toBe('1')
      expect(m.dot.width, what).toBe(6)
      for (const b of [m.ring, m.dot]) {
        expect(b.left, what).toBeGreaterThanOrEqual(m.clip.left)
        expect(b.top, what).toBeGreaterThanOrEqual(m.clip.top)
        expect(b.right, what).toBeLessThanOrEqual(m.clip.right)
        expect(b.bottom, what).toBeLessThanOrEqual(m.clip.bottom)
      }
      expect(m.dot.right, what).toBeLessThanOrEqual(m.ring.left)
      // At least 2px between the row's bar and the dot.
      expect(m.bar.w, what).toBe(2)
      expect(m.dot.left - m.bar.right, what).toBeGreaterThanOrEqual(2)
      console.log('GAP', style, m.dot.left - m.bar.right)
      await page.close()
    })

  for (const style of ['terminal', 'glass'] as const)
    for (const light of [false, true])
      it(`guard: ${style}, ${light ? 'light' : 'dark'}: a muted agent's unread dot is grey, not the accent`, async () => {
        const page = await open({ view: 'server', style, light })
        const dots = await page.evaluate(() => {
          const dot = document.querySelector('[data-rail-inner] [data-rail-unread]')!
          const colour = (as: string): string => {
            dot.setAttribute('data-rail-unread', as)
            return getComputedStyle(dot).backgroundColor
          }
          const probe = document.createElement('i')
          probe.style.color = 'var(--color-text-muted)'
          // Beside it: the sidebar has its own muted grey.
          dot.parentElement!.appendChild(probe)
          return { unread: colour('unread'), muted: colour('muted'), grey: getComputedStyle(probe).color }
        })
        expect(dots.muted).toBe(dots.grey)
        expect(dots.unread).not.toBe(dots.grey)
        await page.close()
      })

  for (const view of ['home', 'server'] as const) for (const tiles of [false, true])
    it(`guard: ${view}: turned round half way (${tiles ? 'tiles' : 'a list'}): the panel, the pictures and every control go back from where they are`, async () => {
      const page = await open({ view, tiles, groups: 4, active: ['p1', 'p2'], away: view === 'server' ? ['p7', 'p10'] : [] })
      if (view === 'server') await needs(page, 'p10', 'p7')
      // Every frame: the panel's width and each travelling part. Half open,
      // Esc, in that same frame.
      type Frame = Record<string, number[]>
      await page.evaluate(() => {
        const w = window as unknown as { __track: Record<string, number[]>[]; __turn: number }
        w.__track = []
        w.__turn = -1
        const tick = (): void => {
          const f: Record<string, number[]> = { panel: [document.querySelector('[data-rail-panel]')!.getBoundingClientRect().width] }
          for (const el of Array.from(document.querySelectorAll('[data-picture-flyer]'))) {
            const r = el.getBoundingClientRect()
            f[el.getAttribute('data-picture-flyer')!] = [r.x + r.width / 2, r.y + r.height / 2, r.width]
          }
          w.__track.push(f)
          if (w.__turn < 0 && f.panel[0] > 150) {
            w.__turn = w.__track.length - 1
            window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
            // The next frame is read after the move's own hold on its clock
            // (holdClock), as it is painted: WebKit's has run on before it.
            setTimeout(() => requestAnimationFrame(tick))
            return
          }
          requestAnimationFrame(tick)
        }
        requestAnimationFrame(tick)
      })
      await rest(page)
      await page.waitForFunction(() => (window as unknown as { __turn: number }).__turn >= 0)
      await settled(page)
      expect(await railOpen(page)).toBe(false)
      const { track, turn } = (await page.evaluate(() => {
        const w = window as unknown as { __track: unknown; __turn: number }
        return { track: w.__track, turn: w.__turn }
      })) as { track: Frame[]; turn: number }
      const mid = track[turn]
      expect(mid.panel[0]).toBeLessThan(245)
      const names = Object.keys(mid)
      for (const part of view === 'home' ? ['part:edit', 'part:group:h2', 'part:search', 'part:add'] : ['p7', 'p10', 'part:edit', 'part:search', 'part:add', 'part:active:p1']) expect(names).toContain(part)
      const start = track.find((f) => names.every((n) => n in f))!
      const back = track.slice(turn + 1).filter((f) => names.some((n) => n !== 'panel' && n in f))
      expect(back.length).toBeGreaterThan(3)
      for (const n of names)
        mid[n].forEach((at, k) => {
          const home = start[n][k]
          const what = `${n} ${'xyw'[k]}: ${JSON.stringify({ home, at, next: back.slice(0, 3).map((f) => f[n]?.[k]) })}`
          const away = (v: number): number => (v - home) * Math.sign(at - home)
          // It turns where it is: the app reads its places a moment after this
          // test does (WebKit's clock runs on between the two), so no further
          // on than one more frame of the same movement; from there nothing
          // goes further out, and the next frame is still on the way, not
          // already home.
          const step = Math.abs(at - (track[turn - 1]?.[n]?.[k] ?? home))
          if (back[0][n]) expect(away(back[0][n][k]), what).toBeLessThanOrEqual(away(at) + step + 1)
          for (const f of back) if (f[n] && back[0][n]) expect(away(f[n][k]), what).toBeLessThanOrEqual(Math.max(away(back[0][n][k]), 0) + 1)
          if (back[0][n]) expect(away(back[0][n][k]), what).toBeGreaterThanOrEqual(away(at) * 0.4 - 1)
        })
      // They were on their way: neither end of it.
      if (view === 'home') expect(mid['part:add'][0] - start['part:add'][0]).toBeGreaterThan(10)
      await page.close()
    })

  for (const tiles of [false, true])
    it(`guard: reduced motion (${tiles ? 'tiles' : 'a list'}): nothing slides or flies, only a fade`, async () => {
      const page = await open({ view: 'home', tiles, reduced: true })
      const watch = page.evaluate(async () => {
        const widths = new Set<number>()
        let moved = 0
        let faded = 0
        const until = performance.now() + 900
        while (performance.now() < until) {
          await new Promise((r) => requestAnimationFrame(r))
          widths.add(document.querySelector('[data-rail-panel]')!.getBoundingClientRect().width)
          const rail = document.querySelector('[data-pictures-rail]')!
          for (const a of document.getAnimations()) {
            const e = a.effect as KeyframeEffect
            if (!e.target || !rail.contains(e.target) || Number(e.getComputedTiming().duration) > 900) continue
            if (e.getKeyframes().some((k) => 'transform' in k || 'width' in k)) moved++
            if (e.getKeyframes().some((k) => 'opacity' in k)) faded++
          }
        }
        return { widths: [...widths], moved, faded }
      })
      await rest(page)
      const seen = await watch
      expect(seen.widths).toEqual([61, 260])
      expect(seen.moved).toBe(0)
      expect(seen.faded).toBeGreaterThan(0)
      await page.close()
    })

  it('guard: ten pins in a window too short for them: every one can be scrolled to, slim and slid out, and the foot stays on screen', async () => {
    const page = await open({ view: 'server', pins: 10 })
    await page.setViewportSize({ width: 1200, height: 440 })
    await page.waitForTimeout(100)
    const last = (): Promise<{ pin: boolean; foot: boolean }> =>
      page.evaluate(() => {
        const el = document.querySelector('[data-rail-inner] [data-project-id="p9"] [data-agent-row-avatar]')!
        const seen = (el: Element, x: number): boolean => {
          const r = el.getBoundingClientRect()
          const hit = document.elementFromPoint(r.left + x, r.bottom - 2)
          return !!hit && (el.contains(hit) || !!el.closest('button')?.contains(hit))
        }
        for (let p = el.parentElement; p; p = p.parentElement) if (/auto|scroll/.test(getComputedStyle(p).overflowY)) p.scrollTop = 9999
        const foot = document.querySelector('[data-rail-inner] [data-nav-footer]')!.getBoundingClientRect()
        return { pin: seen(el, 16), foot: foot.bottom <= document.querySelector('[data-rail-panel]')!.getBoundingClientRect().bottom + 0.5 }
      })
    expect(await last(), 'slim').toEqual({ pin: true, foot: true })
    await rest(page, 300)
    await settled(page)
    expect(await last(), 'slid out').toEqual({ pin: true, foot: true })
    await page.close()
  })

  it('guard: many pinned agents: the selected one is in view, and the list keeps its scroll as it opens', async () => {
    const page = await open({ view: 'server', pins: 9 })
    await page.setViewportSize({ width: 1200, height: 560 })
    const at = (): Promise<{ y: number; bottom: number; top: number; end: number }> =>
      page.evaluate(() => {
        // The long list's own scroll area.
        const list = document.querySelector('[data-rail-inner] [data-agents-nav-list] [data-scroll-edges-list]')!
        const r = document.querySelector('[data-rail-inner] [data-project-id="p12"] [data-agent-row-avatar]')!.getBoundingClientRect()
        return { y: r.y, bottom: r.bottom, top: list.scrollTop, end: list.getBoundingClientRect().bottom }
      })
    // Past ten the list gets its own scroll area, its rows drawn anew, as the selection changes.
    await page.evaluate(() => (window as unknown as { pinAllAndSelect: (i: number) => void }).pinAllAndSelect(12))
    await page.waitForTimeout(100)
    const slim = await at()
    expect(slim.top).toBeGreaterThan(0)
    expect(slim.bottom).toBeLessThanOrEqual(slim.end)
    // On the pictures: the foot's search and + don't open it.
    await rest(page, 300)
    await settled(page)
    expect(await at()).toEqual(slim)
    await page.close()
  })

  // ── The Server view's column ────────────────────────────────────────────

  /** Boxes of what a selector finds, in the live sidebar. */
  const boxes = (page: Page, sel: string): Promise<Array<Box & { name: string }>> =>
    page.evaluate(
      (sel) =>
        Array.from(document.querySelectorAll(sel))
          .filter((el) => !el.closest('[data-picture-flight]') && getComputedStyle(el).visibility !== 'hidden')
          .map((el) => {
            const r = el.getBoundingClientRect()
            return { x: r.x, y: r.y, w: r.width, h: r.height, name: el.getAttribute('aria-label') ?? el.textContent!.trim() }
          }),
      sel,
    )
  const mid = (b: Box): number => b.x + b.w / 2
  const ACTIVE = ['p1', 'p2', 'p9']

  for (const style of ['terminal', 'glass'] as const)
    it(`guard: ${style}: the Server view's column: », "…", the pins, a rule, the group, a rule, Active with its numbers, search, +; all on one centre; sizes, places and numbers are the open sidebar's`, async () => {
      const page = await open({ view: 'server', style, active: ACTIVE, away: ['p9', 'p10'], agents: 11 })
      const slim = {
        show: (await boxes(page, '[data-show-sidebar]'))[0],
        more: (await boxes(page, '[data-rail-slim] [data-rail-part="edit"]'))[0],
        search: (await boxes(page, '[data-rail-slim] [data-rail-part="search"]'))[0],
        list: Object.values(await pictures(page)),
        section: (await boxes(page, '[data-rail-rule="section"]'))[0],
        bar: { ...(await boxes(page, '[data-active-bar]'))[0], h: 1 },
        active: await boxes(page, '[data-active-avatar]'),
        rows: await boxes(page, '[data-active-row]'),
        numbers: await boxes(page, '[data-active-row] [data-slot="number"]'),
        add: (await boxes(page, '[data-rail-slim] [data-rail-part="add"]'))[0],
      }
      const what = JSON.stringify(slim)
      const down = [slim.show, slim.more, ...slim.list.slice(0, 4), slim.section, ...slim.list.slice(4), slim.bar, ...slim.active, slim.search, slim.add]
      // The list scrolls: its last picture may run on under Active's line.
      const end = (b: Box): number => (b === slim.list.at(-1) ? b.y : b.y + b.h)
      for (let i = 1; i < down.length; i++) expect(down[i].y, `${i}: ${what}`).toBeGreaterThan(end(down[i - 1]) - 0.5)
      expect(slim.list).toHaveLength(9)
      const centre = mid(slim.list[0])
      for (const b of [slim.show, slim.more, ...slim.list, slim.section, slim.search, slim.add]) expect(Math.abs(mid(b) - centre), what).toBeLessThan(0.51)
      for (const b of slim.list) expect([b.w, b.h]).toEqual([32, 32])
      expect(slim.active.map((b) => [b.w, b.h])).toEqual([[18, 18], [18, 18], [18, 18]])
      slim.active.forEach((a, i) => {
        const n = slim.numbers[i]
        expect(Math.abs((a.x + n.x + n.w) / 2 - centre), what).toBeLessThan(1)
        // Side by side, nothing between them.
        expect(n.x - a.x - a.w, what).toBeCloseTo(6, 0)
        expect([slim.rows[i].w, slim.rows[i].h >= 24]).toEqual([60, true])
      })
      expect(slim.rows.map((b) => b.name)).toEqual(['agent 1, Shortcut 1', 'agent 2, Shortcut 2', 'agent 9, Shortcut 3'])
      // One line over Active, edge to edge (no hairline cut short); and a short one under the kept agent.
      const lines = await page.evaluate(() => {
        const seen = (sel: string): { w: number; shown: boolean } => {
          const el = document.querySelector(sel)!
          const s = getComputedStyle(el)
          return { w: el.getBoundingClientRect().width, shown: s.borderTopStyle === 'solid' && parseFloat(s.borderTopWidth) > 0 && (s.borderImageSource !== 'none' || !/^(transparent|rgba\(.*, 0\))$/.test(s.borderTopColor)) }
        }
        const bar = document.querySelector('[data-active-bar]')!.getBoundingClientRect()
        const panel = document.querySelector('[data-rail-panel]')!.getBoundingClientRect()
        return { bar: seen('[data-active-bar]').shown, whole: bar.left <= panel.left + 1.5 && bar.right >= panel.right - 1.5 && getComputedStyle(document.querySelector('[data-active-bar]')!).borderImageSource === 'none', split: seen('[data-active-split]'), image: getComputedStyle(document.querySelector('[data-active-split]')!).borderImageSource }
      })
      expect(lines).toEqual({ bar: true, whole: true, split: { w: 20, shown: true }, image: 'none' })
      // No line between Active and the foot: the open sidebar shows none there.
      expect(await page.evaluate(() => document.querySelectorAll('[data-rail-foot] [data-rail-rule]').length)).toBe(0)
      await rest(page)
      await settled(page)
      const out = { active: await boxes(page, '[data-active-avatar]'), numbers: await boxes(page, '[data-active-row] [data-slot="number"]') }
      expect(out.numbers.map((b) => b.name)).toEqual(slim.numbers.map((b) => b.name))
      out.active.forEach((b, i) => near(slim.active[i], b, `active ${i} slid out`))
      await page.close()
    })

  for (const style of ['terminal', 'glass'] as const)
    for (const light of [false, true])
      it(`guard: ${style}, ${light ? 'light' : 'dark'}: Active's numbers are 4.5:1, on the selected row too, at the open bar's size`, async () => {
        const page = await open({ view: 'server', style, light, active: ACTIVE })
        const size = (): Promise<string[]> => page.evaluate(() => Array.from(document.querySelectorAll('[data-active-row] [data-slot="number"]')).map((el) => getComputedStyle(el).fontSize))
        const slim = await size()
        const ratios = await page.evaluate(() => {
          const rgba = (c: string): number[] => {
            const g = document.createElement('canvas').getContext('2d', { willReadFrequently: true })!
            g.fillStyle = c
            g.fillRect(0, 0, 1, 1)
            const d = g.getImageData(0, 0, 1, 1).data
            return [d[0], d[1], d[2], d[3] / 255]
          }
          const over = (a: number[], b: number[]): number[] => [0, 1, 2].map((i) => a[i] * a[3] + b[i] * (1 - a[3])).concat(1)
          const lum = (c: number[]): number => c.slice(0, 3).map((v) => (v / 255 <= 0.03928 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4)).reduce((t, v, i) => t + v * [0.2126, 0.7152, 0.0722][i], 0)
          return Array.from(document.querySelectorAll('[data-active-row] [data-slot="number"]')).map((n) => {
            const chain: Element[] = []
            for (let e: Element | null = n; e; e = e.parentElement) chain.unshift(e)
            let bg = [255, 255, 255, 1]
            for (const e of chain) bg = over(rgba(getComputedStyle(e).backgroundColor), bg)
            const ink = rgba(getComputedStyle(n).color)
            ink[3] *= Number(getComputedStyle(n).opacity)
            const [a, b] = [lum(over(ink, bg)), lum(bg)]
            return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05)
          })
        })
        expect(ratios).toHaveLength(3)
        for (const x of ratios) expect(x, JSON.stringify(ratios)).toBeGreaterThanOrEqual(4.5)
        await rest(page)
        await settled(page)
        expect(await size()).toEqual(slim)
        await page.close()
      })

  it('guard: the focus group picked decides the list', async () => {
    const page = await open({ view: 'server', away: ['p7', 'p8'] })
    expect(Object.keys(await pictures(page))).not.toContain('p7')
    await page.evaluate(() => (window as unknown as { group: (id: string) => void }).group('g2'))
    await page.waitForTimeout(100)
    expect(Object.keys(await pictures(page))).toEqual(['p0', 'p1', 'p2', 'p3', 'p7', 'p8'])
    await page.close()
  })

  for (const slid of [false, true])
    it(`guard: 60 agents and 9 active ones in a short window, ${slid ? 'slid out' : 'slim'}: only the list scrolls; the selected one is in view, and the rest stays put`, async () => {
      const page = await open({ view: 'server', agents: 60, active: Array.from({ length: 9 }, (_, i) => `p${i + 1}`) })
      await page.setViewportSize({ width: 1200, height: 500 })
      await page.evaluate(() => (window as unknown as { pinAllAndSelect: (i: number) => void }).pinAllAndSelect(40))
      await page.waitForTimeout(150)
      if (slid) {
        await rest(page, 200)
        await settled(page)
      }
      const read = (top: number | null): Promise<{ list: { top: number; h: number }; fades: string[]; still: number[]; inView: boolean; foot: number; end: number }> =>
        page.evaluate((top) => {
          const frame = document.querySelector('[data-rail-inner] [data-agents-nav-list] [data-scroll-edges]') as HTMLElement
          const list = frame.querySelector('[data-scroll-edges-list]')!
          if (top !== null) list.scrollTop = top
          const l = list.getBoundingClientRect()
          const sel = document.querySelector('[data-agent-row][aria-current="true"] [data-agent-row-avatar]')!.getBoundingClientRect()
          const y = (s: string): number => document.querySelector(s)!.getBoundingClientRect().y
          return new Promise((done) =>
            requestAnimationFrame(() =>
              requestAnimationFrame(() =>
                done({
                  list: { top: list.scrollTop, h: l.height },
                  fades: [frame.dataset.edgeTop!, frame.dataset.edgeBottom!],
                  still: [y('[data-show-sidebar]'), y('[data-rail-inner] [data-rail-part="search"]'), y('[data-active-bar]'), y('[data-rail-inner] [data-rail-part="add"]')],
                  inView: sel.top >= l.top && sel.bottom <= l.bottom,
                  foot: document.querySelector('[data-active-bar]')!.getBoundingClientRect().bottom,
                  end: document.querySelector('[data-rail-panel]')!.getBoundingClientRect().bottom,
                }),
              ),
            ),
          )
        }, top)
      const first = await read(null)
      expect(first.inView, JSON.stringify(first)).toBe(true)
      expect(first.list.h).toBeGreaterThanOrEqual(144)
      expect(first.foot, JSON.stringify(first)).toBeLessThanOrEqual(first.end - 40)
      const middle = await read(300)
      expect(middle.fades).toEqual(['1', '1'])
      const end = await read(99999)
      expect(end.list.top).toBeGreaterThan(300)
      expect(middle.still).toEqual(first.still)
      expect(end.still).toEqual(first.still)
      await page.close()
    })

  // ── One that is nowhere in the column, while it needs you ───────────────

  const needs = async (page: Page, ...ids: string[]): Promise<void> => {
    await page.evaluate((ids) => (window as unknown as { needs: (ids: string[]) => void }).needs(ids), ids)
    await page.waitForTimeout(400)
  }
  /** Who joined, top to bottom, and whether each has its ring. */
  const joined = (page: Page): Promise<Array<[string, boolean]>> =>
    page.evaluate(() =>
      Array.from(document.querySelectorAll('[data-rail-inner]:not([data-picture-flight-still]) [data-rail-joined-agent]')).map((el) => [el.getAttribute('data-rail-joined-agent')!, !!el.querySelector('[data-needs-you]')] as [string, boolean]),
    )
  const away = (page: Page): Promise<void> => page.mouse.move(700, 600)
  const active = (page: Page): Promise<string> => page.evaluate(() => (window as unknown as { active: () => string }).active())
  const OTHER = ['p7', 'p8', 'p9']

  for (const style of ['terminal', 'glass'] as const)
    it(`guard: ${style}: one from another focus group joins under the last pin while it needs you, in order, named and ringed; one already in the column only gets its ring; answered, it leaves`, async () => {
      const page = await open({ view: 'server', style, away: OTHER })
      await needs(page)
      const before = await pictures(page)
      expect(Object.keys(before)).toHaveLength(11)
      await needs(page, 'p9', 'p7', 'p5')
      expect(await joined(page)).toEqual([['p7', true], ['p9', true]])
      expect(await page.evaluate(() => !!document.querySelector('[data-project-id="p5"] [data-needs-you]'))).toBe(true)
      const now = await pictures(page)
      for (const id of ['p0', 'p1', 'p2', 'p3']) near(before[id], now[id], `${id}, a pin`)
      expect([now.p7.x, now.p7.w]).toEqual([now.p0.x, 32])
      expect(now.p7.y).toBeGreaterThan(now.p3.y + 32)
      expect(now.p9.y).toBeGreaterThan(now.p7.y + 32)
      expect(now.p4.y).toBeGreaterThan(now.p9.y + 32)
      expect(await page.evaluate(() => document.querySelector('[data-rail-joined-agent="p7"] button')!.getAttribute('aria-label'))).toBe('agent 7, needs you')
      // The short rule over them, while they are there.
      expect(await page.evaluate(() => getComputedStyle(document.querySelector('[data-rail-rule="joined"]')!).opacity)).toBe('1')
      await needs(page, 'p9')
      expect(await joined(page)).toEqual([['p9', true]])
      await needs(page)
      expect(await joined(page)).toEqual([])
      expect(await page.evaluate(() => document.querySelector('[data-rail-rule="joined"]'))).toBeNull()
      expect(await pictures(page)).toEqual(before)
      await page.close()
    })

  it('guard: a list: hovered, it slides out and the joined one stays where it was, a whole row, nowhere else; a press without moving opens it; answered, it stays while it is open, and until the pointer has left after that', async () => {
    const page = await open({ view: 'server', away: OTHER })
    await needs(page, 'p7')
    const slim = await pictures(page)
    await page.mouse.move(700, slim.p7.y + 16)
    await page.mouse.move(slim.p7.x + 16, slim.p7.y + 16)
    await page.waitForFunction(() => document.querySelector('[data-rail-open]'))
    await settled(page)
    const out = await pictures(page)
    for (const [id, b] of Object.entries(slim)) near(b, out[id], `${id} slid out`)
    expect(await page.evaluate(() => document.querySelectorAll('[data-rail-inner] [data-project-id="p7"]').length)).toBe(1)
    await page.mouse.down()
    await page.mouse.up()
    expect(await active(page)).toBe('p7')
    await needs(page)
    expect(await railOpen(page)).toBe(true)
    expect(await joined(page)).toEqual([['p7', false]])
    // A new one waits meanwhile: it would push the list down.
    await needs(page, 'p9')
    expect(await joined(page)).toEqual([['p7', false]])
    near((await pictures(page)).p7, slim.p7, 'under the pointer')
    // Left, it is still the open one: it stays, beside the new one.
    await away(page)
    await page.waitForTimeout(1200)
    expect(await joined(page)).toEqual([['p7', false], ['p9', true]])
    await page.evaluate(() => (window as unknown as { select: (id: string) => void }).select('p0'))
    await page.waitForTimeout(600)
    expect(await joined(page)).toEqual([['p9', true]])
    await page.close()
  })

  it('guard: answered while the keyboard is on it: it stays until focus has left', async () => {
    const page = await open({ view: 'server', away: OTHER })
    await needs(page, 'p7')
    await page.evaluate(() => (document.querySelector('[data-rail-joined-agent="p7"] button') as HTMLElement).focus())
    await page.waitForFunction(() => document.querySelector('[data-rail-open]'))
    await settled(page)
    await page.keyboard.press('Escape')
    await settled(page)
    await needs(page)
    expect(await joined(page)).toEqual([['p7', false]])
    expect(await page.evaluate(() => document.activeElement!.closest('[data-project-id]')!.getAttribute('data-project-id'))).toBe('p7')
    await page.evaluate(() => (document.activeElement as HTMLElement).blur())
    await page.waitForTimeout(400)
    expect(await joined(page)).toEqual([])
    await page.close()
  })

  it('guard: many pins, scrolled either way: the joined ones stay in view', async () => {
    const page = await open({ view: 'server', pins: 11, away: ['p12', 'p13'] })
    await page.setViewportSize({ width: 1200, height: 560 })
    await needs(page, 'p12', 'p13')
    for (const top of [0, 9999]) {
      const got = await page.evaluate((top) => {
        document.querySelector('[data-rail-inner] [data-agents-nav-list] [data-scroll-edges-list]')!.scrollTop = top
        return Array.from(document.querySelectorAll('[data-rail-joined-agent] [data-agent-row-avatar]')).map((el) => {
          const r = el.getBoundingClientRect()
          return [r.top + 1, r.bottom - 1].every((y) => {
            const hit = document.elementFromPoint(r.x + 16, y)
            return !!hit && el.closest('button')!.contains(hit)
          })
        })
      }, top)
      expect(got, String(top)).toEqual([true, true])
    }
    await page.close()
  })

  /** The block's caption: its words, whether they show, and what it is to a
   *  screen reader. */
  const caption = (page: Page): Promise<{ count: number; words: string; shown: boolean; y: number; h: number }> =>
    page.evaluate(() => {
      const all = Array.from(document.querySelectorAll('[data-rail-inner]:not([data-picture-flight-still]) [data-rail-joined-caption]'))
      const s = getComputedStyle(all[0])
      const r = all[0].getBoundingClientRect()
      return { count: all.length, words: all[0].textContent!, shown: s.visibility === 'visible' && s.opacity === '1', y: r.y, h: r.height }
    })
  const named = (page: Page): Promise<number> => page.getByRole('group', { name: 'Needs you' }).count()

  for (const style of ['terminal', 'glass'] as const)
    it(`guard: ${style}: tiles: the joined ones are whole rows under the tiles and over the group picker, under one "Needs you", nowhere else; and back`, async () => {
      // p7 is of the other group too, but has a tile.
      const page = await open({ view: 'server', style, tiles: true, away: ['p7', 'p10', 'p11'] })
      await needs(page, 'p11', 'p10', 'p7')
      expect((await joined(page)).map(([id]) => id)).toEqual(['p7', 'p10', 'p11'])
      const slim = await pictures(page)
      await rest(page, 400)
      await settled(page)
      const once = (): Promise<number[]> => page.evaluate(() => ['p7', 'p10', 'p11'].map((id) => document.querySelectorAll(`[data-rail-inner] [data-project-id="${id}"]`).length))
      expect(await joined(page)).toEqual([['p10', true], ['p11', true]])
      expect(await once()).toEqual([1, 1, 1])
      const at = await page.evaluate(() => {
        const y = (sel: string): DOMRect => document.querySelector(sel)!.getBoundingClientRect()
        return { grid: y('[data-dsl-grid-scroll]').bottom, bar: y('[data-dsl-focus-bar]').top, rows: Array.from(document.querySelectorAll('[data-rail-joined-agent]')).map((el) => [el.getBoundingClientRect().top, el.getBoundingClientRect().bottom, el.getBoundingClientRect().width]) }
      })
      const c = await caption(page)
      expect([c.count, c.words, c.shown, await named(page)]).toEqual([1, 'Needs you', true, 1])
      expect(c.y, JSON.stringify({ at, c })).toBeGreaterThanOrEqual(at.grid - 0.5)
      expect(at.rows[0][0]).toBeGreaterThanOrEqual(c.y + c.h - 0.5)
      expect(at.rows[1][1]).toBeLessThanOrEqual(at.bar + 0.5)
      expect(at.rows[0][2]).toBeGreaterThan(200)
      // Their own group picked: still there, and only there.
      await page.evaluate(() => (window as unknown as { group: (id: string) => void }).group('g2'))
      await page.waitForTimeout(100)
      expect(await once()).toEqual([1, 1, 1])
      await page.evaluate(() => (window as unknown as { group: (id: string) => void }).group('g1'))
      await page.keyboard.press('Escape')
      await settled(page)
      expect(await pictures(page)).toEqual(slim)
      await page.close()
    })

  for (const tiles of [false, true])
    it(`guard: ${tiles ? 'tiles' : 'a list'}: the caption stands only while one of them needs you; all answered under the pointer, its words and its name go and nothing moves`, async () => {
      const page = await open({ view: 'server', tiles, away: ['p10', 'p11'] })
      await needs(page, 'p10', 'p11')
      const slim = await caption(page)
      const before = await pictures(page)
      // Slim: no words; the short rule in the middle of their band.
      expect([slim.shown, await named(page)]).toEqual([false, 1])
      const rule = await page.evaluate(() => {
        const el = document.querySelector('[data-rail-rule="joined"]')!
        return { y: el.getBoundingClientRect().y, shown: getComputedStyle(el).opacity }
      })
      expect(rule.shown).toBe('1')
      expect(rule.y).toBeGreaterThan(slim.y + 8)
      expect(rule.y).toBeLessThan(slim.y + slim.h - 8)
      await rest(page, 400)
      await settled(page)
      const out = await caption(page)
      if (!tiles) {
        expect(out.y).toBeCloseTo(slim.y, 0)
        near(before.p10, (await pictures(page)).p10, 'p10 slid out')
      }
      await needs(page, 'p11')
      expect([(await caption(page)).shown, await named(page)]).toEqual([true, 1])
      const held = (await pictures(page)).p10
      await needs(page)
      const quiet = await caption(page)
      expect([quiet.shown, await named(page), quiet.y, quiet.h]).toEqual([false, 0, out.y, out.h])
      expect((await pictures(page)).p10).toEqual(held)
      expect((await joined(page)).map(([id]) => id)).toEqual(['p10', 'p11'])
      await page.close()
    })

  /** The contrast of a text's ink, or of `ink`, on what it is painted on. */
  const contrast = (page: Page, sel: string, ink?: string): Promise<number> =>
    page.evaluate(
      ([sel, ink]) => {
        const el = document.querySelector(sel!)!
        const rgba = (c: string): number[] => {
          const g = document.createElement('canvas').getContext('2d', { willReadFrequently: true })!
          g.fillStyle = c
          g.fillRect(0, 0, 1, 1)
          const d = g.getImageData(0, 0, 1, 1).data
          return [d[0], d[1], d[2], d[3] / 255]
        }
        const over = (a: number[], b: number[]): number[] => [0, 1, 2].map((i) => a[i] * a[3] + b[i] * (1 - a[3])).concat(1)
        const lum = (c: number[]): number => c.slice(0, 3).map((v) => (v / 255 <= 0.03928 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4)).reduce((t, v, i) => t + v * [0.2126, 0.7152, 0.0722][i], 0)
        const chain: Element[] = []
        for (let e: Element | null = el; e; e = e.parentElement) chain.unshift(e)
        let bg = [255, 255, 255, 1]
        for (const e of chain) bg = over(rgba(getComputedStyle(e).backgroundColor), bg)
        const probe = document.createElement('i')
        probe.style.color = ink ?? ''
        el.appendChild(probe)
        const [a, b] = [lum(over(rgba(getComputedStyle(probe).color), bg)), lum(bg)]
        probe.remove()
        return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05)
      },
      [sel, ink] as const,
    )

  for (const style of ['terminal', 'glass'] as const)
    for (const light of [false, true])
      it(`guard: ${style}, ${light ? 'light' : 'dark'}: the setup button's count is 4.5:1; the open agent's Active row has a fill, its words 4.5:1 and its ring 3:1 on it, slim and slid out`, async () => {
        const home = await open({ view: 'home', style, light, groups: 3, agents: 5 })
        await home.evaluate(() => (window as unknown as { setup: () => void }).setup())
        await home.waitForSelector('[data-testid="setup-rail-count"]')
        const badge = await contrast(home, '[data-testid="setup-rail-count"]')
        console.log('BADGE', style, light ? 'light' : 'dark', badge.toFixed(2))
        expect(badge).toBeGreaterThanOrEqual(4.5)
        await home.close()
        const page = await open({ view: 'server', style, light, active: ['p1', 'p2'] })
        await needs(page, 'p1')
        for (const out of [false, true]) {
          if (out) {
            await rest(page)
            await settled(page)
          }
          // Its colours have arrived.
          await page.waitForTimeout(400)
          const fill = await page.evaluate(() => {
            const bg = (sel: string): string => getComputedStyle(document.querySelector(sel)!).backgroundColor
            return [bg('[data-active-row][data-active-current]'), bg('[data-agent-row][aria-current="true"]'), bg('[data-active-row]:not([data-active-current])')]
          })
          if (light) expect(fill[0]).toBe(fill[1])
          expect(fill[0]).not.toBe(fill[2])
          const got = [await contrast(page, '[data-active-current] [data-slot="number"]'), ...(out ? [await contrast(page, '[data-active-current] [data-active-name]')] : [])]
          const ring = await contrast(page, '[data-active-current]', 'var(--ny-edge)')
          console.log('ACTIVE', style, light ? 'light' : 'dark', out, got.map((x) => x.toFixed(2)).join(), 'ring', ring.toFixed(2))
          for (const x of got) expect(x, JSON.stringify({ out, got })).toBeGreaterThanOrEqual(4.5)
          expect(ring).toBeGreaterThanOrEqual(3)
        }
        // Pinned open: the open agent's number in Active and in its upper row.
        await page.evaluate(() => (window as unknown as { collapse: (on: boolean) => void }).collapse(false))
        await page.waitForTimeout(400)
        const open2 = [await contrast(page, '[data-active-current] [data-slot="number"]'), await contrast(page, '[data-agent-row][aria-current="true"] [data-slot="number"]')]
        console.log('OPEN', style, light ? 'light' : 'dark', open2.map((x) => x.toFixed(2)).join())
        for (const x of open2) expect(x, JSON.stringify(open2)).toBeGreaterThanOrEqual(4.5)
        await page.close()
      })

  it("guard: a list: the open agent's band and bar stand all the way, once, both ways", async () => {
    for (const view of ['home', 'server'] as const) {
      const page = await open({ view, active: ['p1', 'p2'] })
      const rest0 = await page.evaluate(() => {
        const s = getComputedStyle(document.querySelector('[data-agent-row][aria-current="true"]')!)
        return [s.backgroundColor, s.borderLeftColor]
      })
      const through = async (way: string): Promise<void> => {
        await page.waitForSelector('[data-picture-flight]', { state: 'attached' })
        await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))))
        for (const share of [0, 0.5, 1]) {
          const got = await page.evaluate((share) => {
            const anims = document.querySelector('[data-pictures-rail]')!.getAnimations({ subtree: true }).filter((a) => Number(a.effect!.getComputedTiming().duration) < 1000)
            const end = Math.max(...anims.map((a) => Number(a.effect!.getComputedTiming().endTime)))
            for (const a of anims) {
              a.pause()
              a.currentTime = end * share
            }
            // The open ones', which have a fill; one that only needs you has just its bar.
            const bands = Array.from(document.querySelectorAll('[data-picture-flight-bands] > *')).filter((b) => getComputedStyle(b).backgroundColor !== 'rgba(0, 0, 0, 0)')
            const s = getComputedStyle(bands[0])
            const real = document.querySelector('[data-rail-inner]:not([data-picture-flight-still]) [data-agent-row][aria-current="true"]')!
            return { n: bands.length, paint: [s.backgroundColor, s.borderLeftColor], dy: bands[0].getBoundingClientRect().y - real.getBoundingClientRect().y, twice: getComputedStyle(real).backgroundColor }
          }, share)
          expect(got, `${way} at ${share}`).toEqual({ n: view === 'server' ? 2 : 1, paint: rest0, dy: 0, twice: 'rgba(0, 0, 0, 0)' })
        }
        await page.evaluate(() => {
          for (const a of document.querySelector('[data-pictures-rail]')!.getAnimations({ subtree: true })) if (a.playState === 'paused') a.finish()
        })
        await settled(page)
        expect(await page.evaluate(() => document.querySelectorAll('[data-picture-flight-bands], [data-band-flying]').length)).toBe(0)
      }
      await rest(page)
      await through('growing')
      await page.keyboard.press('Escape')
      await through('folding')
      await page.close()
    }
  })

  for (const [style, light, palette] of [['glass', false, ''], ['glass', true, ''], ['glass', false, 'yellow'], ['terminal', false, ''], ['terminal', true, '']] as const)
    it(`guard: ${style}, ${palette || (light ? 'light' : 'dark')}: one that needs you has the selected row's bar in the ring's colour, 3:1 at rest, hovered and selected, slim and open; answered, it is the selected colour or none again`, async () => {
      const page = await open({ view: 'server', style, light })
      if (palette) await page.evaluate((p) => document.documentElement.setAttribute('data-palette', p), palette)
      type Row = { bar: string; w: string; style: string; fill: string; y: number; h: number; edge: string; ratio: number }
      const look = (id: string): Promise<Row> =>
        page.evaluate((id) => {
          const row = document.querySelector(`[data-rail-inner] [data-project-id="${id}"] [data-agent-row], [data-server-sidebar] [data-project-id="${id}"] [data-agent-row]`) as HTMLElement
          const g = document.createElement('canvas').getContext('2d', { willReadFrequently: true })!
          const rgba = (c: string): number[] => {
            g.clearRect(0, 0, 1, 1)
            g.fillStyle = c
            g.fillRect(0, 0, 1, 1)
            const d = g.getImageData(0, 0, 1, 1).data
            return [d[0], d[1], d[2], d[3] / 255]
          }
          const over = (a: number[], b: number[]): number[] => [0, 1, 2].map((i) => a[i] * a[3] + b[i] * (1 - a[3])).concat(1)
          const lum = (c: number[]): number => c.slice(0, 3).map((v) => (v / 255 <= 0.03928 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4)).reduce((t, v, i) => t + v * [0.2126, 0.7152, 0.0722][i], 0)
          let bg = document.documentElement.dataset.scheme === 'light' ? [255, 255, 255, 1] : [0, 0, 0, 1]
          const chain: Element[] = []
          for (let e: Element | null = row; e; e = e.parentElement) chain.unshift(e)
          for (const e of chain) bg = over(rgba(getComputedStyle(e).backgroundColor), bg)
          const s = getComputedStyle(row)
          const probe = document.createElement('i')
          probe.style.color = 'var(--ny-edge)'
          row.append(probe)
          const edge = getComputedStyle(probe).color
          probe.remove()
          const [a, b] = [lum(over(rgba(s.borderLeftColor), bg)), lum(bg)]
          const r = row.getBoundingClientRect()
          return { bar: s.borderLeftColor, w: s.borderLeftWidth, style: s.borderLeftStyle, fill: s.backgroundColor, y: r.y, h: r.height, edge, ratio: (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05) }
        }, id)
      const needs = async (ids: string[]): Promise<void> => {
        await page.evaluate((ids) => (window as unknown as { needs: (ids: string[]) => void }).needs(ids), ids)
        await page.waitForTimeout(400)
      }
      const open0 = await page.evaluate(() => (window as unknown as { active: () => string }).active())
      const other = open0 === 'p2' ? 'p3' : 'p2'
      for (const state of ['slim', 'open']) {
        if (state === 'open') {
          await page.evaluate(() => (window as unknown as { collapse: (on: boolean) => void }).collapse(false))
          // Slid out, then the open sidebar in its place, its lists glided up.
          await page.waitForFunction(() => !document.querySelector('[data-pictures-rail]'))
          await page.waitForTimeout(700)
        }
        await needs([])
        const [sel, none] = [await look(open0), await look(other)]
        const clear = /^(transparent|rgba\(.*, 0\)|color\(.* \/ 0\))$/
        expect(none.bar).toMatch(clear)
        expect(sel.bar).not.toMatch(clear)
        await needs(['', open0, other])
        const [both, waits] = [await look(open0), await look(other)]
        for (const [was, now] of [[sel, both], [none, waits]]) {
          expect({ bar: now.bar, w: now.w, style: now.style, fill: now.fill, y: now.y, h: now.h }, state).toEqual({ bar: now.edge, w: sel.w, style: sel.style, fill: was.fill, y: was.y, h: was.h })
        }
        const b = (await boxes(page, `[data-project-id="${other}"] [data-agent-row]`))[0]
        await page.mouse.move(b.x + 20, b.y + 10)
        await page.waitForTimeout(state === 'slim' ? 0 : 400)
        const hover = await look(other)
        const ratios = { rest: waits.ratio, hover: hover.ratio, selected: both.ratio }
        console.log('BAR', style, palette || (light ? 'light' : 'dark'), state, Object.values(ratios).map((r) => r.toFixed(2)).join(' '), 'selected bar', sel.bar, 'waiting', waits.bar)
        for (const r of Object.values(ratios)) expect(r, JSON.stringify(ratios)).toBeGreaterThanOrEqual(3)
        await page.mouse.move(900, 300)
        await page.waitForTimeout(700)
        await settled(page)
        await needs([])
        expect([(await look(open0)).bar, (await look(other)).bar]).toEqual([sel.bar, none.bar])
      }
      await page.close()
    })

  it('guard: a list: the bar of one that needs you stands all the way too, once, beside the open one\'s', async () => {
    const page = await open({ view: 'server' })
    await page.evaluate(() => (window as unknown as { needs: (ids: string[]) => void }).needs(['', 'p2']))
    await page.waitForTimeout(400)
    const at = await page.evaluate(() => {
      const r = document.querySelector('[data-rail-inner] [data-project-id="p2"] [data-agent-row]')!
      return { y: r.getBoundingClientRect().y, bar: getComputedStyle(r).borderLeftColor }
    })
    for (const way of ['growing', 'folding']) {
      if (way === 'growing') await rest(page)
      else await page.keyboard.press('Escape')
      await page.waitForSelector('[data-picture-flight-bands]', { state: 'attached' })
      const got = await page.evaluate((y) => {
        const bands = Array.from(document.querySelectorAll('[data-picture-flight-bands] > *')).filter((b) => Math.abs(b.getBoundingClientRect().y - y) < 0.6)
        const rows = Array.from(document.querySelectorAll('button[data-agent-row][data-needs-you]')).map((r) => getComputedStyle(r).borderLeftColor)
        return { bars: bands.map((b) => getComputedStyle(b).borderLeftColor), rows: [...new Set(rows)] }
      }, at.y)
      expect(got, way).toEqual({ bars: [at.bar], rows: ['rgba(0, 0, 0, 0)'] })
      await settled(page)
      await page.waitForTimeout(100)
    }
    await page.close()
  })

  it('guard: with reduced motion the bar comes and goes at once', async () => {
    const page = await open({ view: 'server', reduced: true })
    const got = await page.evaluate(() => getComputedStyle(document.querySelector('[data-rail-inner] [data-agent-row]')!).transitionProperty)
    expect(got).toBe('none')
    await page.close()
  })

  // ── A press as the tiles set off, and after a pick ──────────────────────

  it('guard: tiles: a press just as they set off, the pointer still, opens the picture it rested on; after a move, or later, what is under it', async () => {
    for (const how of ['still', 'joined', 'moved', 'late'] as const) {
      const page = await open({ view: 'server', tiles: true, away: ['p10'] })
      await needs(page, 'p10')
      const me = how === 'joined' ? 'p10' : 'p3'
      const at = (await pictures(page))[me]
      const [x, y] = [at.x + 16, at.y + 16]
      await page.mouse.move(700, y)
      await page.mouse.move(x, y)
      await page.waitForFunction(() => document.querySelector('[data-rail-open]'))
      if (how === 'moved') await page.mouse.move(x + 6, y)
      if (how === 'late') await page.waitForTimeout(700)
      const under = await page.evaluate(([x, y]) => document.elementFromPoint(x, y)?.closest('[data-project-id]')?.getAttribute('data-project-id') ?? null, [how === 'moved' ? x + 6 : x, y])
      expect(under, 'another tile, or none, is there now').not.toBe(me)
      await page.mouse.down()
      await page.mouse.up()
      expect(await active(page), how).toBe(how === 'still' || how === 'joined' ? me : (under ?? 'p1'))
      expect(await railOpen(page), how).toBe(true)
      await page.close()
    }
  })

  for (const view of ['server', 'home'] as const)
    it(`guard: ${view}: picking with the mouse leaves it open over the page, several in turn; it goes once the pointer has left, whatever has focus`, async () => {
      const page = await open({ view })
      await rest(page)
      await settled(page)
      for (const i of [2, 5]) {
        const b = await page.evaluate((i) => {
          const r = document.querySelectorAll('[data-rail-inner] [data-agent-row]')[i].getBoundingClientRect()
          return { x: r.x + 120, y: r.y + 20 }
        }, i)
        await page.mouse.click(b.x, b.y)
        await page.waitForTimeout(600)
        expect(await active(page)).toBe(`p${i}`)
        expect(await railOpen(page)).toBe(true)
      }
      // The room under it never takes the pointer there.
      expect(await page.evaluate(() => {
        const b = document.querySelector('[data-rail-panel]')!.getBoundingClientRect()
        return [0.05, 0.5, 0.95].every((x) => [0.05, 0.5, 0.95].every((y) => !!document.elementFromPoint(b.left + b.width * x, b.top + b.height * y)?.closest('[data-rail-panel]')))
      })).toBe(true)
      await away(page)
      await page.waitForFunction(() => !document.querySelector('[data-rail-open]'))
      await page.close()
    })

  for (const style of ['terminal', 'glass'] as const)
    it(`guard: ${style}: needs you by a card or by a question: the same ring slim, as a row, as a tile and in the open sidebar, and in Active`, async () => {
      const ring = (page: Page, sel: string): Promise<string> =>
        page.evaluate((sel) => {
          const el = document.querySelector(sel)!
          const ny = el.querySelector('.dsl-ny-ring')
          const s = ny ? getComputedStyle(ny) : getComputedStyle(el, '::after')
          const paint = s.backgroundColor === 'rgba(0, 0, 0, 0)' ? s.borderTopColor : s.backgroundColor
          return `${s.position} ${paint}`
        }, sel)
      for (const id of ['p0', 'p5']) {
        const seen: string[] = []
        const page = await open({ view: 'server', style, active: [id] })
        await page.evaluate((id) => (window as unknown as { needs: (ids: string[]) => void }).needs(id === 'p0' ? ['p0'] : ['p1', 'p5']), id)
        await page.waitForTimeout(100)
        const row = `[data-project-id="${id}"] [data-agent-row-avatar]`
        const bar = `[data-active-row="${id}"] [data-active-avatar]`
        seen.push(await ring(page, row), await ring(page, bar))
        await rest(page)
        await settled(page)
        seen.push(await ring(page, row), await ring(page, bar))
        await page.evaluate(() => (window as unknown as { collapse: (on: boolean) => void }).collapse(false))
        await page.waitForTimeout(100)
        seen.push(await ring(page, row), await ring(page, bar))
        await page.close()
        const tiles = await open({ view: 'server', style, tiles: true, collapsed: false })
        await tiles.evaluate((id) => (window as unknown as { needs: (ids: string[]) => void }).needs(id === 'p0' ? ['p0'] : ['p1', 'p5']), id)
        await tiles.waitForTimeout(100)
        expect(await tiles.evaluate((id) => !!document.querySelector(`[data-project-id="${id}"] .dsl-ny-ring`), id)).toBe(true)
        await tiles.close()
        expect(new Set(seen).size, seen.join(' | ')).toBe(1)
        expect(seen[0]).toMatch(/^absolute (?!rgba\(0, 0, 0, 0\))/)
      }
    })

  for (const view of ['server', 'home'] as const)
    it(`guard: ${view}: resting on a control that would move away does not slide it out; empty space and » do; once out, moving onto a control keeps it`, async () => {
      const page = await open({ view, groups: 3, agents: 5, active: ['p1'] })
      const spot = (sel: string): Promise<{ x: number; y: number }> =>
        page.evaluate((sel) => {
          const r = Array.from(document.querySelectorAll(sel)).find((el) => getComputedStyle(el).visibility !== 'hidden')!.getBoundingClientRect()
          return { x: r.x + r.width / 2, y: r.y + r.height / 2 }
        }, sel)
      const restOn = async (p: { x: number; y: number }): Promise<void> => {
        await page.mouse.move(700, p.y)
        await page.waitForFunction(() => !document.querySelector('[data-rail-open]'))
        await settled(page)
        await page.mouse.move(p.x, p.y)
        await page.waitForTimeout(400)
      }
      const parts = view === 'server' ? ['edit', 'search', 'add'] : ['edit', 'group:h1', 'search', 'add']
      for (const part of parts) {
        await restOn(await spot(`[data-rail-slim] [data-rail-part="${part}"]`))
        expect(await railOpen(page), part).toBe(false)
      }
      await restOn(await spot('[data-show-sidebar]'))
      expect(await railOpen(page), '»').toBe(true)
      await settled(page)
      const last = Object.values(await pictures(page)).at(-1)!
      await restOn({ x: 30, y: last.y + 90 })
      expect(await railOpen(page), 'empty space').toBe(true)
      for (const part of parts) {
        const p = await spot(`[data-rail-inner] [data-rail-part="${part}"]`)
        await page.mouse.move(p.x, p.y, { steps: 5 })
        await page.waitForTimeout(500)
        expect(await railOpen(page), `out, on ${part}`).toBe(true)
      }
      await page.close()
    })

  for (const style of ['terminal', 'glass'] as const)
    it(`guard: ${style}: slim, a cut picture fades plainly, with no blur; the group icons that show are whole`, async () => {
      const page = await open({ view: 'home', style, groups: 9, agents: 30 })
      const got = await page.evaluate(async () => {
        const list = document.querySelector('[data-home-list-stage] [data-scroll-edges-list]')!
        const blurs = Array.from(document.querySelectorAll('[data-home-list-stage] [data-edge-blur]')).filter((el) => el.getClientRects().length > 0).length
        const bar = document.querySelector('[data-rail-foot] [data-group-bar-scroller]')!
        const whole = async (): Promise<boolean> => {
          await new Promise((r) => setTimeout(r, 300))
          const b = bar.getBoundingClientRect()
          const icons = Array.from(bar.children).map((c) => c.getBoundingClientRect())
          return icons.every((r) => r.bottom <= b.top + 0.5 || r.top >= b.bottom - 0.5 || (r.top >= b.top - 0.5 && r.bottom <= b.bottom + 0.5))
        }
        const at = [await whole()]
        bar.scrollTop = 31
        at.push(await whole())
        const fades = Array.from(document.querySelectorAll('[data-rail-foot] [data-group-bar-fade]')).filter((el) => el.getClientRects().length > 0).length
        return { mask: getComputedStyle(list).maskImage !== 'none', blurs, at, fades }
      })
      expect(got).toEqual({ mask: style === 'glass', blurs: 0, at: [true, true], fades: 0 })
      await page.close()
    })

  it('guard: Home slim: ↑/↓, Home and End go along the upright group icons without sliding it out; Enter switches', async () => {
    const page = await open({ view: 'home', groups: 4, agents: 5 })
    const at = (): Promise<string | null> => page.evaluate(() => document.activeElement!.getAttribute('data-group-id'))
    // The keyboard comes to it: it slides out, focus on the same group; Esc
    // puts it back, focus on that icon.
    await page.evaluate(() => (document.querySelector('[data-rail-foot] [data-group-id="g"]') as HTMLElement).focus())
    await page.waitForFunction(() => document.querySelector('[data-rail-open]'))
    await settled(page)
    expect(await at()).toBe('g')
    await page.keyboard.press('Escape')
    await settled(page)
    await page.waitForTimeout(300)
    expect([await at(), await railOpen(page)]).toEqual(['g', false])
    for (const [key, id] of [['ArrowDown', 'h0'], ['ArrowDown', 'h1'], ['ArrowUp', 'h0'], ['End', 'h2'], ['Home', 'g'], ['ArrowDown', 'h0']]) {
      await page.keyboard.press(key)
      await page.waitForTimeout(150)
      expect([key, await at(), await railOpen(page)]).toEqual([key, id, false])
    }
    await page.keyboard.press('Enter')
    await page.waitForTimeout(150)
    expect(await page.evaluate(() => document.querySelector('[data-rail-foot] [aria-current="true"]')!.getAttribute('data-group-id'))).toBe('h0')
    expect(await railOpen(page)).toBe(false)
    await page.close()
  })

  it('guard: Home slim, setup not finished: its button, with the steps left, between the group icons and search; it opens the sidebar for good; finished, none', async () => {
    const page = await open({ view: 'home', groups: 3, agents: 5 })
    expect(await boxes(page, '[data-testid="setup-rail"]')).toEqual([])
    await page.evaluate(() => (window as unknown as { setup: () => void }).setup())
    await page.waitForTimeout(100)
    const [setup] = await boxes(page, '[data-testid="setup-rail"]')
    const groups = await boxes(page, '[data-rail-foot] [data-group-id]')
    const [search] = await boxes(page, '[data-rail-foot] [data-rail-part="search"]')
    expect(setup.name).toBe('Get started: 2 left')
    expect(Math.abs(mid(setup) - mid(search))).toBeLessThan(0.51)
    expect(setup.y).toBeGreaterThanOrEqual(groups[2].y + groups[2].h)
    expect(setup.y + setup.h).toBeLessThanOrEqual(search.y)
    await page.locator('[data-testid="setup-rail"]').click()
    await page.waitForFunction(() => !document.querySelector('[data-pictures-rail]'))
    await page.close()
  })

  it('guard: with reduced motion no control travels either', async () => {
    for (const view of ['home', 'server'] as const) {
      const page = await open({ view, reduced: true, groups: 3, active: ['p1'] })
      const watch = page.evaluate(async () => {
        let flyers = 0
        const until = performance.now() + 900
        while (performance.now() < until) {
          await new Promise((r) => requestAnimationFrame(r))
          flyers += document.querySelectorAll('[data-picture-flyer]').length
        }
        return flyers
      })
      await rest(page)
      expect(await watch, view).toBe(0)
      await page.close()
    }
  })

  for (const style of ['terminal', 'glass'] as const)
    for (const light of [false, true])
      it(`guard: ${style}, ${light ? 'light' : 'dark'}: a picture with no colour of its own is painted the same slim, on its way and landed, both ways`, async () => {
        for (const tiles of [false, true]) {
          const page = await open({ view: 'home', style, light, tiles })
          await page.evaluate(() => (window as unknown as { elsewhere: () => void }).elsewhere())
          await page.waitForTimeout(200)
          const ID = 'ledger::harbor.example.k2.dev'
          /** What is painted now: the look that shows, on its way or at rest. */
          const paint = (): Promise<string> =>
            page.evaluate((id) => {
              const flyer = document.querySelector(`[data-picture-flyer="${id}"]`)
              const look = flyer ? Array.from(flyer.children).find((c) => getComputedStyle(c).opacity === '1')! : Array.from(document.querySelectorAll(`[data-rail-inner] [data-home-row="${id}"], [data-rail-inner] [data-home-tile="${id}"]`))[0]
              const all = [look, ...Array.from(look.querySelectorAll('*'))].filter((el) => el.closest('[data-k2-avatar]') || el.matches('[data-k2-avatar]'))
              const cs = all.map((el) => getComputedStyle(el).backgroundColor).find((c) => c !== 'rgba(0, 0, 0, 0)')
              return cs ?? 'none'
            }, ID)
          const at = (share: number): Promise<void> =>
            page.evaluate((share) => {
              const anims = document.querySelector('[data-pictures-rail]')!.getAnimations({ subtree: true }).filter((a) => Number(a.effect!.getComputedTiming().duration) < 1000)
              const end = Math.max(...anims.map((a) => Number(a.effect!.getComputedTiming().endTime)))
              for (const a of anims) {
                a.pause()
                a.currentTime = end * share
              }
            }, share)
          const through = async (): Promise<string[]> => {
            await page.waitForSelector('[data-picture-flight]', { state: 'attached' })
            await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))))
            const seen: string[] = []
            for (const share of [0, 0.25, 0.5, 0.75, 1]) {
              await at(share)
              seen.push(await paint())
            }
            await page.evaluate(() => {
              for (const a of document.querySelector('[data-pictures-rail]')!.getAnimations({ subtree: true })) if (a.playState === 'paused') a.finish()
            })
            await settled(page)
            return seen
          }
          const slim = await paint()
          expect(slim).toMatch(/^(rgb|color|oklab)/)
          await rest(page)
          const out = await through()
          const landed = await paint()
          await page.keyboard.press('Escape')
          const back = await through()
          const what = JSON.stringify({ tiles, slim, out, landed, back })
          // As a list it has one shade in both; a tile has its own, taken half way.
          if (!tiles) expect(landed, what).toBe(slim)
          for (const c of [...out, ...back]) expect([slim, landed], what).toContain(c)
          expect([out[0], out[4], back[0], back[4]], what).toEqual([slim, landed, landed, slim])
          expect(await paint(), what).toBe(slim)
          await page.close()
        }
      })

  for (const style of ['terminal', 'glass'] as const)
    it(`guard: ${style}: the keyboard's ring on every slim picture and control is whole, inside the column, and centred on it`, async () => {
      for (const view of ['server', 'home'] as const) {
        const page = await open({ view, style, active: ['p1', 'p2'], away: view === 'server' ? ['p7'] : [], agents: 9, groups: 3 })
        if (view === 'server') await needs(page, 'p7')
        else {
          await page.evaluate(() => (window as unknown as { setup: () => void }).setup())
          await page.waitForTimeout(100)
        }
        const rings = await page.evaluate(async () => {
          const rail = document.querySelector('[data-rail-panel] > [data-nav-tile]') as HTMLElement
          const t = rail.getBoundingClientRect()
          const clip = { left: t.left + rail.clientLeft, right: t.left + rail.clientLeft + rail.clientWidth }
          const out: Array<{ name: string; left: number; right: number; off: number }> = []
          const all = Array.from(document.querySelectorAll<HTMLElement>('[data-rail-panel] button:not([data-group-bar-chevron])')).filter((b) => getComputedStyle(b).visibility !== 'hidden')
          // Focus shown, but the sidebar kept slim: the rail doesn't hear it.
          const deaf = (e: Event): void => e.stopImmediatePropagation()
          for (const n of ['focusin', 'focusout', 'focus', 'blur']) window.addEventListener(n, deaf, true)
          for (const b of all) {
            b.focus({ preventScroll: true })
            const s = getComputedStyle(b, '::after')
            const r = b.getBoundingClientRect()
            const drawn = s.content !== 'none' && s.position === 'absolute'
            const left = r.left + b.clientLeft + parseFloat(s.left)
            const pic = (b.querySelector('[data-agent-row-avatar]') ?? null)?.getBoundingClientRect()
            const c = pic ? pic.left + pic.width / 2 : t.left + rail.clientLeft + 30
            const right = left + parseFloat(s.width)
            out.push({ name: b.getAttribute('aria-label') ?? '?', left: drawn && b.matches(':focus-visible') ? left - clip.left : NaN, right: clip.right - right, off: (left + right) / 2 - c })
          }
          for (const n of ['focusin', 'focusout', 'focus', 'blur']) window.removeEventListener(n, deaf, true)
          return out
        })
        expect(rings.length).toBeGreaterThan(9)
        for (const r of rings) {
          expect(r.left, JSON.stringify(r)).toBeGreaterThanOrEqual(0)
          expect(r.right, JSON.stringify(r)).toBeGreaterThanOrEqual(0)
          expect(Math.abs(r.off), JSON.stringify(r)).toBeLessThan(0.51)
        }
        await page.close()
      }
    })

  for (const style of ['terminal', 'glass'] as const)
    it(`guard: ${style}: the Server list open for good: « is where Home's is, beside the caret, each a target of its own; a narrow one keeps them`, async () => {
      const at = async (page: Page, sel: string): Promise<Box> => (await boxes(page, sel))[0]
      const homePage = await open({ view: 'home', style, collapsed: false })
      const homes = await at(homePage, '[data-nav-collapse]')
      await homePage.close()
      const page = await open({ view: 'server', style, collapsed: false })
      expect(await page.evaluate(() => document.querySelector('[data-server-nav-header]'))).toBeNull()
      near(await at(page, '[data-nav-collapse]'), homes, '«')
      // The name, its count and the shortcut stand level.
      const mids = await page.evaluate(() => {
        const fold = document.querySelector('[data-nav-top-row] [aria-controls]') as HTMLElement
        const mid = (e: Element): number => { const r = e.getBoundingClientRect(); return r.y + r.height / 2 }
        const texts = Array.from(fold.querySelectorAll('*')).filter((e) => !e.children.length && e.textContent!.trim() && !e.closest('svg'))
        return texts.map((e) => ({ text: e.textContent, y: mid(e) }))
      })
      expect(mids.length, JSON.stringify(mids)).toBeGreaterThanOrEqual(3)
      for (const m of mids) expect(Math.abs(m.y - mids[0].y), JSON.stringify(mids)).toBeLessThanOrEqual(0.75)
      for (const width of [260, 180]) {
        await page.evaluate((w) => (window as unknown as { widen: (w: number) => void }).widen(w), width)
        await page.waitForTimeout(300)
        const [fold, back, caret] = [await at(page, '[data-nav-top-row] [aria-controls]'), await at(page, '[data-nav-collapse]'), await at(page, '[data-nav-top-row] [data-nav-section-chevron]')]
        const what = JSON.stringify({ width, fold, back, caret })
        for (const b of [fold, back]) expect(Math.min(b.w, b.h), what).toBeGreaterThanOrEqual(24)
        expect(fold.x + fold.w, what).toBeLessThanOrEqual(back.x + 0.5)
        // 12px of the fold's own target on either side of its caret.
        expect(caret.x - 7, what).toBeGreaterThanOrEqual(fold.x)
        expect(caret.x + caret.w + 7, what).toBeLessThanOrEqual(back.x + 0.5)
        const tile = await at(page, '[data-nav-tile]')
        expect(back.x + back.w, what).toBeLessThanOrEqual(tile.x + tile.w)
      }
      await page.close()
    })

  for (const [style, light] of [['terminal', false], ['terminal', true], ['glass', false], ['glass', true]] as const)
    it(`guard: ${style}, ${light ? 'light' : 'dark'}: a section header's hover and focus are «'s own shape round its caret, never a fill of the row; beside « they don't touch`, async () => {
      const page = await open({ view: 'server', style, light, collapsed: false, active: ACTIVE })
      type Shape = { w: string; h: string; fill: string; radius: string; clip: string; ring: string; x: number; y: number; row: string }
      const shape = (sel: string): Promise<Shape> =>
        page.evaluate((sel) => {
          const el = document.querySelector(sel)!
          const [b, a, r] = [getComputedStyle(el, '::before'), getComputedStyle(el, '::after'), el.getBoundingClientRect()]
          return { w: b.width, h: b.height, fill: b.backgroundColor, radius: b.borderRadius, clip: b.clipPath, ring: a.boxShadow + a.backgroundColor + a.clipPath, x: r.x + r.width / 2, y: r.y + r.height / 2, row: getComputedStyle(el.closest('button')!).backgroundColor }
        }, sel)
      const heads = ['[data-nav-top-row] [aria-controls]', '[data-active-bar] > button']
      const back = '[data-nav-top-row] [data-nav-collapse]'
      const none = 'rgba(0, 0, 0, 0)'
      await page.hover(back)
      await page.waitForTimeout(300)
      const want = await shape(back)
      expect([want.w, want.h]).toEqual(['28px', '28px'])
      expect(want.fill).not.toBe(none)
      await page.keyboard.press('Shift')
      await page.focus(back)
      const wantRing = (await shape(back)).ring
      for (const head of heads) {
        const caret = `${head} [data-nav-section-caret]`
        await page.mouse.move(900, 300)
        await page.evaluate(() => (document.activeElement as HTMLElement).blur())
        await page.waitForTimeout(300)
        const quiet = await shape(caret)
        expect(quiet.fill, head).toBe(none)
        // The pointer far from the caret, over the name: the caret still shows it.
        const b = (await boxes(page, head))[0]
        await page.mouse.move(b.x + 20, b.y + b.h / 2)
        await page.waitForTimeout(300)
        const got = await shape(caret)
        expect({ w: got.w, h: got.h, fill: got.fill, radius: got.radius, clip: got.clip, row: got.row }, head).toEqual({ w: want.w, h: want.h, fill: want.fill, radius: want.radius, clip: want.clip, row: none })
        expect(got.ring, head).toBe(quiet.ring)
        await page.keyboard.press('Shift')
        await page.focus(head)
        const focused = await shape(caret)
        expect(focused.ring, head).toBe(wantRing)
        // The row itself draws no ring.
        expect(await page.evaluate((h) => [getComputedStyle(document.querySelector(h)!).outlineStyle, getComputedStyle(document.querySelector(h)!, '::after').content], head)).toEqual(['none', 'none'])
        // In «'s own column, or beside it with a gap.
        if (head === heads[0]) {
          expect(want.x - got.x).toBeGreaterThanOrEqual(30)
          expect(Math.abs(want.y - got.y)).toBeLessThanOrEqual(0.5)
        } else expect(Math.abs(want.x - got.x)).toBeLessThanOrEqual(1)
      }
      await page.close()
    })

  for (const [style, light, palette] of [['terminal', false, 'charcoal'], ['terminal', true, 'paper'], ['glass', false, 'obsidian'], ['glass', true, 'veil'], ['glass', false, 'yellow']] as const)
    it(`guard: ${style}, ${palette}: every count tag in the sidebar is 4.5:1 and 18px high, at rest, with the pointer on the picker and with its menu open`, async () => {
      const page = await open({ view: 'server', style, light, collapsed: false, active: ACTIVE, away: ['p9', 'p10'] })
      await page.evaluate((p) => document.documentElement.setAttribute('data-palette', p), palette)
      await page.waitForTimeout(400)
      const all = async (when: string, least: number): Promise<void> => {
        const n = await page.evaluate(() => {
          const tags = Array.from(document.querySelectorAll('[data-count-tag]')).filter((t) => t.getBoundingClientRect().width > 0)
          tags.forEach((t, i) => t.setAttribute('data-test-tag', String(i)))
          return tags.length
        })
        expect(n, when).toBeGreaterThanOrEqual(least)
        for (let i = 0; i < n; i++) {
          const [ratio, h] = [await contrast(page, `[data-test-tag="${i}"]`), (await boxes(page, `[data-test-tag="${i}"]`))[0].h]
          expect({ when, i, h, ok: ratio >= 4.5 }, String(ratio)).toEqual({ when, i, h: 18, ok: true })
        }
      }
      await all('rest', 3)
      await page.hover('[data-focus-group-trigger]')
      await page.waitForTimeout(400)
      await all('hover', 3)
      await page.click('[data-focus-group-trigger]')
      await page.waitForSelector('[data-focus-group-menu]')
      await page.waitForTimeout(400)
      await all('open', 4)
      await page.close()
    })

  it('guard: the keyboard on search, the + or "…" slides it out; Esc closes it, back on the same control, slim', async () => {
    for (const view of ['server', 'home'] as const) {
      const page = await open({ view, active: ['p1'] })
      for (const part of ['search', 'add', 'edit']) {
        const where = (): Promise<{ part: string | null | undefined; slim: boolean; open: boolean }> =>
          page.evaluate(() => {
            const a = document.activeElement
            return { part: a?.closest('[data-rail-part]')?.getAttribute('data-rail-part'), slim: !!a?.closest('[data-rail-foot], [data-rail-second]'), open: document.querySelector('[data-pictures-rail]')!.hasAttribute('data-rail-open') }
          })
        await page.keyboard.press('Shift')
        await page.evaluate((p) => (Array.from(document.querySelectorAll(`[data-rail-slim] button[data-rail-part="${p}"]`)).find((b) => getComputedStyle(b).visibility !== 'hidden') as HTMLElement).focus(), part)
        await settled(page)
        expect(await where(), `${view} ${part}`).toEqual({ part, slim: false, open: true })
        await page.keyboard.press('Escape')
        await settled(page)
        await page.waitForTimeout(400)
        expect(await where(), `${view} ${part}, Esc`).toEqual({ part, slim: true, open: false })
        await page.evaluate(() => (document.activeElement as HTMLElement).blur())
      }
      await page.close()
    }
  })

  it('guard: opened for good from slim, the sidebar sliding out keeps the top row it has over the page, clear of its »; the kept-open one comes when it is out', async () => {
    for (const view of ['server', 'home'] as const) {
      const page = await open({ view, active: ['p1'] })
      const frames = await page.evaluate(async () => {
        const seen: Array<{ rail: boolean; head: boolean; pins: boolean; under: string[] }> = []
        ;(window as unknown as { collapse: (on: boolean) => void }).collapse(false)
        for (let i = 0; i < 60; i++) {
          await new Promise((r) => requestAnimationFrame(r))
          const inner = document.querySelector('[data-rail-inner]:not([data-picture-flight-still])')
          const show = document.querySelector('[data-show-sidebar]')?.getBoundingClientRect()
          const under = !inner || !show ? [] : Array.from(inner.querySelectorAll('[data-nav-section-label], [data-group-name]')).filter((l) => {
            const r = l.getBoundingClientRect()
            return r.width > 0 && r.left < show.right && r.right > show.left && r.top < show.bottom && r.bottom > show.top
          }).map((l) => l.textContent!)
          seen.push({ rail: !!inner, head: !!inner?.querySelector('[data-nav-header]'), pins: !!inner?.querySelector('[data-nav-top-row]'), under })
        }
        return seen
      })
      const out = frames.filter((f) => f.rail)
      expect(out.length, view).toBeGreaterThan(3)
      expect(out.filter((f) => !f.head || f.pins || f.under.length > 0), view).toEqual([])
      expect(frames[frames.length - 1].rail, view).toBe(false)
      expect(await page.evaluate(() => !!document.querySelector('[data-nav-collapse]')), view).toBe(true)
      await page.close()
    }
  })

  for (const tiles of [false, true])
    it(`guard: hidden, slid in from the edge (${tiles ? 'tiles' : 'a list'}): who needs you and is nowhere else stands under "Needs you", over the group picker, once; held while it is drawn, gone after`, async () => {
      const page = await open({ view: 'server', tiles, pins: 2, away: ['p10', 'p11'], agents: 12 })
      type W = { needs: (ids: string[]) => void; hide: () => void }
      const needs = (ids: string[]): Promise<void> => page.evaluate((ids) => (window as unknown as W).needs(['', ...ids]), ids)
      await page.evaluate(() => (window as unknown as W).hide())
      await needs(['p10'])
      const slideIn = async (): Promise<void> => {
        await page.mouse.move(600, 400)
        await page.mouse.move(4, 400, { steps: 4 })
        await page.waitForTimeout(40)
        await page.mouse.move(4, 401)
        await page.waitForSelector('[data-edge-peek-panel][data-shown]')
        await page.mouse.move(60, 400, { steps: 3 })
        await page.waitForTimeout(500)
      }
      const away = async (): Promise<void> => {
        await page.mouse.move(900, 400, { steps: 3 })
        await page.waitForFunction(() => !document.querySelector('[data-edge-peek-box]'))
      }
      const now = (): Promise<unknown> =>
        page.evaluate(() => {
          const root = document.querySelector('[data-edge-peek-box]')!
          const y = (e: Element | null): number => e?.getBoundingClientRect().y ?? NaN
          const block = root.querySelector('[data-rail-joined]')
          const rows = Array.from(root.querySelectorAll('[data-rail-joined-agent]'))
          const caption = root.querySelector('[data-rail-joined-caption]')
          const lastPin = Array.from(root.querySelectorAll('[data-project-id="p1"]')).filter((e) => !e.closest('[data-active-bar]')).at(-1)!
          return {
            who: rows.map((r) => r.getAttribute('data-rail-joined-agent')),
            seen: rows.every((r) => r.getBoundingClientRect().height >= 32),
            words: caption && !caption.hasAttribute('data-answered') ? caption.textContent!.trim() : null,
            once: rows.every((r) => root.querySelectorAll(`[data-nav-row][data-project-id="${r.getAttribute('data-rail-joined-agent')}"]`).length === 1),
            between: block ? y(lastPin) < y(block) && y(block) < y(root.querySelector('[data-nav-picker-row]')) : null,
          }
        })
      const there = { who: ['p10'], seen: true, words: 'Needs you', once: true, between: true }
      const none = { who: [], seen: true, words: null, once: true, between: null }
      await slideIn()
      expect(await now()).toEqual(there)
      // Answered, and another one asks, while it is drawn: nothing moves.
      await needs(['p11'])
      await page.waitForTimeout(300)
      expect(await now()).toEqual({ ...there, words: null })
      await away()
      await slideIn()
      expect(await now()).toEqual({ ...there, who: ['p11'] })
      await needs([])
      await away()
      await slideIn()
      expect(await now()).toEqual(none)
      await page.close()
    })

  for (const [style, light] of [['terminal', false], ['terminal', true], ['glass', false], ['glass', true]] as const)
    it(`guard: ${style}, ${light ? 'light' : 'dark'}: "Search…" stands whole in the footer's field at 180, 200 and 260px, clear of the ⌘K hint where that shows, in Home and the Server view`, async () => {
      for (const view of ['server', 'home'] as const) {
        const page = await open({ view, style, light, collapsed: false })
        for (const width of [180, 200, 260]) {
          await page.evaluate((w) => (window as unknown as { widen: (w: number) => void }).widen(w), width)
          await page.waitForTimeout(300)
          const got = await page.evaluate(() => {
            const input = document.querySelector('[data-home-palette-input]') as HTMLInputElement
            const s = getComputedStyle(input)
            const g = document.createElement('canvas').getContext('2d')!
            g.font = `${s.fontWeight} ${s.fontSize} ${s.fontFamily}`
            const box = input.getBoundingClientRect()
            const kbd = document.querySelector('[data-home-palette-kbd]')!.getBoundingClientRect()
            const start = box.left + parseFloat(s.borderLeftWidth) + parseFloat(s.paddingLeft)
            return {
              words: input.placeholder,
              needs: g.measureText(input.placeholder).width + Math.max(0, parseFloat(s.letterSpacing) || 0) * input.placeholder.length,
              has: box.right - parseFloat(s.borderRightWidth) - parseFloat(s.paddingRight) - start,
              hint: kbd.width > 0,
              clear: kbd.width === 0 || start + g.measureText(input.placeholder).width <= kbd.left,
              nav: document.querySelector('[data-nav-tile]')!.getBoundingClientRect().width,
            }
          })
          const what = JSON.stringify({ view, width, ...got })
          expect(got.words, what).toBe('Search…')
          expect(got.has, what).toBeGreaterThanOrEqual(Math.ceil(got.needs))
          expect(got.clear, what).toBe(true)
          expect(got.hint, what).toBe(width === 260)
        }
        await page.close()
      }
    })

  /** The live sidebar's "Needs you" block, wherever the sidebar is drawn. */
  type Block = { who: string[]; words: string | null; once: boolean; under: boolean; over: boolean; active: number; first: number; block: number; picker: number }
  const needsBlock = (page: Page): Promise<Block> =>
    page.evaluate(() => {
      const root = Array.from(document.querySelectorAll('[data-server-sidebar], [data-desktop-sidebar-tiles]')).find((e) => !e.closest('[data-picture-flight], [data-picture-flight-still]'))!
      const y = (e: Element | null | undefined): number => (e ? Math.round(e.getBoundingClientRect().y * 10) / 10 : NaN)
      const rows = Array.from(root.querySelectorAll('[data-rail-joined-agent]'))
      const caption = root.querySelector('[data-rail-joined-caption]')
      const block = root.querySelector('[data-rail-joined]')
      const picker = root.querySelector('[data-nav-picker-row]')
      const above = root.querySelector('[data-nav-section-body], [data-desktop-sidebar-grid]')
      return {
        who: rows.map((r) => r.getAttribute('data-rail-joined-agent')!),
        words: caption && !caption.hasAttribute('data-answered') ? caption.textContent!.trim() : null,
        once: rows.every((r) => root.querySelectorAll(`[data-nav-row][data-project-id="${r.getAttribute('data-rail-joined-agent')}"]`).length === 1),
        under: !block || !above || y(block) >= y(above),
        over: !block || y(block) < y(picker),
        active: y(root.querySelector('[data-active-bar]')),
        first: y(root.querySelector('[data-project-id]')),
        block: y(block),
        picker: y(picker),
      }
    })
  const ask = (page: Page, ids: string[]): Promise<void> => page.evaluate((ids) => (window as unknown as { needs: (ids: string[]) => void }).needs(['', ...ids]), ids)

  for (const tiles of [false, true])
    it(`guard: kept open (${tiles ? 'tiles' : 'a list'}): who needs you in a group that isn't shown stands under "Needs you", between ${tiles ? 'the tiles' : 'the pins'} and the group picker, once; nothing in it changes while the sidebar is in use, and Active never moves`, async () => {
      const page = await open({ view: 'server', tiles, pins: 2, away: ['p10', 'p11'], agents: 12, collapsed: false, active: ['p1'] })
      await page.mouse.move(900, 300)
      await page.waitForTimeout(200)
      const calm = await needsBlock(page)
      expect(calm.who).toEqual([])
      await ask(page, ['p10'])
      await page.waitForTimeout(400)
      const there = await needsBlock(page)
      expect(there).toMatchObject({ who: ['p10'], words: 'Needs you', once: true, under: true, over: true, active: calm.active, first: calm.first })
      expect(there.picker).toBeGreaterThan(calm.picker + 40)
      // In use by the pointer: one answered stays, a new one waits.
      await page.mouse.move(120, 300)
      await page.waitForTimeout(50)
      await ask(page, ['p11'])
      await page.waitForTimeout(1500)
      expect(await needsBlock(page)).toMatchObject({ who: ['p10'], words: null, picker: there.picker })
      // A press that began in it and went on over the page (a row dragged).
      const row = (await boxes(page, '[data-rail-joined-agent="p10"] [data-agent-row]'))[0]
      await page.mouse.move(row.x + 60, row.y + 20)
      await page.mouse.down()
      await page.mouse.move(900, 300, { steps: 4 })
      await page.waitForTimeout(1500)
      expect((await needsBlock(page)).who).toEqual(['p10'])
      await page.mouse.up()
      await page.waitForTimeout(1700)
      expect(await needsBlock(page)).toMatchObject({ who: ['p11'], words: 'Needs you', once: true })
      // The keyboard in it holds as well; a pointer resting on the page doesn't.
      await page.keyboard.press('Shift')
      // As Tab gives it (after a press, WebKit counts a script's focus as the mouse's).
      await page.evaluate(() => (document.querySelector('[data-rail-joined-agent="p11"] [data-agent-row]') as HTMLElement).focus({ focusVisible: true } as FocusOptions))
      await ask(page, [])
      await page.waitForTimeout(1500)
      expect((await needsBlock(page)).who).toEqual(['p11'])
      await page.evaluate(() => (document.activeElement as HTMLElement).blur())
      await page.waitForTimeout(1700)
      expect(await needsBlock(page)).toMatchObject({ who: [], picker: calm.picker, active: calm.active, first: calm.first })
      await page.close()
    })

  /** Every number shown, by whose it is and where. */
  const numbers = (page: Page): Promise<string[]> =>
    page.evaluate(() => {
      const root = Array.from(document.querySelectorAll('[data-server-sidebar], [data-desktop-sidebar-tiles]')).find((e) => !e.closest('[data-picture-flight], [data-picture-flight-still]'))!
      return Array.from(root.querySelectorAll('[data-slot="number"], [data-shortcut-badge]')).flatMap((n) => {
        const text = n.textContent!.trim()
        const active = n.closest('[data-active-row]')
        const who = active?.getAttribute('data-active-row') ?? n.closest('[data-project-id]')?.getAttribute('data-project-id')
        return text && getComputedStyle(n).visibility !== 'hidden' ? [`${active ? 'active' : 'list'} ${who} ${text}`] : []
      })
    })
  const openNow = (page: Page): Promise<string> => page.evaluate(() => (window as unknown as { active: () => string }).active())

  for (const tiles of [false, true])
    it(`guard: kept open (${tiles ? 'tiles' : 'a list'}): the open agent keeps its row in the block, answered, for as long as it is open; the caption's line closes once the sidebar is left alone; it goes once another is open and the sidebar left. Nobody's number changes, and it is no tile`, async () => {
      const page = await open({ view: 'server', tiles, pins: 2, away: ['p10', 'p11'], agents: 12, collapsed: false, active: ['p1', 'p3'] })
      await page.mouse.move(900, 300)
      await page.waitForTimeout(200)
      const before = await numbers(page)
      expect(before.length).toBeGreaterThan(1)
      await ask(page, ['p10'])
      await page.waitForTimeout(400)
      expect(await numbers(page)).toEqual(before)
      const b = (await boxes(page, '[data-rail-joined-agent="p10"] [data-agent-row]'))[0]
      await page.mouse.click(b.x + 80, b.y + 20)
      await page.waitForTimeout(200)
      expect(await openNow(page)).toBe('p10')
      expect((await needsBlock(page)).words).toBe('Needs you')
      // Answered (here, by somebody else or on another device: the same word from the server).
      await ask(page, [])
      await page.waitForTimeout(1400)
      const held = await needsBlock(page)
      expect(held).toMatchObject({ who: ['p10'], words: null })
      await page.mouse.move(900, 300)
      await page.waitForTimeout(3000)
      const later = await needsBlock(page)
      expect(later).toMatchObject({ who: ['p10'], words: null, once: true, active: held.active, block: held.block })
      expect(held.picker - later.picker).toBeGreaterThan(15)
      expect(await page.evaluate(() => document.querySelector('[data-rail-joined-agent="p10"] [data-agent-row]')!.getAttribute('aria-current'))).toBe('true')
      expect(await page.evaluate(() => document.querySelectorAll('[data-desktop-sidebar-grid] [data-project-id="p10"]').length)).toBe(0)
      expect((await numbers(page)).filter((n) => !n.includes(' p10 '))).toEqual(before)
      // Another one opened: it goes once the pointer has left, not under it.
      await page.click(tiles ? '[data-desktop-sidebar-grid] [data-project-id="p1"]' : '[data-project-id="p1"] [data-agent-row]')
      await page.waitForTimeout(1500)
      expect(await openNow(page)).toBe('p1')
      expect((await needsBlock(page)).who).toEqual(['p10'])
      // Its line stays closed as it fades: what is under it only glides up.
      const dip = page.evaluate(async (y) => {
        const picker = document.querySelector('[data-nav-picker-row]')!
        let low = -Infinity
        const end = performance.now() + 700
        while (performance.now() < end) {
          await new Promise((r) => requestAnimationFrame(() => setTimeout(r)))
          low = Math.max(low, picker.getBoundingClientRect().y - y)
        }
        return low
      }, later.picker)
      await page.mouse.move(900, 300)
      expect(await dip).toBeLessThanOrEqual(1)
      expect((await needsBlock(page)).who).toEqual([])
      expect((await numbers(page)).filter((n) => !n.includes(' p10 '))).toEqual(before)
      await page.close()
    })

  for (const form of ['slim', 'hidden', 'kept open'] as const)
    it(`guard: ${form}: the open agent stays in the block, answered; its group shown, it is in its own place, once; removed or retired, it is gone at once; being open alone brings nobody in`, async () => {
      type W = { hide: () => void; select: (id: string) => void; showGroup: (id: string | null) => void; drop: (id: string, how: 'removed' | 'retired') => void }
      const start = async (): Promise<Page> => {
        const page = await open({ view: 'server', pins: 2, away: ['p9', 'p10', 'p11'], agents: 12, collapsed: form !== 'kept open' })
        if (form === 'hidden') await page.evaluate(() => (window as unknown as W).hide())
        await page.mouse.move(900, 300)
        return page
      }
      const w = (page: Page, f: 'select' | 'showGroup' | 'drop', ...a: Array<string | null>): Promise<void> => page.evaluate(([f, a]) => (window as unknown as Record<string, (...a: unknown[]) => void>)[f as string](...(a as unknown[])), [f, a] as const)
      const slideIn = async (page: Page): Promise<void> => {
        if (form !== 'hidden') return
        await page.mouse.move(600, 400)
        await page.mouse.move(4, 400, { steps: 4 })
        await page.waitForTimeout(40)
        await page.mouse.move(4, 401)
        await page.waitForSelector('[data-edge-peek-panel][data-shown]')
        await page.waitForTimeout(400)
      }
      const leave = async (page: Page): Promise<void> => {
        await page.mouse.move(900, 300)
        if (form === 'hidden') await page.waitForFunction(() => !document.querySelector('[data-edge-peek-box]'))
        await page.waitForTimeout(500)
      }
      const who = async (page: Page): Promise<string[]> => {
        await slideIn(page)
        const got = (await needsBlock(page)).who
        await leave(page)
        return got
      }
      // Open, never asked: not there.
      let page = await start()
      await w(page, 'select', 'p11')
      await page.waitForTimeout(1300)
      expect(await who(page)).toEqual([])
      // Asked, opened, answered: there, for long.
      await ask(page, ['p10'])
      await page.waitForTimeout(300)
      await w(page, 'select', 'p10')
      await ask(page, [])
      await page.waitForTimeout(2500)
      expect(await who(page)).toEqual(['p10'])
      // A Grok Bot opened over its room is another one: it goes. Asked and answered again, it is back.
      await page.evaluate(() => (window as unknown as { bot: (on: boolean) => void }).bot(true))
      await page.waitForTimeout(600)
      expect(await who(page), 'a Grok Bot open').toEqual([])
      await page.evaluate(() => (window as unknown as { bot: (on: boolean) => void }).bot(false))
      await ask(page, ['p9'])
      await w(page, 'showGroup', 'g1')
      await page.waitForTimeout(300)
      await w(page, 'select', 'p9')
      await ask(page, [])
      await page.waitForTimeout(1500)
      expect(await who(page)).toEqual(['p9'])
      // Its own group shown: there, once.
      await w(page, 'showGroup', 'g2')
      await page.waitForTimeout(600)
      await slideIn(page)
      expect(await page.evaluate(() => {
        const root = Array.from(document.querySelectorAll('[data-server-sidebar]')).find((e) => !e.closest('[data-picture-flight], [data-picture-flight-still]'))!
        return [root.querySelectorAll('[data-rail-joined-agent]').length, root.querySelectorAll('[data-nav-row][data-project-id="p9"]').length]
      })).toEqual([0, 1])
      await page.close()
      for (const how of ['removed', 'retired'] as const) {
        page = await start()
        await ask(page, ['p10'])
        await page.waitForTimeout(300)
        await w(page, 'select', 'p10')
        await ask(page, [])
        await page.waitForTimeout(500)
        expect(await who(page), how).toEqual(['p10'])
        await w(page, 'drop', 'p10', how)
        await page.waitForTimeout(100)
        expect(await who(page), how).toEqual([])
        await page.close()
      }
    })

  it('guard: kept open: a menu opened from it holds the block; nobody pinned, it stands where slid out has it', async () => {
    const page = await open({ view: 'server', pins: 0, away: ['p10', 'p11'], agents: 12, collapsed: false })
    await page.mouse.move(900, 300)
    await ask(page, ['p10'])
    await page.waitForTimeout(400)
    const list = await page.evaluate(() => {
      const block = document.querySelector('[data-rail-joined]')!
      return { inList: !!block.closest('[data-agents-nav-list]'), underPicker: block.getBoundingClientRect().y > document.querySelector('[data-nav-picker-row]')!.getBoundingClientRect().y, first: block.closest('[data-agents-nav-list]')!.querySelector('[data-project-id]')!.getAttribute('data-project-id') }
    })
    expect(list).toEqual({ inList: true, underPicker: true, first: 'p10' })
    // At the list's top, over nobody; slid out and slim too.
    const covers = (): Promise<{ gap: number; into: number }> =>
      page.evaluate(() => {
        const block = Array.from(document.querySelectorAll('[data-rail-joined]')).find((b) => !b.closest('[data-picture-flight], [data-picture-flight-still]'))!
        const list = block.closest('[data-agents-nav-list]')!
        const next = Array.from(list.querySelectorAll('[data-nav-row]')).find((r) => !block.contains(r))!
        const b = block.getBoundingClientRect()
        return { gap: Math.round(b.top - list.getBoundingClientRect().top), into: Math.round(b.bottom - next.getBoundingClientRect().top) }
      })
    const free = async (what: string): Promise<void> => {
      const c = await covers()
      expect(Math.abs(c.gap), what).toBeLessThanOrEqual(5)
      expect(c.into, what).toBeLessThanOrEqual(0)
    }
    await free('kept open')
    await page.evaluate(() => (window as unknown as { collapse: (on: boolean) => void }).collapse(true))
    await page.waitForTimeout(900)
    await free('slim')
    await rest(page)
    await settled(page)
    await free('slid out')
    await page.evaluate(() => (window as unknown as { collapse: (on: boolean) => void }).collapse(false))
    await page.waitForTimeout(900)
    await page.mouse.move(900, 300)
    await page.click('[data-focus-group-trigger]')
    await page.waitForSelector('[data-focus-group-menu]')
    await page.mouse.move(900, 300)
    await ask(page, [])
    await page.waitForTimeout(1500)
    expect((await needsBlock(page)).who).toEqual(['p10'])
    await page.keyboard.press('Escape')
    await page.evaluate(() => (document.activeElement as HTMLElement).blur())
    await page.waitForTimeout(1800)
    expect((await needsBlock(page)).who).toEqual([])
    await page.close()
  })

  it('guard: nobody pinned: the group\'s own agents have the heading "Agents" after the block, in every form, as long as the block has a row; slim, the short rule stands there; with pins there is none; what is under glides, never jumps', async () => {
    const page = await open({ view: 'server', pins: 0, away: ['p10', 'p11'], agents: 12, collapsed: false })
    await page.mouse.move(900, 300)
    const at = (): Promise<{ words: string[]; between: boolean; rule: boolean; next: number; drawn: number }> =>
      page.evaluate(() => {
        const root = Array.from(document.querySelectorAll('[data-server-sidebar]')).find((e) => !e.closest('[data-picture-flight], [data-picture-flight-still]'))!
        const list = root.querySelector('[data-agents-nav-list]')!
        const y = (e: Element): number => e.getBoundingClientRect().y
        const heads = Array.from(list.querySelectorAll('[data-home-row-caption]'))
        const block = list.querySelector('[data-rail-joined]')
        const next = Array.from(list.querySelectorAll('[data-nav-row]')).find((r) => !r.closest('[data-rail-joined]'))!
        const rule = list.querySelector('[data-joined-end] [data-rail-rule]')
        return {
          words: heads.filter((h) => getComputedStyle(h).visibility !== 'hidden').map((h) => h.textContent!.trim()),
          between: heads.length === 1 && !!block && block.getBoundingClientRect().bottom <= y(heads[0]) + 0.6 && heads[0].getBoundingClientRect().bottom <= y(next) + 5,
          rule: !!rule && getComputedStyle(rule).opacity === '1',
          next: Math.round(y(next) * 10) / 10,
          drawn: heads.length,
        }
      })
    const calm = await at()
    expect(calm).toMatchObject({ words: [], drawn: 0 })
    // Every painted frame as it comes and as it goes.
    const track = (ids: string[], ms: number): Promise<number[]> =>
      page.evaluate(async ([ids, ms]) => {
        const seen: number[] = []
        ;(window as unknown as { needs: (ids: string[]) => void }).needs(['', ...(ids as string[])])
        const end = performance.now() + (ms as number)
        while (performance.now() < end) {
          await new Promise((r) => requestAnimationFrame(() => setTimeout(r)))
          const next = Array.from(document.querySelectorAll('[data-server-sidebar] [data-agents-nav-list] [data-nav-row]')).find((r) => !r.closest('[data-rail-joined]'))!
          seen.push(next.getBoundingClientRect().y)
        }
        return seen
      }, [ids, ms] as const)
    const smooth = (t: number[], from: number, to: number, what: string): void => {
      expect(t.at(-1), what).toBeCloseTo(to, 0)
      expect(t.filter((y) => Math.abs(y - from) > 1 && Math.abs(y - to) > 1).length, `${what}: ${JSON.stringify(t.slice(0, 30))}`).toBeGreaterThan(1)
      for (const y of t) expect(y, what).toBeGreaterThanOrEqual(Math.min(from, to) - 1)
      for (const y of t) expect(y, what).toBeLessThanOrEqual(Math.max(from, to) + 1)
    }
    // Its first moment: everything still where it was.
    const first = (ids: string[]): Promise<number> =>
      page.evaluate(async (ids) => {
        const list = document.querySelector('[data-server-sidebar] [data-agents-nav-list]')!
        const n = (): number => list.querySelectorAll('[data-rail-joined-agent]').length
        const was = n()
        ;(window as unknown as { needs: (ids: string[]) => void }).needs(['', ...ids])
        while (n() === was) await new Promise((r) => requestAnimationFrame(r))
        for (const a of list.getAnimations({ subtree: true })) if (!(a instanceof CSSTransition) && !(a instanceof CSSAnimation)) {
          a.pause()
          a.currentTime = 0
        }
        const y = Array.from(list.querySelectorAll('[data-nav-row]')).find((r) => !r.closest('[data-rail-joined]'))!.getBoundingClientRect().y
        for (const a of list.getAnimations({ subtree: true })) a.play()
        return y
      }, ids)
    expect(await first(['p10']), 'its first moment').toBeCloseTo(calm.next, 0)
    await page.waitForTimeout(400)
    const full = (await at()).next
    expect(await first([]), 'its first moment, going').toBeCloseTo(full, 0)
    await page.waitForTimeout(400)
    expect((await at()).next).toBeCloseTo(calm.next, 0)
    const come = await track(['p10'], 500)
    const there = await at()
    expect(there).toMatchObject({ words: ['Agents'], between: true, drawn: 1 })
    smooth(come, calm.next, there.next, 'coming')
    // Open and answered: the block's words have gone, its row and the heading stay.
    await page.evaluate(() => (window as unknown as { select: (id: string) => void }).select('p10'))
    await ask(page, [])
    await page.waitForTimeout(2500)
    expect(await at()).toMatchObject({ words: ['Agents'], between: true })
    expect((await needsBlock(page)).words).toBeNull()
    const quiet = await at()
    // Slim and slid out.
    await page.evaluate(() => (window as unknown as { collapse: (on: boolean) => void }).collapse(true))
    await page.waitForTimeout(1200)
    const slim = await at()
    expect(slim).toMatchObject({ words: [], between: true, rule: true })
    // Nothing above the block to divide it from.
    expect(await page.evaluate(() => Array.from(document.querySelectorAll('[data-rail-inner]:not([data-picture-flight-still]) [data-rail-joined] > [data-rail-rule]')).filter((r) => r.getBoundingClientRect().width > 0).length)).toBe(0)
    await rest(page)
    await settled(page)
    expect(await at()).toMatchObject({ words: ['Agents'], between: true, rule: false, next: slim.next })
    await page.mouse.move(900, 300)
    await page.waitForTimeout(900)
    await page.evaluate(() => (window as unknown as { collapse: (on: boolean) => void }).collapse(false))
    await page.waitForTimeout(1200)
    await page.mouse.move(900, 300)
    expect((await at()).next).toBeCloseTo(quiet.next, 0)
    await page.evaluate(() => (window as unknown as { select: (id: string) => void }).select('p1'))
    const go = await track([], 900)
    smooth(go, quiet.next, calm.next, 'going')
    expect(await at()).toMatchObject({ words: [], drawn: 0 })
    await page.close()
    // The edge's own, and with pins: the picker ends it.
    for (const pins of [0, 2]) {
      const p = await open({ view: 'server', pins, away: ['p10', 'p11'], agents: 12 })
      await p.evaluate(() => (window as unknown as { hide: () => void }).hide())
      await ask(p, ['p10'])
      await p.mouse.move(600, 400)
      await p.mouse.move(4, 400, { steps: 4 })
      await p.waitForTimeout(40)
      await p.mouse.move(4, 401)
      await p.waitForSelector('[data-edge-peek-panel][data-shown]')
      await p.waitForTimeout(500)
      expect(await p.evaluate(() => Array.from(document.querySelectorAll('[data-edge-peek-box] [data-home-row-caption]')).map((h) => h.textContent)), `${pins} pins`).toEqual(pins ? [] : ['Agents'])
      await p.close()
    }
  })

  it('guard: kept open: a state that flips back and forth never makes the block come and go; it leaves once, after a moment', async () => {
    const page = await open({ view: 'server', pins: 2, away: ['p10'], agents: 12, collapsed: false })
    await page.mouse.move(900, 300)
    await ask(page, ['p10'])
    await page.waitForTimeout(300)
    const seen = await page.evaluate(async () => {
      const w = window as unknown as { needs: (ids: string[]) => void }
      const at: string[] = []
      let on = true
      const flip = setInterval(() => w.needs(['', ...((on = !on) ? ['p10'] : [])]), 90)
      const end = performance.now() + 1800
      while (performance.now() < end) {
        await new Promise((r) => requestAnimationFrame(r))
        const b = document.querySelector('[data-rail-joined-agent="p10"]')
        at.push(b ? `${Math.round(b.getBoundingClientRect().y)} ${getComputedStyle(b).opacity} ${document.querySelector('[data-rail-joined-caption]')!.hasAttribute('data-answered')}` : 'gone')
      }
      clearInterval(flip)
      w.needs([''])
      return [...new Set(at)]
    })
    expect(seen).toHaveLength(1)
    expect(seen[0]).toMatch(/ 1 false$/)
    await page.waitForTimeout(600)
    expect((await needsBlock(page)).who).toEqual(['p10'])
    await page.waitForTimeout(1100)
    expect((await needsBlock(page)).who).toEqual([])
    await page.close()
  })

  for (const hidden of [false, true])
    it(`guard: ${hidden ? 'hidden' : 'pictures'}: on » and « the block is there in every frame, once, and keeps its place between the pins and the picker`, async () => {
      const page = await open({ view: 'server', pins: 2, away: ['p10'], agents: 12 })
      if (hidden) await page.evaluate(() => (window as unknown as { hide: () => void }).hide())
      await ask(page, ['p10'])
      await page.waitForTimeout(300)
      const way = (on: boolean): Promise<number[]> =>
        page.evaluate(async (on) => {
          const seen: number[] = []
          ;(window as unknown as { collapse: (on: boolean) => void }).collapse(on)
          for (let i = 0; i < 70; i++) {
            await new Promise((r) => requestAnimationFrame(r))
            const roots = Array.from(document.querySelectorAll('[data-server-sidebar]')).filter((e) => !e.closest('[data-picture-flight], [data-picture-flight-still]'))
            if (roots.length > 0) seen.push(roots.reduce((n, e) => n + e.querySelectorAll('[data-rail-joined-agent="p10"]').length, 0))
          }
          return [...new Set(seen)]
        }, on)
      // Slid out first, then » : the same block, 36px higher with the rest.
      if (hidden) {
        await page.mouse.move(600, 400)
        await page.mouse.move(4, 400, { steps: 4 })
        await page.waitForTimeout(40)
        await page.mouse.move(4, 401)
        await page.waitForSelector('[data-edge-peek-panel][data-shown]')
        await page.mouse.move(60, 400, { steps: 3 })
      } else await rest(page)
      await page.waitForTimeout(700)
      const out = await needsBlock(page)
      expect(out.who).toEqual(['p10'])
      expect(await way(false)).toEqual([1])
      await page.waitForTimeout(500)
      const kept = await needsBlock(page)
      expect(kept.who).toEqual(['p10'])
      const what = JSON.stringify({ out, kept })
      expect(Math.abs(out.first - kept.first - 36), what).toBeLessThanOrEqual(1)
      expect(Math.abs(out.block - out.first - (kept.block - kept.first)), what).toBeLessThanOrEqual(1)
      await page.mouse.move(900, 300)
      expect(await way(true)).toEqual([1])
      // The open one, answered long ago: the same, both ways.
      await page.evaluate(() => (window as unknown as { select: (id: string) => void }).select('p10'))
      await ask(page, [])
      await page.waitForTimeout(1500)
      expect(await way(false), 'answered, »').toEqual([1])
      await page.waitForTimeout(1500)
      expect((await needsBlock(page)).who).toEqual(['p10'])
      expect(await way(true), 'answered, «').toEqual([1])
      await page.close()
    })

  it('guard: » pressed over the slid-out Server list: it opens for good, its lists glide up from where they were, and nothing under the pointer opens; with reduced motion they are there at once', async () => {
    for (const reduced of [false, true]) {
      const page = await open({ view: 'server', reduced, active: ['p1', 'p2'] })
      await rest(page)
      await settled(page)
      const was = (await pictures(page)).p0
      const b = (await boxes(page, '[data-show-sidebar]'))[0]
      await page.evaluate(() => {
        const w = window as unknown as { __y: number[] }
        w.__y = []
        const tick = (): void => {
          const el = document.querySelector('[data-server-sidebar] [data-project-id="p0"] [data-agent-row-avatar]')
          if (el && !document.querySelector('[data-pictures-rail]')) w.__y.push(el.getBoundingClientRect().y)
          requestAnimationFrame(tick)
        }
        requestAnimationFrame(tick)
      })
      await page.mouse.move(b.x + 16, b.y + 16, { steps: 4 })
      await page.mouse.down()
      await page.mouse.up()
      await page.waitForFunction(() => !document.querySelector('[data-pictures-rail]'))
      await page.waitForTimeout(500)
      const track = await page.evaluate(() => (window as unknown as { __y: number[] }).__y)
      const end = track[track.length - 1]
      const what = JSON.stringify({ reduced, was: was.y, track: track.slice(0, 12), end })
      expect(was.y - end, what).toBeCloseTo(36, 0)
      if (reduced) expect(new Set(track).size, what).toBe(1)
      else {
        expect(track.some((y) => y > end + 2 && y < was.y - 2), what).toBe(true)
        for (let i = 1; i < track.length; i++) expect(track[i], what).toBeLessThanOrEqual(track[i - 1] + 0.5)
      }
      expect(await active(page)).toBe('p1')
      await page.close()
    }
  })

  // ── Home's column ───────────────────────────────────────────────────────

  for (const style of ['terminal', 'glass'] as const)
    it(`guard: ${style}: Home's column: », "…", the pins, a rule, the rest, the group icons upright, search, +; all on one centre, at their sizes`, async () => {
      const page = await open({ view: 'home', style, groups: 4, agents: 8 })
      const list = Object.values(await pictures(page))
      const got = {
        show: (await boxes(page, '[data-show-sidebar]'))[0],
        edit: (await boxes(page, '[data-rail-slim] [data-rail-part="edit"]'))[0],
        rule: (await boxes(page, '[data-rail-rule="pins"]'))[0],
        groups: await boxes(page, '[data-home-group-bar="vertical"] [data-group-id]'),
        search: (await boxes(page, '[data-rail-slim] [data-rail-part="search"]'))[0],
        add: (await boxes(page, '[data-rail-slim] [data-rail-part="add"]'))[0],
      }
      const what = JSON.stringify(got)
      const down = [got.show, got.edit, ...list.slice(0, 4), got.rule, ...list.slice(4), ...got.groups, got.search, got.add]
      for (let i = 1; i < down.length; i++) expect(down[i].y, `${i}: ${what}`).toBeGreaterThanOrEqual(down[i - 1].y + down[i - 1].h - 0.5)
      const centre = mid(list[0])
      for (const b of down) expect(Math.abs(mid(b) - centre), what).toBeLessThan(0.51)
      for (const b of list) expect([b.w, b.h]).toEqual([32, 32])
      for (const b of [got.show, got.edit, got.search, got.add]) expect([b.w, b.h]).toEqual([32, 32])
      expect(got.groups.map((b) => [b.w, b.h, b.name])).toEqual([[22, 22, 'Studio'], [22, 22, 'Home 0'], [22, 22, 'Home 1'], [22, 22, 'Home 2']])
      expect([got.search.name, got.add.name, got.edit.name]).toEqual(['Search agents (⌘K)', 'Add to Home', 'Edit groups (Studio)'])
      await page.close()
    })

  it('guard: Home slim: the group icons switch and take the arrow keys and the menu; resting on them, on search or the + does not slide it out; a scrolled list keeps its place as it slides out', async () => {
    const page = await open({ view: 'home', groups: 4, agents: 30 })
    const foot = (await boxes(page, '[data-rail-slim] [data-rail-part="add"]'))[0]
    await page.mouse.move(700, foot.y + 16)
    await page.mouse.move(foot.x + 16, foot.y + 16)
    await page.waitForTimeout(500)
    expect(await railOpen(page)).toBe(false)
    await page.locator('[data-rail-slim] [data-group-id="h1"]').click({ button: 'right' })
    await page.waitForSelector('[data-group-edit-modal], [data-group-edit-scrim]')
    await page.keyboard.press('Escape')
    await page.waitForSelector('[data-group-edit-scrim]', { state: 'detached' })
    await page.locator('[data-rail-slim] [data-group-id="h1"]').click()
    await page.waitForTimeout(200)
    expect(await page.evaluate(() => document.querySelector('[data-rail-slim] [data-group-id][aria-current="true"]')!.getAttribute('data-group-id'))).toBe('h1')
    await page.locator('[data-rail-slim] [data-group-id="g"]').click()
    await page.waitForTimeout(300)
    await away(page)
    const end = await page.evaluate(() => {
      const list = document.querySelector('[data-home-list-stage] [data-scroll-edges-list]')!
      list.scrollTop = 99999
      return list.scrollTop
    })
    expect(end).toBeGreaterThan(100)
    const slim = await pictures(page)
    await rest(page, 400)
    await settled(page)
    const out = await pictures(page)
    for (const [id, b] of Object.entries(slim)) near(b, out[id], `${id} slid out`)
    await page.close()
  })

  // ── Nobody pinned ────────────────────────────────────────────────────────

  for (const style of ['terminal', 'glass'] as const)
    for (const tiles of [false, true])
      it(`guard: ${style}: nobody pinned, ${tiles ? 'tiles' : 'a list'}: slim shows the Server view's agents, all of them, at their places in the open list, and scrolls`, async () => {
        const page = await open({ view: 'server', style, tiles, pins: 0 })
        const slim = await pictures(page)
        expect(Object.keys(slim)).toHaveLength(14)
        for (const b of Object.values(slim)) expect([b.x, b.w, b.h]).toEqual([slim.p0.x, 32, 32])
        if (!tiles) {
          await rest(page)
          await settled(page)
          const out = await pictures(page)
          for (const [id, b] of Object.entries(slim)) near(b, out[id], `${id} slid out`)
        }
        await page.close()
        const low = await open({ view: 'server', style, tiles, pins: 0 })
        await low.setViewportSize({ width: 1200, height: 420 })
        expect(
          await low.evaluate(() => {
            const list = document.querySelector('[data-agents-nav-list] [data-scroll-edges-list]')!
            list.scrollTop = 9999
            const [r, b] = [document.querySelector('[data-project-id="p13"] [data-agent-row-avatar]')!.getBoundingClientRect(), list.getBoundingClientRect()]
            return list.scrollTop > 0 && r.bottom <= b.bottom + 0.5
          }),
        ).toBe(true)
        await low.close()
      })

  // ── Desktop mode ─────────────────────────────────────────────────────────

  for (const style of ['terminal', 'glass'] as const)
    it(`guard: ${style}: Desktop mode on macOS and Linux: the column keeps its width (61) under the window buttons' strip; » and the pictures keep their places slim, slid out and pinned open; the desktop starts clear of the buttons`, async () => {
      for (const os of ['mac', 'linux'] as const) {
        const page = await open({ view: 'server', style, desktop: os })
        const m = await page.evaluate(() => {
          const r = (sel: string): DOMRect => document.querySelector(sel)!.getBoundingClientRect()
          return {
            rail: r('[data-pictures-rail]').width,
            strip: r('[data-desktop-sidebar-top]').bottom,
            tile: r('[data-rail-panel] > [data-nav-tile]').top,
          }
        })
        expect(m.rail, os).toBe(61)
        expect(m.tile, os).toBeGreaterThanOrEqual(m.strip)
        const slim = await pictures(page)
        const left = await pageLeft(page)
        // The desktop starts after the buttons' corner (green button and its gap), past the narrow column.
        const shell = await page.evaluate(() => document.querySelector('[data-desktop-shell]')!.getBoundingClientRect().left)
        expect(left - shell, os).toBeGreaterThanOrEqual(69 + 9 - 0.5)
        await rest(page)
        await settled(page)
        const out = await pictures(page)
        for (const [id, b] of Object.entries(slim)) near(b, out[id], `${os} ${id} slid out`)
        expect(await pageLeft(page)).toBe(left)
        await page.evaluate(() => (window as unknown as { collapse: (on: boolean) => void }).collapse(false))
        await page.waitForTimeout(500)
        const pinned = await pictures(page)
        for (const [id, b] of Object.entries(slim)) near(b, { ...pinned[id], y: pinned[id].y + 36 }, `${os} ${id} pinned open`)
        await page.close()
      }
      const normal = await open({ view: 'server', style })
      expect(await normal.evaluate(() => document.querySelector('[data-pictures-rail]')!.getBoundingClientRect().width)).toBe(61)
      await normal.close()
    })

  // ── The line over Active: right above its pictures slim, over its heading slid out ──

  interface Band { lines: number[]; active: number[]; first: number; held: number[]; pics: Record<string, number>; edge: number; word: number }
  /** What is drawn now: every line over Active that shows, and the pictures. */
  const BAND_NOW = `(() => {
    const y = (e) => Math.round(e.getBoundingClientRect().y * 100) / 100
    const root = document.querySelector('[data-rail-inner]:not([data-picture-flight-still])')
    const clear = (c) => /^(transparent|rgba\\(.*, 0\\))$/.test(c)
    const strong = (e) => { let o = 1; for (let p = e; p && !p.hasAttribute('data-rail-box'); p = p.parentElement) o *= Number(getComputedStyle(p).opacity); return o }
    const bars = Array.from(document.querySelectorAll('[data-active-bar]')).filter((b) => !clear(getComputedStyle(b).borderTopColor) && strong(b) > 0.02)
    const flying = Array.from(document.querySelectorAll('[data-picture-flight-line]')).filter((b) => strong(b) > 0.02)
    const pics = {}
    for (const e of root.querySelectorAll('[data-agents-nav-list] [data-project-id] [data-agent-row-avatar], [data-nav-section-body] [data-project-id] [data-agent-row-avatar]')) {
      const id = e.closest('[data-project-id]').getAttribute('data-project-id')
      pics[id] = y(document.querySelector('[data-picture-flyer="' + id + '"]') ?? e)
    }
    const list = root.querySelector('[data-agents-nav-list]')
    const button = root.querySelector('[data-active-bar] > button')
    return {
      lines: [...bars, ...flying].map(y),
      active: Array.from(root.querySelectorAll('[data-active-avatar]')).map(y),
      first: root.querySelector('[data-active-row]') ? y(root.querySelector('[data-active-row]')) : NaN,
      held: Array.from(root.querySelectorAll('[data-rail-joined-agent]')).map((e) => pics[e.getAttribute('data-rail-joined-agent')]),
      pics,
      edge: list ? Math.round(list.getBoundingClientRect().bottom * 100) / 100 : NaN,
      word: button && getComputedStyle(button).visibility !== 'hidden' ? strong(button) : 0,
    }
  })()`
  const band = (page: Page): Promise<Band> => page.evaluate(BAND_NOW) as Promise<Band>
  /** The slide stopped at `share` of its way; null lets it go on. */
  const stopAt = (page: Page, share: number | null): Promise<void> =>
    page.evaluate(async (share) => {
      const rail = document.querySelector('[data-pictures-rail]')!
      const moving = (): Animation[] => rail.getAnimations({ subtree: true }).filter((a) => Number(a.effect!.getComputedTiming().duration) < 1000)
      if (share === null) return moving().forEach((a) => a.finish())
      for (let i = 0; i < 60 && !document.querySelector('[data-picture-flight]'); i++) await new Promise((r) => requestAnimationFrame(r))
      await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))
      const anims = moving()
      const end = Math.max(...anims.map((a) => Number(a.effect!.getComputedTiming().endTime)))
      for (const a of anims) {
        a.pause()
        a.currentTime = end * share
      }
    }, share)
  const SHARES = Array.from({ length: 41 }, (_, i) => i / 40)
  /** One slide, measured all the way. */
  async function slide(page: Page, out: boolean): Promise<Band[]> {
    if (out) await rest(page, 300)
    else {
      await page.mouse.move(700, 600)
      await page.waitForFunction(() => !document.querySelector('[data-rail-open]'))
    }
    const seen: Band[] = []
    for (const share of SHARES) {
      await stopAt(page, share)
      seen.push(await band(page))
    }
    await stopAt(page, null)
    await settled(page)
    return seen
  }
  /** Drawn once in every picture, and only ever going one way, from `a` to `b`. */
  const glides = (seen: Band[], a: number, b: number): void => {
    const what = JSON.stringify(seen.map((s) => s.lines))
    for (const s of seen) expect(s.lines, what).toHaveLength(1)
    const ys = seen.map((s) => s.lines[0])
    expect(Math.abs(ys[0] - a), what).toBeLessThan(0.6)
    expect(Math.abs(ys.at(-1)! - b), what).toBeLessThan(0.6)
    for (let i = 1; i < ys.length; i++) expect((ys[i] - ys[i - 1]) * Math.sign(b - a), what).toBeGreaterThanOrEqual(-0.05)
    expect(new Set(ys.map(Math.round)).size, what).toBeGreaterThan(4)
  }
  const still = (seen: Band[], from: Band, ids?: string[]): void => {
    for (const s of seen) {
      expect(s.active).toEqual(from.active)
      for (const id of ids ?? []) expect(Math.abs(s.pics[id] - from.pics[id]), `${id}: ${JSON.stringify(seen.map((x) => x.pics[id]))}`).toBeLessThan(0.51)
    }
  }
  const MANY = Array.from({ length: 13 }, (_, i) => `p${i + 1}`)
  const scrollList = (page: Page, top: number): Promise<number> =>
    page.evaluate(async (top) => {
      const list = document.querySelector('[data-rail-inner] [data-agents-nav-list] [data-scroll-edges-list]')!
      list.scrollTop = top
      await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))
      return list.scrollTop
    }, top)

  for (const style of ['terminal', 'glass'] as const)
    for (const [what, active, height] of [['three active', ACTIVE, 800], ['many active', MANY, 800], ['many active in a short window', MANY, 500]] as const)
      it(`guard: ${style}, ${what}: slim, the line stands right above Active's pictures; it glides up over the word and back, once, one way; no picture moves`, async () => {
        const page = await open({ view: 'server', style, active: [...active] })
        await page.setViewportSize({ width: 1200, height })
        await page.waitForTimeout(200)
        const slim = await band(page)
        expect(slim.lines).toHaveLength(1)
        expect(slim.first - slim.lines[0], JSON.stringify(slim)).toBeCloseTo(5, 0)
        expect(Math.abs(slim.edge - slim.lines[0])).toBeLessThan(0.6)
        const ids = Object.keys(slim.pics)
        const out = await slide(page, true)
        const open_ = await band(page)
        expect(slim.lines[0] - open_.lines[0]).toBeCloseTo(26, 0)
        expect(open_.word).toBe(1)
        expect(slim.word).toBe(0)
        glides(out, slim.lines[0], open_.lines[0])
        still([...out, open_], slim, ids)
        const back = await slide(page, false)
        glides(back, open_.lines[0], slim.lines[0])
        still([...back, await band(page)], slim, ids)
        expect((await band(page)).lines).toEqual(slim.lines)
        await page.close()
      })

  it('guard: turned round half way, the line goes back from where it stands, drawn once', async () => {
    const page = await open({ view: 'server', active: ACTIVE })
    const slim = await band(page)
    await rest(page, 300)
    await stopAt(page, 0.08)
    const mid = await band(page)
    expect(mid.lines[0]).toBeLessThan(slim.lines[0] - 2)
    expect(mid.lines[0]).toBeGreaterThan(slim.lines[0] - 25)
    const back = await slide(page, false)
    glides(back, mid.lines[0], slim.lines[0])
    still(back, slim)
    await page.close()
  })

  for (const style of ['terminal', 'glass'] as const)
    it(`guard: ${style}: with the agents as tiles the line glides the same, once, one way; Active's pictures stay`, async () => {
      const page = await open({ view: 'server', style, tiles: true, active: ACTIVE })
      const slim = await band(page)
      const out = await slide(page, true)
      const open_ = await band(page)
      glides(out, slim.lines[0], open_.lines[0])
      still([...out, open_], slim)
      const back = await slide(page, false)
      glides(back, open_.lines[0], slim.lines[0])
      still(back, slim)
      await page.close()
    })

  it('guard: a list scrolled to its end, slid out, stays where it is as it folds, and out again', async () => {
    const page = await open({ view: 'server', active: ACTIVE, agents: 40 })
    await rest(page, 300)
    await settled(page)
    await page.evaluate(() => (window as unknown as { select: (id: string) => void }).select('p38'))
    const top = await scrollList(page, 99999)
    expect(top).toBeGreaterThan(100)
    const from = await band(page)
    const ids = ['p39', 'p38', 'p37']
    const back = await slide(page, false)
    still([...back, await band(page)], from, ids)
    const out = await slide(page, true)
    still([...out, await band(page)], from, ids)
    await page.close()
  })

  for (const style of ['terminal', 'glass'] as const)
    it(`guard: ${style}: one that needs you, held at the list's lower edge, stands still as the line glides`, async () => {
      const page = await open({ view: 'server', style, active: ACTIVE, pins: 12, away: ['p12', 'p13'] })
      await page.setViewportSize({ width: 1200, height: 560 })
      await ask(page, ['p13'])
      await page.waitForTimeout(500)
      const slim = await band(page)
      expect(slim.held).toHaveLength(1)
      // Held: over the pins it would stand under.
      expect(slim.held[0]).toBeLessThan(slim.edge)
      expect(slim.pics.p11).toBeGreaterThan(slim.held[0])
      const out = await slide(page, true)
      for (const s of out) expect(Math.abs(s.held[0] - slim.held[0]), JSON.stringify(out.map((x) => x.held))).toBeLessThan(0.51)
      const back = await slide(page, false)
      for (const s of back) expect(Math.abs(s.held[0] - slim.held[0]), JSON.stringify(back.map((x) => x.held))).toBeLessThan(0.51)
      await page.close()
    })

  it("guard: Active folded: slim, the list has its room and there is no line; slid out, the line and the word are there", async () => {
    const page = await open({ view: 'server', active: ACTIVE, collapsed: false })
    await page.click('[data-active-bar] > button')
    await page.evaluate(() => (window as unknown as { collapse: (on: boolean) => void }).collapse(true))
    await page.mouse.move(700, 600)
    await page.waitForTimeout(900)
    const foot = (): Promise<number> => page.evaluate(() => document.querySelector('[data-rail-inner] [data-server-sidebar] > [data-nav-footer]')!.getBoundingClientRect().top)
    const slim = await band(page)
    expect(slim.lines).toEqual([])
    expect((await foot()) - slim.edge).toBeLessThan(2)
    const out = await slide(page, true)
    for (const s of out) expect(s.lines.length).toBeLessThanOrEqual(1)
    const open_ = await band(page)
    expect(open_).toMatchObject({ word: 1 })
    expect(open_.lines).toHaveLength(1)
    expect((await foot()) - open_.lines[0]).toBeCloseTo(31, 0)
    still(out, slim, ['p0', 'p4'])
    await page.close()
  })

  it('guard: reduced motion: the line is at its new place at once, drawn once', async () => {
    const page = await open({ view: 'server', active: ACTIVE, reduced: true })
    const slim = await band(page)
    const out = await slide(page, true)
    for (const s of out) expect(s.lines.map((y) => Math.round(slim.lines[0] - y))).toEqual([26])
    await page.close()
  })

  // ── Active's rows as the nav's own; the held block's fades; the foot as Home's ──

  for (const style of ['terminal', 'glass'] as const)
    for (const light of [false, true])
      for (const slid of [false, true])
        it(`guard: ${style}, ${light ? 'light' : 'dark'}, ${slid ? 'slid out' : 'kept open'}: Active's selected and hovered rows run from edge to edge in the pinned rows' own colours`, async () => {
          const page = await open({ view: 'server', style, light, active: ACTIVE, collapsed: slid })
          if (slid) {
            await rest(page, 300)
            await settled(page)
          }
          const row = (sel: string): Promise<{ x: number; right: number; fill: string }> =>
            page.evaluate((sel) => {
              const el = document.querySelector(sel)!
              const r = el.getBoundingClientRect()
              return { x: r.x, right: r.right, fill: getComputedStyle(el).backgroundColor }
            }, sel)
          const NAV = '[data-server-sidebar] [data-nav-row][data-project-id="ID"] [data-agent-row]'
          const pin = await row(NAV.replace('ID', 'p1'))
          expect(await row('[data-active-row="p1"]')).toEqual(pin)
          expect(pin.fill).not.toBe('rgba(0, 0, 0, 0)')
          const hovered = async (sel: string): Promise<unknown> => {
            await page.hover(sel)
            await page.waitForTimeout(300)
            return row(sel)
          }
          const over = (await hovered(NAV.replace('ID', 'p2'))) as { fill: string }
          expect(over.fill).not.toBe('rgba(0, 0, 0, 0)')
          expect(await hovered('[data-active-row="p2"]')).toEqual(over)
          await page.close()
        })

  /** The held block's fades (px), and how much of a row it cuts at each end is beneath it. */
  const fades = (page: Page): Promise<{ drawn: number[]; under: number[] }> =>
    page.evaluate(() => {
      const block = document.querySelector('[data-rail-inner]:not([data-picture-flight-still]) [data-rail-joined]')!
      const b = block.getBoundingClientRect()
      const rows = Array.from(block.closest('[data-scroll-edges-list]')!.querySelectorAll('[data-nav-row]')).filter((e) => !block.contains(e)).map((e) => e.getBoundingClientRect())
      const cut = (y: number, way: 1 | -1): number => Math.max(0, ...rows.filter((r) => r.top < y - 0.5 && r.bottom > y + 0.5).map((r) => (way === 1 ? r.bottom - y : y - r.top)))
      return { drawn: ['::before', '::after'].map((p) => parseFloat(getComputedStyle(block, p).height)), under: [cut(b.top, 1), cut(b.bottom, -1)] }
    })
  for (const style of ['terminal', 'glass'] as const)
    for (const light of [false, true]) it(`guard: ${style}, ${light ? 'light' : 'dark'}: rows that run on under a held "Needs you" fade towards it, at both ends, slim and slid out; where none does, there is no fade`, async () => {
      const page = await open({ view: 'server', style, light, active: ACTIVE, pins: 10, away: ['p13'] })
      await page.setViewportSize({ width: 1200, height: 560 })
      await ask(page, ['p13'])
      await page.waitForTimeout(500)
      for (const slid of [false, true]) {
        if (slid) {
          await rest(page, 300)
          await settled(page)
        }
        const seen: number[][] = []
        for (const top of [0, 60, 120, 180, 240, 300, 360, 420, 99999]) {
          await scrollList(page, top)
          await page.waitForTimeout(60)
          const f = await fades(page)
          seen.push(f.drawn)
          // A row cut by an end is faded there, all of the fade once enough of it is beneath.
          f.under.forEach((by, i) => by > 1 && expect(f.drawn[i], JSON.stringify([slid, top, f])).toBeGreaterThanOrEqual(Math.min(20, i === 0 ? by : 1) - 0.6))
        }
        // Held at the lower edge, over pins; at the upper one, over the group's.
        expect(seen[0], JSON.stringify(seen)).toEqual([20, 20])
        // Where it stands in its own place, nothing is beneath it.
        await page.evaluate(() => {
          const list = document.querySelector('[data-rail-inner] [data-agents-nav-list] [data-scroll-edges-list]')!
          const block = list.querySelector('[data-rail-joined]')!
          list.scrollTop = block.previousElementSibling!.getBoundingClientRect().bottom - list.getBoundingClientRect().top + list.scrollTop - 80
        })
        await page.waitForTimeout(60)
        expect((await fades(page)).drawn).toEqual([0, 0])
        await scrollList(page, 0)
      }
      await page.close()
    })

  it('guard: kept open: more pins than fit fade at the ends they run on past; fewer have no fade', async () => {
    const edges = (page: Page): Promise<Array<string | undefined>> =>
      page.evaluate(() => {
        const f = document.querySelector('[data-nav-section-body] [data-scroll-edges]') as HTMLElement | null
        return [f?.dataset.edgeTop, f?.dataset.edgeBottom, f ? String(f.getBoundingClientRect().height) : undefined]
      })
    const page = await open({ view: 'server', pins: 12, collapsed: false })
    expect(await edges(page)).toEqual(['0', '1', '360'])
    await page.evaluate(() => (document.querySelector('[data-nav-section-body] [data-scroll-edges-list]')!.scrollTop = 99999))
    await page.waitForTimeout(100)
    expect(await edges(page)).toEqual(['1', '0', '360'])
    await page.close()
    const few = await open({ view: 'server', pins: 4, collapsed: false })
    expect(await edges(few)).toEqual([undefined, undefined, undefined])
    await few.close()
  })

  for (const style of ['terminal', 'glass'] as const)
    it(`guard: ${style}: search and + go the same way in the Server view as in Home, slim, all through the slide and slid out`, async () => {
      const foot = async (view: 'home' | 'server'): Promise<unknown[]> => {
        const page = await open({ view, style, active: view === 'server' ? ACTIVE : [] })
        const read = (): Promise<unknown> =>
          page.evaluate(() => {
            const inner = document.querySelector('[data-rail-inner]:not([data-picture-flight-still])')!
            const at = (e: Element): number[] => {
              const b = e.getBoundingClientRect()
              return [b.x, b.y, b.width, b.height].map((v) => Math.round(v * 10) / 10)
            }
            const there = (sel: string): Element[] => Array.from(inner.querySelectorAll(sel)).filter((e) => getComputedStyle(e).visibility !== 'hidden')
            return {
              flying: ['search', 'add'].map((p) => document.querySelector(`[data-picture-flyer="part:${p}"]`)).map((e) => e && at(e)),
              parts: there('[data-rail-part="search"], [data-rail-part="add"]').map(at),
              field: there('[data-home-palette-field]').map((e) => getComputedStyle(e).clipPath),
            }
          })
        const seen = [await read()]
        await rest(page, 300)
        for (const share of [0, 0.1, 0.25, 0.4, 0.5, 0.6, 0.75, 0.9, 1]) {
          await stopAt(page, share)
          seen.push(await read())
        }
        await stopAt(page, null)
        await settled(page)
        seen.push(await read())
        await page.close()
        return seen
      }
      const home = await foot('home')
      expect(home[0]).toMatchObject({ parts: [expect.any(Array), expect.any(Array)] })
      expect(await foot('server')).toEqual(home)
    })
})
