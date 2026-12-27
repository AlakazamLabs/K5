// The dock's menus on REAL boxes, in a real engine (dock-menus.wktest.ts:
// WebKit, the Mac app's; the .chromium twin: Chromium, the Windows app's):
// the live dock and the app's own right-click menu, with the app's
// stylesheet. jsdom has no layout, so only a browser shows where they are.
//
//   - A right-click on an app opens its menu just above its button, in the
//     middle over it, whole inside the window, at 100, 150 and 200 % app zoom.
//   - At the button's left edge so does the + with "New + menu" off (the earlier list; the panel has
//     its own checks, plus-menu-panel.checks.ts).
//   - Every unhandled error or console error on the page fails the case.
//
// CHROMIUM_PATH runs the Chromium twin in another build of Chrome.

import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, resolve } from 'node:path'
import { build, type Plugin } from 'esbuild'
import { chromium, webkit, type Browser, type Page } from 'playwright'
import { compile } from 'tailwindcss'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'

const require = createRequire(import.meta.url)
const here = resolve(__dirname)
const renderer = resolve(__dirname, '../..')

/** What the dock and its menus read from the app, held still. The dock, its
 *  model, the earlier + list, the menu, its store and the zoom are the real
 *  ones. */
const STUBS: Record<string, string> = {
  '@/lib/tip': `export const useTip = () => (t) => t ?? undefined`,
  '@/lib/browser-overlay': `export const useBrowserOverlay = () => {}`,
  '@/stores/desktop-stacking': `const s = { focused: null, order: [] }; export const useDesktopStack = () => s`,
  './useDesktopSessions': `const s = { hiddenIds: new Set() }; export const useDesktopSessions = () => s`,
  '@/lib/desktop-mode/desktop-sessions': `export const withoutHiddenTabs = (tabs) => tabs`,
  './useDockChatNeedsYou': `export const useDockChatNeedsYou = () => false`,
  '@/lib/desktop-mode/dock-actions': `
    export const focusedTabId = (s) => s.activeTabId
    export const desktopDockActions = () => ({ activate() {}, showWindow() {}, minimiseAll() {} })
  `,
  // The panel has its own page; here the + opens the earlier list.
  './PlusMenuPanel': `export const PlusMenuPanel = () => null`,
  './plus-menu-actions': `
    export const plusGates = () => ({ canSandbox: false, mobile: true, desktop: false })
    export const plusChords = () => ({ terminal: '⌘T', newFile: '⌘N', defaultAgent: '⇧⌘T', mobile: null })
    export const defaultPresetIdForCwd = () => null
    export const runPlusPick = async () => {}
  `,
  '@/lib/press': `export const signInMark = () => ''; export const onSignInMark = () => () => {}; export const takePress = (room, at) => ({ scope: room.scope, label: 'this computer', cwd: at.cwd, group: at.group, gone: () => null, onGone: () => () => {} })`,
  '@/kessel/server-scope': `export const reportedSupports = () => false; export const scopeMayWrite = () => true`,
  '@/lib/blank-file': `export const makeBlankFile = async () => ({ ok: true, path: '/' })`,
  '@/stores/git-changes': `export const cachedChangesMenuState = () => 'changes'; export const probeChangesMenuState = () => new Promise(() => {})`,
  '@/stores/presets': `
    const state = { presetsLoaded: true, presets: ['One', 'Two'].map((label, i) => ({ id: 'p' + i, label, command: 'x', icon: null, enabled: 1, sortOrder: i, isBuiltIn: 1, createdAt: 1 })) }
    export const usePresetsStore = { getState: () => state }
  `,
  '@/stores/toast': `export const useToastStore = { getState: () => ({ addToast() {} }) }`,
  '@/components/AgentIcon/AgentIcon': `export default () => null`,
  './usePinnedApps': `const none = new Map(); export const usePinnedApps = () => none`,
  '@/stores/app-bar-pins': `const s = { pins: ['terminal'], setPinned() {} }; export const useAppBarPins = () => s; export const canPin = () => true`,
  '@/lib/is-web': `export const isWebClient = () => false`,
}

const appPaths: Plugin = {
  name: 'dock-menus-page',
  setup(b) {
    b.onResolve({ filter: /.*/ }, (args) => (args.path in STUBS ? { path: args.path, namespace: 'stub' } : undefined))
    b.onLoad({ filter: /.*/, namespace: 'stub' }, (args) => ({ contents: STUBS[args.path], loader: 'js', resolveDir: here }))
    // `@/…` and `@shared/…`, as in the app's Vite config.
    b.onResolve({ filter: /^@\// }, (args) => b.resolve(`./${args.path.slice(2)}`, { resolveDir: renderer, kind: args.kind }))
    b.onResolve({ filter: /^@shared\// }, (args) => b.resolve(`./${args.path.slice(8)}`, { resolveDir: resolve(renderer, '../shared'), kind: args.kind }))
  },
}

export async function dockMenusBundle(): Promise<{ js: string; sources: string[] }> {
  const entry = `
    import { createElement as h, Fragment } from 'react'
    import { createRoot } from 'react-dom/client'
    import { flushSync } from 'react-dom'
    import { create } from 'zustand'
    import { DesktopDock } from './DesktopDock'
    import ContextMenu from '@/components/ContextMenu/ContextMenu'
    import { applyAppZoomToDocument } from '@/lib/app-zoom'

    const tab = (id, type, title) => ({ id, title, isSystemAgent: false, mosaicTree: null, paneGroups: new Map([['g', { items: [{ type, data: {} }], activeItemIndex: 0 }]]) })
    const tabs = create(() => ({ tabs: [tab('t1', 'terminal', 'build'), tab('t2', 'terminal', 'tests'), tab('t3', 'browser', 'docs')], extraGroups: [], activeTabId: 't1', activeWorkspaceKey: 'p:w' }))
    const room = { key: 'primary', readOnly: false, roomId: () => 'primary', cwd: () => '/ws', scope: { id: 'primary', hostKey: 'local', connectionKey: 'local' }, tabs }
    const at = (x) => ({ r: [x, 0, 0.4, 0.4], slot: null, min: false })
    const state = { v: 1, windows: { t1: at(0), t2: at(0.5), t3: at(0.2) }, dockPinned: true }
    const none = () => {}
    window.mountDock = (zoom) => {
      window.__k2Zoom = zoom
      applyAppZoomToDocument(zoom)
      flushSync(() =>
        createRoot(document.getElementById('root')).render(
          h(Fragment, null, h(DesktopDock, { room, storeKey: 'primary|p:w', state, shown: true, motion: 'none', dockRef: { current: null }, onKeepShown: none, onMenu: none, onEscape: none }), h(ContextMenu)),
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

/** The dock at the window's foot; its own look isn't what is checked. The
 *  app's stylesheet, added after this one, gives #root the whole window
 *  (width and height 100%): here it is a strip at the foot, so the stronger
 *  selector puts its height back to its content. */
const PAGE = `<!doctype html><html data-style="terminal"><head><style>
  html, body { height: 100%; margin: 0 }
  html body > #root { position: fixed; left: 0; right: 0; top: auto; bottom: 4px; height: auto; display: flex; justify-content: center }
  #root nav { display: flex }
  #root nav button { width: 40px; height: 40px }
</style></head><body><div id="root"></div></body></html>`

interface Box {
  left: number
  top: number
  right: number
  bottom: number
}

/** The menu's rows are counted, not measured, when it is placed: the gap to
 *  the button may be a little more than the 6 px meant (CSS px). */
const MOST_GAP = 40

export function dockMenusSuite(engine: 'chromium' | 'webkit'): void {
  describe(`the dock's menus on real boxes (${engine})`, () => {
    let browser: Browser
    let js: string
    let css: string
    beforeAll(async () => {
      const exe = process.env.CHROMIUM_PATH
      browser =
        engine === 'chromium'
          ? await chromium.launch({ chromiumSandbox: true, ...(exe ? { executablePath: exe } : { channel: 'chromium' }), args: ['--window-size=1280,1000', '--hide-scrollbars'] })
          : await webkit.launch()
      const b = await dockMenusBundle()
      js = b.js
      css = await appCss(b.sources)
    }, 120_000)
    afterAll(async () => browser?.close())

    // Tall enough that the longest list fits above the dock at 200 %.
    async function open(zoom: number): Promise<{ page: Page; errors: string[] }> {
      const page = await (await browser.newContext({ viewport: { width: 1280, height: 1000 } })).newPage()
      const errors: string[] = []
      page.on('pageerror', (e) => errors.push(String(e)))
      page.on('console', (m) => {
        if (m.type() === 'error') errors.push(`console: ${m.text()}`)
      })
      // Its own address, so the switch has storage to be read from.
      await page.route('http://dock-menus.test/', (r) => r.fulfill({ body: PAGE, contentType: 'text/html' }))
      await page.goto('http://dock-menus.test/')
      // As text, not markup: the sheet may hold a "</style>" in a string.
      await page.addStyleTag({ content: css })
      await page.addScriptTag({ content: js })
      await page.evaluate((z) => {
        localStorage.setItem('k2.plusMenu.panel', '0')
        ;(window as unknown as { mountDock(z: number): void }).mountDock(z)
      }, zoom)
      return { page, errors }
    }

    /** The open menu and `button`, both as this engine reports boxes. */
    async function seen(page: Page, button: string): Promise<{ menu: Box; button: Box; window: { width: number; height: number } }> {
      await page.waitForSelector('[data-context-menu]')
      // Its opening motion is over.
      await page.waitForTimeout(300)
      return page.evaluate((sel) => {
        const box = (el: Element): Box => {
          const r = el.getBoundingClientRect()
          return { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
        }
        return { menu: box(document.querySelector('[data-context-menu]')!), button: box(document.querySelector(sel)!), window: { width: window.innerWidth, height: window.innerHeight } }
      }, button)
    }

    for (const zoom of [1, 1.5, 2])
      for (const [what, button, press] of [
        ['an app’s menu', '[data-dock-app="terminal"]', 'right'],
        ['the last app’s menu', '[data-dock-app="browser"]', 'right'],
        ['the earlier + list', '[data-dock-plus]', 'left'],
      ] as const)
        it(`guard: at ${zoom * 100} %, ${what} opens just above its button, whole inside the window`, async () => {
          const { page, errors } = await open(zoom)
          await page.locator(button).click({ button: press })
          const s = await seen(page, button)
          const at = JSON.stringify(s)
          expect(s.menu.bottom, at).toBeLessThanOrEqual(s.button.top + 0.5)
          expect(s.button.top - s.menu.bottom, at).toBeLessThanOrEqual(MOST_GAP * zoom)
          const [menuAt, buttonAt] = press === 'right' ? [(s.menu.left + s.menu.right) / 2, (s.button.left + s.button.right) / 2] : [s.menu.left, s.button.left]
          expect(Math.abs(menuAt - buttonAt), at).toBeLessThanOrEqual(1.5 * zoom)
          expect(s.menu.top, at).toBeGreaterThanOrEqual(0)
          expect(s.menu.left, at).toBeGreaterThanOrEqual(0)
          expect(s.menu.right, at).toBeLessThanOrEqual(s.window.width + 0.5)
          expect(errors).toEqual([])
          await page.close()
        }, 60_000)
  })
}
