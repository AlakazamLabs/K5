// The + panel on REAL boxes, in a real engine (PlusMenuPanel.wktest.ts:
// WebKit, the Mac app's; the .chromium twin: Chromium, the Windows app's):
// the live panel, its stylesheet
// (the app's Tailwind build of the classes it uses, and the theme tokens) and
// the real anchored-menu placement. jsdom has no layout, so only a browser
// can show where the panel sits, that it stays inside the window at the
// smallest window and the largest zoom, and that its list scrolls inside it.
//
//   - From the tab bar's +, the panel hangs under the +; from the Desktop
//     dock's +, it stands above it.
//   - At 800×600, and at 150 % app zoom (about 533×400 CSS px), the panel's
//     box is inside the window, its height is capped, and the list scrolls
//     inside the panel.
//   - Narrower than the three columns (Agents, Apps, New file) need side by
//     side: one scrolling column, the search field staying at the top.
//   - Esc closes it and focus goes back to the +.
//   - The tour's new-tab step: with the panel open, its one-line bar stays
//     inside the window and never covers the panel's first row, both by the
//     tour's own placement with a stand-in bar and with the real callout.
//   - In Terminal and in Glass (whose menus grow open from 0.96), at 100 % and
//     150 %: with the server's cores coming late, every extension, the ⌘N
//     label and the Beta tag stay inside the panel; at 1440×900 nothing is
//     cut; a letter typed while the panel is still growing holds the size it
//     has at rest, to the pixel.
//   - Every unhandled error or console error on the page fails the case at
//     once, with its words.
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

/** What the panel reads from the app, held still. The panel, its model, the
 *  anchored-menu placement, the search field, the tags and the zoom helpers
 *  are the real ones. A pick is only written down. */
const STUBS: Record<string, string> = {
  '@/lib/tip': `export const useTip = () => (t) => t ?? undefined`,
  '@/lib/browser-overlay': `export const useBrowserOverlay = () => {}`,
  '@/contexts/KeptPageContext': `export const useCloseWhenPageHidden = () => {}`,
  '@/components/Settings/controls/SettingControls': `export const menuLayerForTrigger = () => 400`,
  '@/stores/git-changes': `export const cachedChangesMenuState = () => 'changes'; export const probeChangesMenuState = () => new Promise(() => {})`,
  '@/components/AgentIcon/AgentIcon': `export default () => null`,
  '@/lib/desktop-chrome': `export const isMacPlatform = () => true`,
  '@/components/icons/feature-icons': `
    import { createElement as h } from 'react'
    const g = () => h('svg', { width: 14, height: 14, 'aria-hidden': true })
    export const FEATURE_ICONS = { terminal: g, browser: g, design: g, board: g, mobile: g, changes: g }
  `,
  './plus-menu-actions': `export const runPlusPick = async (_room, id) => { window.picked = id }`,
  '@/lib/open-settings-page': `export const openSettingsPage = async () => {}`,
  // The New file column with every shipped kind, nothing made, no marks. A
  // page may start it "early" (the kinds that need their core missing, as
  // before the server's cores have come) and bring them in "late", with the
  // people marks, as the cores answer.
  './useNewFiles': `
    import { useSyncExternalStore } from 'react'
    import { DOC_KINDS } from '@/lib/doc-kinds'
    const subs = new Set()
    let state = { kinds: DOC_KINDS, marks: false }
    const set = (next) => { state = next; subs.forEach((f) => f()) }
    window.__plusFiles = {
      early: () => set({ kinds: DOC_KINDS.filter((k) => !k.needsCore), marks: false }),
      late: () => set({ kinds: DOC_KINDS, marks: true }),
    }
    const subscribe = (f) => { subs.add(f); return () => subs.delete(f) }
    export const useNewFiles = () => {
      const now = useSyncExternalStore(subscribe, () => state)
      return { newFiles: { kinds: now.kinds, multiplayer: () => now.marks }, busy: null, failure: null, notice: null, make: async () => {} }
    }
  `,
}

const appPaths: Plugin = {
  name: 'plus-menu-page',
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
    import { flushSync } from 'react-dom'
    import { PlusMenuPanel } from './PlusMenuPanel'
    import { applyAppZoomToDocument, clientRectToCss, cssViewport } from '@/lib/app-zoom'
    import { boundsOf, clampHole, grow, holeBoxes, placeCompactBar, RING_OUTSET } from '@/lib/tours/hole'
    import { TOUR_UI_COPY, TOUR_WORKSPACE_COPY } from '@/lib/tours/copy'
    import { TourCallout } from '@/components/Tour/TourCallout'
    import { testPress, testRoom } from './plus-menu-test-room'

    // Twenty-four agents, so the list is taller than the smallest window at 100 %.
    const presets = Array.from({ length: 24 }, (_, i) => ({ id: 'agent-' + i, label: 'Agent ' + (i + 1), command: 'agent' + i, icon: null, enabled: 1, sortOrder: i, isBuiltIn: 1, createdAt: 1 }))
    // The room as the panel reads it (typed in plus-menu-test-room.ts).
    const room = testRoom
    const gates = { canSandbox: true, mobile: true, desktop: true, board: true }
    const chords = { terminal: '⌘T', newFile: '⌘N', defaultAgent: '⇧⌘T', mobile: '⇧⌘M' }
    const drawer = [{ id: 'app:files', label: 'Files' }, { id: 'app:agent', label: 'Agent' }, { id: 'app:history', label: 'History' }, { id: 'app:workspace', label: 'Workspace' }]
    let root = null
    let tourRoot = null

    const box = (el) => {
      const r = clientRectToCss(el.getBoundingClientRect())
      return { left: r.left, top: r.top, width: r.width, height: r.height }
    }

    window.k = {
      zoom(z) {
        window.__k2Zoom = z
        applyAppZoomToDocument(z)
      },
      // The look: Glass grows a frost menu open from 0.96 (k2-menu-grow).
      look(name) {
        document.documentElement.setAttribute('data-style', name)
      },
      // Light or dark in the look set now, with the palette the app pairs
      // with it (Terminal: Paper / Charcoal; Glass: Veil / Obsidian).
      scheme(name) {
        const html = document.documentElement
        const glass = html.getAttribute('data-style') === 'glass'
        html.setAttribute('data-scheme', name)
        html.setAttribute('data-palette', name === 'light' ? (glass ? 'veil' : 'paper') : glass ? 'obsidian' : 'charcoal')
      },
      // The keyboard's marked row: its edge, its fill and what lies under it,
      // and whether its words take the primary colour.
      keyed() {
        const row = document.querySelector('[data-plus-keyed]')
        if (!row) return null
        // The row eases its band and words in (transition-colors): read them
        // as they end, not as they start.
        for (const a of row.getAnimations()) a.finish()
        const cs = getComputedStyle(row)
        const probe = document.createElement('span')
        probe.style.color = 'var(--color-text-primary)'
        row.appendChild(probe)
        const primary = getComputedStyle(probe).color
        probe.remove()
        const panel = document.querySelector('[data-plus-menu]')
        return {
          id: row.getAttribute('data-plus-item'),
          chamfer: row.getAttribute('data-k2-chamfer'),
          shadow: cs.boxShadow,
          fill: cs.backgroundColor,
          panel: getComputedStyle(panel).backgroundColor,
          canvas: getComputedStyle(document.body).backgroundColor,
          color: cs.color,
          primary,
        }
      },
      early() {
        window.__plusFiles.early()
      },
      late() {
        flushSync(() => window.__plusFiles.late())
      },
      // Hold the panel's open animation at a moment of it (Glass), or let it end.
      growAt(ms) {
        const panel = document.querySelector('[data-plus-menu]')
        const anims = panel.getAnimations()
        for (const a of anims) { a.pause(); a.currentTime = ms }
        return { animations: anims.length, scale: getComputedStyle(panel).scale }
      },
      growEnd() {
        for (const a of document.querySelector('[data-plus-menu]').getAnimations()) a.finish()
      },
      // What must stay whole in the New file column: each extension shown on
      // its row's line (not wrapped out of sight), the ⌘N label and the Beta
      // tag, all inside the panel's box. Returns what isn't.
      wholeFiles() {
        const panel = document.querySelector('[data-plus-menu]')
        const p = box(panel)
        const right = p.left + p.width + 0.5
        const out = []
        const col = panel.querySelector('[data-plus-column="files"]')
        for (const el of col.querySelectorAll('[data-plus-ext], [data-plus-heading-shortcut]')) {
          const b = box(el)
          if (b.left + b.width > right) out.push('past the edge: ' + el.textContent)
          const line = el.closest('[data-plus-giveway]')
          if (line && b.top > box(line).top + 2) out.push('wrapped out of sight: ' + el.textContent)
        }
        for (const el of col.querySelectorAll('[data-plus-item] > *')) {
          if (!/^beta$/i.test(el.textContent.trim())) continue
          const b = box(el)
          if (b.left + b.width > right) out.push('past the edge: Beta')
        }
        return out
      },
      open(from) {
        const anchor = document.querySelector(from === 'dock' ? '[data-dock-plus]' : '[data-tab-add]')
        if (!root) root = createRoot(document.getElementById('panel-root'))
        window.__plusClosed = false
        flushSync(() =>
          root.render(
            h(PlusMenuPanel, {
              room,
              press: testPress,
              anchor,
              target: { group: 0, cwd: '/ws' },
              presets,
              defaultPresetId: 'agent-0',
              gates,
              chords,
              extraApps: from === 'dock' ? drawer : undefined,
              altAtOpen: false,
              prefer: from === 'dock' ? 'up' : 'down',
              onClose() {
                window.__plusClosed = true
                root.render(null)
              },
            }),
          ),
        )
      },
      // CSS px at any zoom, as the app places things: the boxes and the window.
      seen(from) {
        const panel = document.querySelector('[data-plus-menu]')
        const plus = document.querySelector(from === 'dock' ? '[data-dock-plus]' : '[data-tab-add]')
        if (!panel) return null
        const pb = box(panel)
        const ab = box(plus)
        const p = { left: pb.left, top: pb.top, right: pb.left + pb.width, bottom: pb.top + pb.height, height: pb.height }
        const a = { top: ab.top, bottom: ab.top + ab.height }
        const body = panel.querySelector('[data-plus-body]')
        return {
          panel: { left: p.left, top: p.top, right: p.right, bottom: p.bottom, height: p.height },
          plus: { top: a.top, bottom: a.bottom },
          window: cssViewport(),
          layout: panel.getAttribute('data-plus-layout'),
          columns: Array.from(panel.querySelectorAll('[data-plus-column]')).map((c) => c.getAttribute('data-plus-column')),
          files: (() => {
            const col = panel.querySelector('[data-plus-column="files"]')
            if (!col) return null
            const b = box(col)
            return { left: b.left, top: b.top, right: b.left + b.width, bottom: b.top + b.height }
          })(),
          search: (() => {
            const b = box(panel.querySelector('input'))
            return { top: b.top }
          })(),
          body: { scroll: body.scrollHeight, client: body.clientHeight, overflowY: getComputedStyle(body).overflowY },
          focusInSearch: document.activeElement === panel.querySelector('input'),
        }
      },
      // Every New file row's name, whole or cut.
      namesCut() {
        return Array.from(document.querySelectorAll('[data-plus-column="files"] [data-plus-name]'))
          .filter((n) => n.scrollWidth > n.clientWidth)
          .map((n) => n.textContent)
      },
      // The field's place and the panel's size, in CSS px.
      frame() {
        const panel = document.querySelector('[data-plus-menu]')
        const f = box(panel.querySelector('input'))
        const p = box(panel)
        return { fieldTop: Math.round(f.top), fieldLeft: Math.round(f.left), width: Math.round(p.width), height: Math.round(p.height) }
      },
      // Type into the search field as a person would (React sees the change).
      type(text) {
        const input = document.querySelector('[data-plus-menu] input')
        const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set
        set.call(input, text)
        input.dispatchEvent(new Event('input', { bubbles: true }))
      },
      // The focus ring on what holds focus: its outline and shadow, and the
      // ring a data-k2-focus control draws on its ::after (a shadow, or in
      // Terminal a cut frame painted as a background).
      ring() {
        const el = document.activeElement
        const cs = getComputedStyle(el)
        const after = getComputedStyle(el, '::after')
        const afterRing = after.content !== 'none' && (after.boxShadow !== 'none' || (after.backgroundColor !== 'rgba(0, 0, 0, 0)' && after.backgroundColor !== 'transparent'))
        return { tag: el.tagName, outline: cs.outlineStyle === 'none' ? 'none' : cs.outlineWidth, shadow: cs.boxShadow, afterRing }
      },
      // The search field's cut and its edge colour (Terminal draws the edge on
      // the cut from --k2-ch-edge).
      fieldEdge() {
        const input = document.querySelector('[data-plus-menu] input')
        const cs = getComputedStyle(input)
        return { chamfer: input.getAttribute('data-k2-chamfer'), edge: cs.getPropertyValue('--k2-ch-edge').trim(), border: cs.borderTopColor, focused: document.activeElement === input }
      },
      focusIsPlus(from) {
        return document.activeElement === document.querySelector(from === 'dock' ? '[data-dock-plus]' : '[data-tab-add]')
      },
      // Where the tour's one-line bar goes with the panel open, by the
      // tour's own placement: the ring around the + and the panel, the top
      // bar kept clear. The bar's size is measured from a stand-in drawn
      // with the bar's own classes and words (the step count, the sentence,
      // Back and Next).
      tourBar() {
        const panel = document.querySelector('[data-plus-menu]')
        const plus = document.querySelector('[data-tab-add]')
        const vp = cssViewport()
        const pieces = holeBoxes(box(plus), box(panel)).map((b) => clampHole(b, vp))
        const bar = document.getElementById('tour-bar')
        bar.querySelector('[data-line]').textContent = TOUR_UI_COPY.closeOrNext
        const size = box(bar)
        const keepClear = [box(document.querySelector('[data-chrome="bar"]'))]
        const at = placeCompactBar(pieces, vp, { width: size.width, height: size.height }, { keepClear })
        const first = box(panel.querySelector('[data-plus-item]'))
        return { at: { left: at.left, top: at.top, width: size.width, height: size.height }, first, viewport: vp }
      },
      // The real callout of the new-tab step, with the panel open: the ring
      // built as the tour's layer builds it (the hole around the + and the
      // panel, each pulled in from the window's edges, grown by the ring).
      mountTour() {
        const panel = document.querySelector('[data-plus-menu]')
        const plus = document.querySelector('[data-tab-add]')
        const vp = cssViewport()
        const pieces = holeBoxes(box(plus), box(panel))
          .map((b) => clampHole(b, vp))
          .filter((b) => b.width > 0 && b.height > 0)
          .map((b) => grow(b, RING_OUTSET))
        const ring = boundsOf(pieces)
        if (!tourRoot) tourRoot = createRoot(document.getElementById('tour-root'))
        const none = () => {}
        flushSync(() =>
          tourRoot.render(
            h(TourCallout, {
              copy: TOUR_WORKSPACE_COPY.newTab,
              compactLine: TOUR_WORKSPACE_COPY.newTabCompact,
              n: 7,
              of: 13,
              primary: true,
              ring,
              ringPieces: pieces,
              target: plus,
              stepKey: 1,
              reduced: true,
              surfaceUp: true,
              onNext: none,
              onBack: none,
              onStop: none,
            }),
          ),
        )
      },
      tourSeen() {
        const callout = document.querySelector('[data-testid="tour-callout"]')
        const panel = document.querySelector('[data-plus-menu]')
        if (!callout || !panel) return null
        return {
          callout: box(callout),
          shown: getComputedStyle(callout).visibility === 'visible',
          compact: callout.hasAttribute('data-tour-compact'),
          first: box(panel.querySelector('[data-plus-item]')),
          viewport: cssViewport(),
        }
      },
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

/** The app's stylesheet for every class the panel and its parts write. */
async function appCss(): Promise<string> {
  const compiler = await compile(readFileSync(resolve(renderer, 'globals.css'), 'utf8'), {
    base: renderer,
    loadStylesheet: async (id: string, base: string) => {
      const path = id === 'tailwindcss' ? require.resolve('tailwindcss/index.css') : resolve(base, id)
      return { path, base: dirname(path), content: readFileSync(path, 'utf8') }
    },
  })
  // Every word in the sources that draw the panel is a candidate; Tailwind
  // keeps the ones that are classes.
  const sources = ['./PlusMenuPanel.tsx', '../ui/SearchField.tsx', '../ui/Tag.tsx', '../Tour/TourCallout.tsx', '../ui/Button.tsx', '../ui/dialog-cancel.tsx']
  // Split twice: once at brackets too (calls, props), once keeping them, so an
  // arbitrary value such as border-[var(--color-control-edge)] stays whole.
  const words = new Set(
    sources.flatMap((p) => {
      const src = readFileSync(resolve(here, p), 'utf8')
      return [...src.split(/[\s'"`{}()]+/), ...src.split(/[\s'"`{}]+/)]
    }),
  )
  words.add('type-row').add('whitespace-nowrap').add('flex').add('items-center').add('gap-3').add('px-3').add('py-2')
  const generated = readFileSync(resolve(renderer, 'styles.generated.css'), 'utf8')
  return [generated, compiler.build([...words]).replace(/@font-face\s*\{[^}]*\}/g, '')].join('\n')
}

/** The top bar, the tab strip with its +, the room, and the Desktop dock at
 *  the bottom with its +. Only theme tokens colour it. */
const PAGE = (css: string): string => `<!doctype html><html data-style="terminal"><head><style>html,body{height:100%;margin:0;background:var(--color-bg-canvas);color:var(--color-text-primary)} ${css}</style></head><body>
  <header data-chrome="bar" style="height:38px"></header>
  <div data-tab-strip style="display:flex;height:36px;border-bottom:1px solid var(--color-border)">
    <span style="width:180px">Chat</span>
    <button type="button" data-tab-add aria-label="New tab" style="width:36px;height:36px">+</button>
  </div>
  <main style="position:absolute;top:74px;bottom:48px;left:0;right:0"></main>
  <nav data-desktop-dock style="position:absolute;bottom:4px;left:50%;transform:translateX(-50%);display:flex;height:40px;padding:6px">
    <button type="button" data-dock-plus aria-label="Open a window" style="width:40px;height:40px">+</button>
  </nav>
  <div id="tour-bar" class="type-row whitespace-nowrap flex items-center gap-3 px-3 py-2" style="position:fixed;left:0;top:0;visibility:hidden">
    <span>7 of 13</span><span data-line></span><button type="button">Back</button><button type="button">Next</button>
  </div>
  <div id="panel-root"></div>
  <div id="tour-root"></div>
</body></html>`

interface Seen {
  panel: { left: number; top: number; right: number; bottom: number; height: number }
  plus: { top: number; bottom: number }
  window: { width: number; height: number }
  layout: string
  columns: string[]
  files: { left: number; top: number; right: number; bottom: number } | null
  search: { top: number }
  body: { scroll: number; client: number; overflowY: string }
  focusInSearch: boolean
}

type K = { k: Record<string, (arg?: unknown) => unknown> }
/** Each page's errors: an unhandled error or a console error. */
const pageErrors = new WeakMap<Page, string[]>()
/** Runs one of the page's helpers; a page error so far fails the case at once, with its words. */
async function call<T>(page: Page, fn: string, arg?: unknown): Promise<T> {
  const out = await page.evaluate(([f, a]) => (window as unknown as K).k[f as string](a) as T, [fn, arg] as const)
  const errors = pageErrors.get(page) ?? []
  if (errors.length > 0) throw new Error(`page error after ${fn}: ${errors.join(' | ')}`)
  return out
}

function inside(s: Seen): void {
  const at = JSON.stringify(s)
  expect(s.panel.left, at).toBeGreaterThanOrEqual(0)
  expect(s.panel.top, at).toBeGreaterThanOrEqual(0)
  expect(s.panel.right, at).toBeLessThanOrEqual(s.window.width + 0.5)
  expect(s.panel.bottom, at).toBeLessThanOrEqual(s.window.height + 0.5)
}

export function plusMenuPanelSuite(engine: 'chromium' | 'webkit'): void {
describe(`the + panel on real boxes (${engine})`, () => {
  let browser: Browser
  let script: string
  let css: string
  beforeAll(async () => {
    const exe = process.env.CHROMIUM_PATH
    browser =
      engine === 'chromium'
        ? await chromium.launch({ chromiumSandbox: true, ...(exe ? { executablePath: exe } : { channel: 'chromium' }), args: ['--window-size=1280,900', '--hide-scrollbars'] })
        : await webkit.launch()
    script = await bundle()
    css = await appCss()
  }, 120_000)
  afterAll(async () => browser?.close())

  async function open(width: number, height: number, zoom = 1): Promise<{ page: Page; errors: string[] }> {
    const page = await (await browser.newContext({ viewport: { width, height } })).newPage()
    const errors: string[] = []
    pageErrors.set(page, errors)
    // Every unhandled error and console error on the page fails the case, with its words.
    page.on('pageerror', (e) => errors.push(String(e)))
    page.on('console', (m) => {
      if (m.type() === 'error') errors.push(`console: ${m.text()}`)
    })
    await page.setContent(PAGE(css))
    await page.addScriptTag({ content: script })
    if (zoom !== 1) await call(page, 'zoom', zoom)
    expect(errors).toEqual([])
    return { page, errors }
  }

  it('guard: from the tab bar it hangs under the +; from the dock it stands above it', async () => {
    const { page, errors } = await open(1280, 900)
    await call(page, 'open', 'tab')
    const tab = (await call<Seen>(page, 'seen', 'tab'))!
    expect(tab.panel.top, JSON.stringify(tab)).toBeGreaterThanOrEqual(tab.plus.bottom - 0.5)
    expect(tab.focusInSearch).toBe(true)
    inside(tab)
    await call(page, 'open', 'dock')
    const dock = (await call<Seen>(page, 'seen', 'dock'))!
    expect(dock.panel.bottom, JSON.stringify(dock)).toBeLessThanOrEqual(dock.plus.top + 0.5)
    // The dock's frame stands around its +: the panel keeps its gap from the frame's top (4 CSS px), not the button's.
    const frameTop = await page.evaluate(() => {
      const r = document.querySelector('[data-desktop-dock]')!.getBoundingClientRect()
      return r.top / ((window as unknown as { __k2Zoom?: number }).__k2Zoom ?? 1)
    })
    expect(dock.panel.bottom, JSON.stringify({ dock, frameTop })).toBeLessThanOrEqual(frameTop - 4 + 0.5)
    expect(dock.panel.bottom, JSON.stringify({ dock, frameTop })).toBeGreaterThanOrEqual(frameTop - 4 - 1.5)
    inside(dock)
    expect(errors).toEqual([])
    await page.close()
  })

  for (const zoom of [1, 1.5]) {
    it(`guard: at 800×600 and ${zoom * 100} % zoom the panel stays inside the window, capped, its list scrolling inside it`, async () => {
      const { page, errors } = await open(800, 600, zoom)
      for (const from of ['tab', 'dock'] as const) {
        await call(page, 'open', from)
        const s = (await call<Seen>(page, 'seen', from))!
        inside(s)
        expect(s.panel.height, JSON.stringify(s)).toBeLessThan(s.window.height)
        // The agents don't fit: the list scrolls, the panel doesn't grow.
        expect(s.body.overflowY, JSON.stringify(s)).toBe('auto')
        expect(s.body.scroll, JSON.stringify(s)).toBeGreaterThan(s.body.client)
      }
      expect(errors).toEqual([])
      await page.close()
    })
  }

  it('guard: the three columns side by side at 800×600; one scrolling column at 150 % (533 CSS px) and narrower', async () => {
    const wide = await open(800, 600)
    await call(wide.page, 'open', 'tab')
    const w = (await call<Seen>(wide.page, 'seen', 'tab'))!
    expect(w.layout, JSON.stringify(w)).toBe('columns')
    expect(w.columns).toEqual(['agents', 'apps', 'files'])
    expect(wide.errors).toEqual([])
    await wide.page.close()
    const zoomed = await open(800, 600, 1.5)
    await call(zoomed.page, 'open', 'tab')
    const z = (await call<Seen>(zoomed.page, 'seen', 'tab'))!
    expect(z.layout, JSON.stringify(z)).toBe('one')
    expect(zoomed.errors).toEqual([])
    await zoomed.page.close()
    const narrow = await open(420, 600)
    await call(narrow.page, 'open', 'tab')
    const s = (await call<Seen>(narrow.page, 'seen', 'tab'))!
    expect(s.layout, JSON.stringify(s)).toBe('one')
    inside(s)
    expect(s.body.scroll, JSON.stringify(s)).toBeGreaterThan(s.body.client)
    expect(narrow.errors).toEqual([])
    await narrow.page.close()
  })

  for (const zoom of [1, 1.5]) {
    it(`guard: the New file column at 800×600, ${zoom * 100} %: inside the window; scrolling the list keeps the search field in place`, async () => {
      const { page, errors } = await open(800, 600, zoom)
      await call(page, 'open', 'tab')
      const before = (await call<Seen>(page, 'seen', 'tab'))!
      inside(before)
      expect(before.files, JSON.stringify(before)).not.toBeNull()
      // The column is inside the panel's box (scrolled to, where it is stacked).
      await page.evaluate(() => document.querySelector('[data-plus-column="files"]')!.scrollIntoView({ block: 'end' }))
      const after = (await call<Seen>(page, 'seen', 'tab'))!
      const at = JSON.stringify(after)
      expect(after.files!.left, at).toBeGreaterThanOrEqual(after.panel.left - 0.5)
      expect(after.files!.right, at).toBeLessThanOrEqual(after.panel.right + 0.5)
      expect(after.search.top, at).toBeCloseTo(before.search.top, 0)
      inside(after)
      expect(errors).toEqual([])
      await page.close()
    })
  }

  for (const [w, hgt] of [[1440, 900], [800, 600]] as const) {
    it(`guard: every New file row's name is whole at ${w}×${hgt}`, async () => {
      const { page, errors } = await open(w, hgt)
      await call(page, 'open', 'tab')
      expect(await call<string[]>(page, 'namesCut')).toEqual([])
      expect(errors).toEqual([])
      await page.close()
    })
  }

  for (const from of ['tab', 'dock'] as const) {
    it(`guard: from the ${from} +, typing never moves the search field or changes the panel's width${from === 'dock' ? ' or height' : ''}`, async () => {
      const { page, errors } = await open(1280, 900)
      await call(page, 'open', from)
      type PanelBox = { fieldTop: number; fieldLeft: number; width: number; height: number }
      const rest = await call<PanelBox>(page, 'frame')
      for (const text of ['p', 'deck', 'zebra', '']) {
        await call(page, 'type', text)
        await page.waitForTimeout(50)
        const f = await call<PanelBox>(page, 'frame')
        const at = `${text}: ${JSON.stringify({ rest, f })}`
        expect(f.fieldTop, at).toBe(rest.fieldTop)
        expect(f.fieldLeft, at).toBe(rest.fieldLeft)
        expect(f.width, at).toBe(rest.width)
        if (from === 'dock') expect(f.height, at).toBe(rest.height)
      }
      expect(errors).toEqual([])
      await page.close()
    })
  }

  type PanelBox = { fieldTop: number; fieldLeft: number; width: number; height: number }

  for (const look of ['terminal', 'glass'] as const) {
    for (const zoom of [1, 1.5]) {
      for (const from of ['tab', 'dock'] as const) {
        it(`guard: ${look}, ${zoom * 100} %, the ${from} +: with the cores coming late, every extension, ⌘N and Beta is inside the panel`, async () => {
          const { page, errors } = await open(1440, 900, zoom)
          await call(page, 'look', look)
          await call(page, 'early')
          await call(page, 'open', from)
          // The cores answer while the panel is still growing open.
          await call(page, 'growAt', 60)
          await call(page, 'late')
          await call(page, 'growEnd')
          await page.waitForTimeout(80)
          expect(await call<string[]>(page, 'wholeFiles')).toEqual([])
          const s = (await call<Seen>(page, 'seen', from))!
          inside(s)
          // Everything fits at 1440×900: nothing to scroll, no row cut.
          if (zoom === 1) expect(s.body.scroll, JSON.stringify(s)).toBeLessThanOrEqual(s.body.client + 1)
          expect(errors).toEqual([])
          await page.close()
        })

        it(`guard: ${look}, ${zoom * 100} %, the ${from} +: a letter typed while the panel is still growing open holds its resting size, to the pixel`, async () => {
          const { page, errors } = await open(1440, 900, zoom)
          await call(page, 'look', look)
          await call(page, 'open', from)
          // A fast typist: the first letter lands at 60 ms of the 180 ms grow.
          const grow = await call<{ animations: number; scale: string }>(page, 'growAt', 60)
          if (look === 'glass') expect(grow.animations, JSON.stringify(grow)).toBeGreaterThan(0)
          await call(page, 'type', 'p')
          await call(page, 'growEnd')
          await page.waitForTimeout(50)
          const typed = await call<PanelBox>(page, 'frame')
          await call(page, 'type', '')
          await page.waitForTimeout(50)
          const rest = await call<PanelBox>(page, 'frame')
          const at = JSON.stringify({ grow, typed, rest })
          expect(typed.width, at).toBe(rest.width)
          expect(typed.fieldTop, at).toBe(rest.fieldTop)
          if (from === 'dock') expect(typed.height, at).toBe(rest.height)
          expect(await call<string[]>(page, 'wholeFiles')).toEqual([])
          expect(errors).toEqual([])
          await page.close()
        })
      }
    }
  }

  for (const look of ['terminal', 'glass'] as const) {
    it(`guard: ${look}: a resize or a zoom while the panel is open, at rest or while searching, never shrinks it to the search list`, async () => {
      const { page, errors } = await open(1440, 900)
      await call(page, 'look', look)
      await call(page, 'open', 'tab')
      await call(page, 'growEnd')
      await page.waitForTimeout(50)
      const steps: string[] = []
      const same = async (what: string, before: PanelBox): Promise<PanelBox> => {
        await page.waitForTimeout(80)
        const now = await call<PanelBox>(page, 'frame')
        steps.push(`${what}: ${before.width} -> ${now.width}`)
        expect(now.width, steps.join(' | ')).toBe(before.width)
        return now
      }
      // At rest, the window narrows (the panel still fits): typing then keeps the resting width.
      await page.setViewportSize({ width: 1300, height: 900 })
      await page.waitForTimeout(80)
      let rest = await call<PanelBox>(page, 'frame')
      await call(page, 'type', 'p')
      await same('resize at rest, then type', rest)
      await call(page, 'type', '')
      await page.waitForTimeout(80)
      // At rest, the zoom goes to 125 %: typing keeps the resting width (CSS px).
      await call(page, 'zoom', 1.25)
      await page.waitForTimeout(80)
      rest = await call<PanelBox>(page, 'frame')
      await call(page, 'type', 'p')
      const typed = await same('zoom at rest, then type', rest)
      // While searching: a resize, then a zoom, keep the held width.
      await page.setViewportSize({ width: 1440, height: 900 })
      await same('resize while searching', typed)
      await call(page, 'zoom', 1)
      await same('zoom while searching', typed)
      expect(errors).toEqual([])
      await page.close()
    })
  }

  for (const look of ['terminal', 'glass'] as const) {
    it(`guard: ${look}, 800×600 at 150 %: the list fades where there is more, not past its end, and a row brought in by the keys stays clear of the fade`, async () => {
      const { page, errors } = await open(800, 600, 1.5)
      await call(page, 'look', look)
      await call(page, 'open', 'tab')
      await call(page, 'growEnd')
      await page.waitForTimeout(80)
      const fade = (): Promise<{ top: boolean; bottom: boolean; mask: string }> =>
        page.evaluate(() => {
          const b = document.querySelector('[data-plus-body]') as HTMLElement
          const edges = (b.getAttribute('data-plus-fade') ?? '').split(' ')
          const cs = getComputedStyle(b)
          return { top: edges.includes('top'), bottom: edges.includes('bottom'), mask: cs.getPropertyValue('mask-image') || cs.getPropertyValue('-webkit-mask-image') }
        })
      // The fade follows the list a frame after it moves; a slow machine takes
      // longer: wait for the state (2 s at most), never a fixed time.
      const edges = async (): Promise<boolean[]> => {
        const f = await fade()
        return [f.top, f.bottom]
      }
      await expect.poll(edges, { timeout: 2000, interval: 40 }).toEqual([false, true])
      const start = await fade()
      expect(start.mask, JSON.stringify(start)).not.toBe('none')
      // The keys go down to the last row: it is wholly inside the list, past the fade.
      for (let i = 0; i < 40; i++) await page.keyboard.press('ArrowDown')
      await page.waitForTimeout(120)
      const seen = await page.evaluate(() => {
        const b = document.querySelector('[data-plus-body]') as HTMLElement
        const id = document.querySelector('[data-plus-menu] input')!.getAttribute('aria-activedescendant')
        const row = id ? document.getElementById(id) : null
        const br = b.getBoundingClientRect()
        const rr = row?.getBoundingClientRect()
        return { listBottom: br.bottom, rowBottom: rr?.bottom ?? null, scrolledToEnd: b.scrollTop + b.clientHeight >= b.scrollHeight - 1 }
      })
      expect(seen.rowBottom, JSON.stringify(seen)).not.toBeNull()
      expect(seen.rowBottom!, JSON.stringify(seen)).toBeLessThanOrEqual(seen.listBottom + 0.5)
      if (seen.scrolledToEnd) await expect.poll(edges, { timeout: 2000, interval: 40 }).toEqual([true, false])
      expect(errors).toEqual([])
      await page.close()
    })
  }

  it('guard: glass, the tab +: no search result widens the panel (the longest rows: a long name, the word it matched by, the extension)', async () => {
    const { page, errors } = await open(1440, 900)
    await call(page, 'look', 'glass')
    await call(page, 'open', 'tab')
    await call(page, 'growEnd')
    await page.waitForTimeout(50)
    const rest = await call<PanelBox>(page, 'frame')
    for (const text of ['drawing board', 'comma separated', 'javascript', 'website', 'presentation', 'drafting']) {
      await call(page, 'type', text)
      await page.waitForTimeout(50)
      const f = await call<PanelBox>(page, 'frame')
      expect(f.width, `${text}: ${JSON.stringify({ rest, f })}`).toBe(rest.width)
    }
    expect(errors).toEqual([])
    await page.close()
  })

  /** sRGB channels 0–255 and alpha from a computed colour (rgb(), rgba() or color(srgb …)). */
  function rgba(css: string): [number, number, number, number] {
    const m = css.match(/rgba?\(([^)]+)\)/)
    if (m) {
      const [r, g, b, a = '1'] = m[1].split(/[\s,/]+/).filter(Boolean)
      return [Number(r), Number(g), Number(b), Number(a)]
    }
    const c = css.match(/color\(srgb ([^)]+)\)/)
    if (c) {
      const [r, g, b, a = '1'] = c[1].split(/[\s/]+/).filter(Boolean)
      return [Number(r) * 255, Number(g) * 255, Number(b) * 255, Number(a)]
    }
    throw new Error(`a colour this check can't read: ${css}`)
  }
  const over = (top: number[], under: number[]): [number, number, number, number] => {
    const a = top[3]
    return [top[0] * a + under[0] * (1 - a), top[1] * a + under[1] * (1 - a), top[2] * a + under[2] * (1 - a), 1]
  }
  const lum = (c: number[]): number => {
    const ch = c.slice(0, 3).map((v) => {
      const x = v / 255
      return x <= 0.03928 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4
    })
    return 0.2126 * ch[0] + 0.7152 * ch[1] + 0.0722 * ch[2]
  }
  const contrast = (a: number[], b: number[]): number => {
    const [hi, lo] = [lum(a), lum(b)].sort((x, y) => y - x)
    return (hi + 0.05) / (lo + 0.05)
  }

  for (const style of ['terminal', 'glass'] as const) {
    for (const scheme of ['dark', 'light'] as const) {
      it(`guard: ${style}, ${scheme}: the row the keys marked has an edge of at least 3:1 and primary words; the pointer takes the edge away`, async () => {
        const { page, errors } = await open(1280, 900)
        await call(page, 'look', style)
        await call(page, 'scheme', scheme)
        await call(page, 'open', 'tab')
        await call(page, 'growEnd')
        expect(await call(page, 'keyed')).toBeNull()
        await page.keyboard.press('ArrowDown')
        const k = (await call<{ id: string; chamfer: string | null; shadow: string; fill: string; panel: string; canvas: string; color: string; primary: string }>(page, 'keyed'))!
        expect(k, 'no keyed row after ↓').not.toBeNull()
        expect(k.chamfer).toBe('control')
        const edgeCss = k.shadow.match(/(rgba?\([^)]+\)|color\(srgb [^)]+\))/)?.[1] ?? ''
        const under = over(rgba(k.fill), over(rgba(k.panel), rgba(k.canvas)))
        const edge = over(rgba(edgeCss), under)
        const ratio = contrast(edge, under)
        expect(ratio, JSON.stringify({ ...k, ratio })).toBeGreaterThanOrEqual(3)
        expect(k.color, JSON.stringify(k)).toBe(k.primary)
        await page.hover(`[data-plus-item]:not([data-plus-item="${k.id}"]):not([aria-disabled])`)
        expect(await call(page, 'keyed')).toBeNull()
        expect(errors).toEqual([])
        await page.close()
      })
    }
  }

  it('guard: the search field shows no focus ring; the clear button keeps its ring', async () => {
    const { page, errors } = await open(1280, 900)
    await call(page, 'open', 'tab')
    const field = await call<{ tag: string; outline: string; shadow: string }>(page, 'ring')
    expect(field.tag).toBe('INPUT')
    expect(field.outline).toBe('none')
    expect(field.shadow === 'none' || !/rgb/.test(field.shadow), JSON.stringify(field)).toBe(true)
    await call(page, 'type', 'x')
    await page.keyboard.press('Tab')
    const clear = await call<{ tag: string; outline: string; shadow: string; afterRing: boolean }>(page, 'ring')
    expect(clear.tag).toBe('BUTTON')
    expect(clear.afterRing || clear.outline !== 'none' || clear.shadow !== 'none', JSON.stringify(clear)).toBe(true)
    expect(errors).toEqual([])
    await page.close()
  })

  it('guard: in Terminal the quiet search field keeps its cut and the same edge focused as at rest', async () => {
    const { page, errors } = await open(1280, 900)
    await call(page, 'open', 'tab')
    type Edge = { chamfer: string | null; edge: string; border: string; focused: boolean }
    const focused = await call<Edge>(page, 'fieldEdge')
    expect(focused.focused).toBe(true)
    expect(focused.chamfer).toBe('control')
    // Away from the field (onto a row's ×-free spot): the resting look.
    await page.evaluate(() => (document.activeElement as HTMLElement).blur())
    const rest = await call<Edge>(page, 'fieldEdge')
    expect(rest.focused).toBe(false)
    expect(focused.edge, JSON.stringify({ focused, rest })).toBe(rest.edge)
    expect(focused.border, JSON.stringify({ focused, rest })).toBe(rest.border)
    expect(errors).toEqual([])
    await page.close()
  })

  it('guard: Esc closes it and gives focus back to the +', async () => {
    const { page, errors } = await open(1280, 900)
    for (const from of ['tab', 'dock'] as const) {
      await call(page, 'open', from)
      await page.keyboard.press('Escape')
      expect(await call<Seen | null>(page, 'seen', from)).toBeNull()
      expect(await page.evaluate(() => (window as unknown as { __plusClosed: boolean }).__plusClosed)).toBe(true)
      expect(await call<boolean>(page, 'focusIsPlus', from)).toBe(true)
    }
    expect(errors).toEqual([])
    await page.close()
  })

  for (const zoom of [1, 1.5]) {
    it(`guard: the tour's new-tab bar at 800×600, ${zoom * 100} %: inside the window, never over the panel's first row`, async () => {
      const { page, errors } = await open(800, 600, zoom)
      await call(page, 'open', 'tab')
      const t = await call<{ at: { left: number; top: number; width: number; height: number }; first: { left: number; top: number; width: number; height: number }; viewport: { width: number; height: number } }>(page, 'tourBar')
      const at = JSON.stringify(t)
      expect(t.at.left, at).toBeGreaterThanOrEqual(0)
      expect(t.at.top, at).toBeGreaterThanOrEqual(0)
      expect(t.at.left + t.at.width, at).toBeLessThanOrEqual(t.viewport.width + 0.5)
      expect(t.at.top + t.at.height, at).toBeLessThanOrEqual(t.viewport.height + 0.5)
      const overlaps =
        t.at.left < t.first.left + t.first.width && t.first.left < t.at.left + t.at.width && t.at.top < t.first.top + t.first.height && t.first.top < t.at.top + t.at.height
      expect(overlaps, at).toBe(false)
      expect(errors).toEqual([])
      await page.close()
    })
  }

  type Box = { left: number; top: number; width: number; height: number }
  for (const zoom of [1, 1.5]) {
    it(`guard: the REAL tour callout of the new-tab step at 800×600, ${zoom * 100} %: inside the window, never over the panel's first row`, async () => {
      const { page, errors } = await open(800, 600, zoom)
      await call(page, 'open', 'tab')
      await call(page, 'mountTour')
      // The callout places itself after it measures: give it a few frames.
      await page.waitForFunction(() => getComputedStyle(document.querySelector('[data-testid="tour-callout"]')!).visibility === 'visible', undefined, { timeout: 5000 })
      const t = (await call<{ callout: Box; shown: boolean; compact: boolean; first: Box; viewport: { width: number; height: number } } | null>(page, 'tourSeen'))!
      const at = JSON.stringify(t)
      expect(t.shown, at).toBe(true)
      // With the panel open the step shows its one-line bar.
      expect(t.compact, at).toBe(true)
      expect(t.callout.left, at).toBeGreaterThanOrEqual(0)
      expect(t.callout.top, at).toBeGreaterThanOrEqual(0)
      expect(t.callout.left + t.callout.width, at).toBeLessThanOrEqual(t.viewport.width + 0.5)
      expect(t.callout.top + t.callout.height, at).toBeLessThanOrEqual(t.viewport.height + 0.5)
      const c = t.callout
      const f = t.first
      const overlaps = c.left < f.left + f.width && f.left < c.left + c.width && c.top < f.top + f.height && f.top < c.top + c.height
      expect(overlaps, at).toBe(false)
      expect(errors).toEqual([])
      await page.close()
    })
  }
})
}
