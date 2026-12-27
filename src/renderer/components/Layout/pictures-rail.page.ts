// The collapsed sidebar's page on real boxes, for the browser checks: the live
// Layout with the app's own sidebars in it (the Server view's list and tiles,
// Home's list and tiles), their stylesheets and tokens, in both Styles. Shared
// by pictures-rail.chromium.wktest.ts and the status marks' checks
// (status-marks.checks.ts), in either engine.

import { readFileSync, readdirSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, join, resolve } from 'node:path'
import { build, type Plugin } from 'esbuild'
import type { Browser, Page } from 'playwright'
import { compile } from 'tailwindcss'
import { expect } from 'vitest'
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
  // A terminal of these agents waits on you now.
  window.needs = (ids) => {
    __seedActivityForTests(here(), { workspaces: Array.from({ length: 14 }, (_, i) => 'p' + i).map((id) => ({ projectId: id, workspacePath: null, display: ids.includes(id) ? 'waiting' : 'idle', counts: { ...counts, waiting: ids.includes(id) ? 1 : 0 }, since: null })) })
    useUnreadStore.setState({ byKey: {}, total: 0, waitingTotal: 0, loaded: true })
  }
  window.active = () => useProjectsStore.getState().activeProjectId
  window.page = (p) => usePageViewStore.getState().setPage(p)
  window.colour = (id, c) => useProjectsStore.setState((s) => ({ projects: s.projects.map((p) => (p.id === id ? { ...p, color: c } : p)) }))
  // Only cards of these agents wait on you (in their Threads); no terminal waits.
  window.cards = (ids) => {
    __seedActivityForTests(here(), { workspaces: Array.from({ length: 14 }, (_, i) => 'p' + i).map((id) => ({ projectId: id, workspacePath: null, display: 'idle', counts: { ...counts, idle: 1 }, since: null })) })
    const byKey = Object.fromEntries(ids.map((id) => ['thread:c-' + id, { kind: 'thread', id: 'c-' + id, projectId: id, lastReadSeq: 1, lastSeq: 2, unread: 1, waiting: 1, muted: false, mutedUntil: null }]))
    useUnreadStore.setState({ byKey, total: ids.length, waitingTotal: ids.length, loaded: true })
  }
  // Every status at once, one agent each (the status marks' checks): p0 needs
  // you, p1 working, p2 monitoring, p3 failed and p4 done (not viewed), p5
  // working, p6 no update, p7 idle with its session running (live), the rest idle.
  window.seedStates = () => {
    const display = { p0: 'waiting', p1: 'working', p2: 'monitoring', p5: 'working', p6: 'unverifiable' }
    const at = Date.now() - 60000
    const unseen = (id, outcome) => ['s-' + id, { at, agentName: 'agent ' + id.slice(1), projectId: id, workspacePath: null, outcome }]
    __seedActivityForTests(here(), {
      workspaces: Array.from({ length: 14 }, (_, i) => 'p' + i).map((id) => ({ projectId: id, workspacePath: null, display: display[id] ?? 'idle', counts: { ...counts, [display[id] ?? 'idle']: 1 }, since: null, busy: display[id] === 'working' ? 1 : 0, ...(id === 'p7' ? { live: 1 } : {}) })),
      unseenDone: new Map([unseen('p3', 'failure'), unseen('p4', 'success')]),
    })
  }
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
    window.elsewhere = () => useHomesStore.setState((s) => ({ homes: s.homes.map((g) => g.id === 'g' ? { ...g, rows: [{ address: 'ledger::harbor.example.invalid', workspaceId: 'r1', label: 'ledger', pinOrder: 'a' }, ...g.rows] } : g) }))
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

export async function bundle(): Promise<string> {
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

/** The app's stylesheet for the parts drawn here: every class word in their
 *  sources, as Tailwind's own scan would find them. */
export async function appCss(): Promise<string> {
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


/** A page with the sidebar as the app draws it, in the look asked for. */
export interface Opts { view: 'server' | 'home'; tiles?: boolean; style?: 'terminal' | 'glass'; light?: boolean; pins?: number; agents?: number; reduced?: boolean; collapsed?: boolean; desktop?: 'mac' | 'linux'; away?: string[]; active?: string[]; groups?: number }
export async function openRailPage(browser: Browser, script: string, css: string, o: Opts): Promise<Page> {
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
