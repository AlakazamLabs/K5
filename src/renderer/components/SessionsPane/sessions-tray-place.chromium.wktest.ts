// The Sessions tray on REAL boxes, in full Chromium: the live header buttons,
// the kept-chat stage that parks the main session's chat out of the window,
// and the live tray with its stylesheet. While a sidecar is shown in the Chat
// tab, the main session's header (and its Sessions button) is still laid out,
// 20,000 px to the left: the tray must hang from the button on screen, under
// it, right edges aligned, never at the window's left edge over Home. jsdom
// has no layout, so only a browser can show which button is on screen.
//
//   bun run test:chromium   (npx playwright install chromium first)
//
// CHROMIUM_PATH runs it in another build of Chrome.

import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { build, type Plugin } from 'esbuild'
import { chromium, type Browser, type Page } from 'playwright'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'

const here = resolve(__dirname)
const renderer = resolve(__dirname, '../..')

/** What the buttons, the stage and the tray read from the app, held still. */
const STUBS: Record<string, string> = {
  '@/lib/tip': `export const useTip = () => (t) => t ?? undefined`,
  '@/lib/browser-overlay': `export const useBrowserOverlay = () => {}`,
  '@/lib/dialog-keys': `export const markHolders = () => {}`,
  '@/lib/workspace-switch-focus': `export const switchedChatShown = () => {}`,
  // No rows in this tray: no agent pictures (their files are Vite raw imports).
  '@/components/AgentIcon/AgentIcon': `export default () => null`,
}

const appPaths: Plugin = {
  name: 'sessions-tray-page',
  setup(b) {
    b.onResolve({ filter: /.*/ }, (args) => (args.path in STUBS ? { path: args.path, namespace: 'stub' } : undefined))
    b.onLoad({ filter: /.*/, namespace: 'stub' }, (args) => ({ contents: STUBS[args.path], loader: 'js', resolveDir: here }))
    b.onResolve({ filter: /^@\// }, (args) => b.resolve(`./${args.path.slice(2)}`, { resolveDir: renderer, kind: args.kind }))
  },
}

async function bundle(): Promise<string> {
  const entry = `
    import { createElement as h } from 'react'
    import { createRoot } from 'react-dom/client'
    import { flushSync } from 'react-dom'
    import { SessionsButton } from './SessionsButton'
    import { SessionsTrayView } from './SessionsTray'
    import { trayAnchorEdges } from './useDockMeasure'
    import { dockAnchor, setDockEntry } from '@/stores/sessions-dock'
    import { PinnedChatPlaces } from '@/components/AgentPane/pinnedChatPlace'
    const KEY = 'local|ws'
    const model = { primary: null, sidecars: [], other: [], all: [], footer: null, needsYou: 0, working: 0 }
    const places = new PinnedChatPlaces(document.querySelector('[data-pinned-chat-stage]'))
    const chat = document.querySelector('[data-retained-chat]')
    const sidecarBody = document.querySelector('[data-sessions-swapped]')
    let tray = null
    window.k = {
      // The headers draw the button (the dock asked for it): the main
      // session's first, as the app mounts them.
      mount() {
        flushSync(() => setDockEntry(KEY, { mode: 'icon', count: 2, needsYou: 0 }))
        for (const id of ['main-slot', 'sidecar-slot']) flushSync(() => createRoot(document.getElementById(id)).render(h(SessionsButton, { floating: false, dock: KEY })))
      },
      // The sidecar shown in the Chat tab: the main chat parked on the stage.
      showSidecar() {
        places.place(chat, { slot: null, visible: false, hiddenHost: null })
        sidecarBody.style.display = 'block'
      },
      showMain() {
        sidecarBody.style.display = 'none'
        places.place(chat, { slot: null, visible: true, hiddenHost: null })
      },
      // Neither header on screen (mid-swap).
      hideBoth() {
        sidecarBody.style.display = 'none'
        places.place(chat, { slot: null, visible: false, hiddenHost: null })
      },
      // The dock's render: the tray hangs from dockAnchor's button.
      openTray() {
        if (!tray) tray = createRoot(document.getElementById('tray-root'))
        const anchor = trayAnchorEdges(KEY, dockAnchor(KEY))
        flushSync(() => tray.render(h(SessionsTrayView, { model, shownAgent: null, workspaceName: 'ws', anchor, onPick() {}, onMenu() {}, onNew() {}, onClose() {} })))
      },
      anchorId() { return dockAnchor(KEY)?.closest('[data-header]')?.getAttribute('data-header') ?? null },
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

const CSS = readFileSync(resolve(here, 'sessions-pane.css'), 'utf8')

/** Home's sidebar, then the main column: the Chat tab's own body hidden (a
 *  sidecar swapped in), the sidecar's body, and the stage the kept chats
 *  stand on, each with a header whose right group ends in the Sessions slot. */
const header = (id: string): string =>
  `<div data-header="${id}" data-session-header style="display:flex;justify-content:space-between;height:44px;padding:0 12px"><span>${id}</span><div style="display:flex;align-items:center"><button type="button">Back</button><span id="${id}-slot"></span></div></div>`
const PAGE = `<!doctype html><html><head><style>html,body{height:100%;margin:0} ${CSS}</style></head><body>
  <div style="display:flex;height:100%">
    <aside data-home style="width:250px;flex:none"></aside>
    <main data-tab-group-index="0" style="position:relative;flex:1;min-width:0">
      <div data-pinned-chat-stage style="position:absolute;inset:0;pointer-events:none">
        <div data-retained-chat data-tab-id="chat">${header('main')}<div data-thread style="max-width:820px;margin:0 auto;height:600px"></div></div>
      </div>
      <div data-tab-id="chat" style="position:absolute;inset:0;display:none"></div>
      <div data-tab-id="sidecar" data-sessions-swapped style="position:absolute;inset:0;display:none">${header('sidecar')}</div>
    </main>
  </div>
  <div id="tray-root"></div>
</body></html>`

interface Seen {
  anchor: string | null
  tray: { left: number; right: number; top: number }
  button: { right: number; bottom: number } | null
  home: number
}

async function seen(page: Page, header: string): Promise<Seen> {
  return page.evaluate((id) => {
    const t = document.querySelector('[data-sessions-tray]')!.getBoundingClientRect()
    const b = document.querySelector(`[data-header="${id}"] [data-sessions-button]`)?.getBoundingClientRect() ?? null
    return {
      anchor: (window as unknown as { k: { anchorId: () => string | null } }).k.anchorId(),
      tray: { left: t.left, right: t.right, top: t.top },
      button: b ? { right: b.right, bottom: b.bottom } : null,
      home: document.querySelector('[data-home]')!.getBoundingClientRect().right,
    }
  }, header)
}

const call = (page: Page, fn: string): Promise<void> => page.evaluate((f) => (window as unknown as { k: Record<string, () => void> }).k[f](), fn)

describe('the Sessions tray hangs from the button on screen', () => {
  let browser: Browser
  let script: string
  beforeAll(async () => {
    const exe = process.env.CHROMIUM_PATH
    browser = await chromium.launch({ chromiumSandbox: true, ...(exe ? { executablePath: exe } : { channel: 'chromium' }), args: ['--window-size=1200,800', '--hide-scrollbars'] })
    script = await bundle()
  }, 120_000)
  afterAll(async () => browser?.close())

  async function open(): Promise<{ page: Page; errors: string[] }> {
    const page = await (await browser.newContext({ viewport: { width: 1200, height: 800 } })).newPage()
    const errors: string[] = []
    page.on('pageerror', (e) => errors.push(String(e)))
    await page.setContent(PAGE)
    await page.addScriptTag({ content: script })
    expect(errors).toEqual([])
    await call(page, 'mount')
    return { page, errors }
  }

  it('guard: a sidecar shown in the Chat tab: the tray hangs under its button, right of Home, not at the window’s left edge', async () => {
    const { page, errors } = await open()
    await call(page, 'showSidecar')
    await call(page, 'openTray')
    const s = await seen(page, 'sidecar')
    expect(errors).toEqual([])
    expect(s.anchor, JSON.stringify(s)).toBe('sidecar')
    expect(s.button, JSON.stringify(s)).not.toBeNull()
    expect(s.tray.left, JSON.stringify(s)).toBeGreaterThan(s.home)
    expect(Math.abs(s.tray.right - s.button!.right), JSON.stringify(s)).toBeLessThan(1)
    expect(Math.abs(s.tray.top - (s.button!.bottom + 12)), JSON.stringify(s)).toBeLessThan(1)
    await page.close()
  })

  it('guard: back to the main session, and nothing on screen mid-swap: the main button, then the last good place', async () => {
    const { page, errors } = await open()
    await call(page, 'showSidecar')
    await call(page, 'showMain')
    await call(page, 'openTray')
    const main = await seen(page, 'main')
    expect(main.anchor, JSON.stringify(main)).toBe('main')
    expect(Math.abs(main.tray.right - main.button!.right), JSON.stringify(main)).toBeLessThan(1)
    // Neither header on screen: the tray stays where it was.
    await call(page, 'hideBoth')
    await call(page, 'openTray')
    const mid = await seen(page, 'main')
    expect(mid.anchor, JSON.stringify(mid)).toBeNull()
    expect(mid.tray, JSON.stringify(mid)).toEqual(main.tray)
    expect(errors).toEqual([])
    await page.close()
  })
})
