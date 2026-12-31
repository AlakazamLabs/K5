// Opens the built app (tests/switch/vite.config.ts) on a stand-in daemon and times a switch between agents.
import { createServer } from 'node:http'
import { existsSync, readFileSync } from 'node:fs'
import { extname, join, normalize, resolve } from 'node:path'
import { expect, type Page } from '@playwright/test'
import { installTauriShim } from '../parity/mock-daemon'
import { STUB_VERSION, type StubAgent, type StubDaemon } from './stub-daemon'

export const APP_DIR = process.env.SWITCH_APP_DIR ?? resolve(__dirname, '../../out/switch')
const TYPES: Record<string, string> = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.json': 'application/json', '.svg': 'image/svg+xml', '.woff2': 'font/woff2', '.png': 'image/png', '.wasm': 'application/wasm' }

export async function serveApp(): Promise<{ url: string; close: () => void }> {
  if (!existsSync(join(APP_DIR, 'index.html'))) throw new Error(`no build in ${APP_DIR}: npx vite build --config tests/switch/vite.config.ts`)
  const server = createServer((req, res) => {
    const file = normalize(join(APP_DIR, decodeURIComponent((req.url ?? '/').split('?')[0])))
    const path = file.startsWith(APP_DIR) && existsSync(file) && extname(file) ? file : join(APP_DIR, 'index.html')
    res.writeHead(200, { 'Content-Type': TYPES[extname(path)] ?? 'application/octet-stream' }).end(readFileSync(path))
  })
  await new Promise<void>((ok) => server.listen(0, '127.0.0.1', ok))
  const a = server.address()
  if (!a || typeof a === 'string') throw new Error('no port')
  return { url: `http://127.0.0.1:${a.port}/`, close: () => { server.closeAllConnections(); server.close() } }
}

/** What one switch took, ms after the key press or click (its own time stamp). */
export interface SwitchTimes {
  /** First painted frame without the old agent's chat. */
  gone: number | null
  /** First painted frame with the new agent's page: its tabs, and its Chat's place in them. */
  frame: number | null
  /** First painted frame with words of its chat: its terminal drawn, or its Thread's messages. */
  words: number | null
  /** Its terminal is drawn, its socket is up and the keys go to it. */
  usable: number | null
  /** The longest the page was held up in one go during the switch. */
  block: number
}

/** Everything the page side needs; runs before the app's own code. */
function probe(): void {
  const now = (): number => performance.now()
  // When a canvas was last drawn on: the app's pool hands one canvas from pane to pane, so its being there says nothing.
  const drawn = new WeakMap<object, number>()
  const gl = WebGL2RenderingContext.prototype as unknown as Record<string, (...a: unknown[]) => unknown>
  for (const name of ['drawArrays', 'drawElements', 'drawArraysInstanced', 'drawElementsInstanced']) {
    const real = gl[name]
    gl[name] = function (this: WebGL2RenderingContext, ...a: unknown[]) { drawn.set(this.canvas, now()); return real.apply(this, a) }
  }
  const shown = (el: Element | null): boolean => !!el && (el as HTMLElement).checkVisibility() && !el.closest('[data-pinned-chat-hidden-host]')
  const chats = (): HTMLElement[] => [...document.querySelectorAll<HTMLElement>('[data-retained-chat]:not([data-pinned-chat-parked])')].filter(shown)
  /** The agent's Chat as it is on screen, with its header or words in it. */
  const chatOf = (project: string): HTMLElement | null => chats().find((e) => e.dataset.retainedChat === project && (e.textContent ?? '').length > 0) ?? null
  const shownAgents = (): string[] => chats().map((e) => e.dataset.retainedChat ?? '')
  const raf = window.requestAnimationFrame.bind(window)
  ;(window as unknown as Record<string, unknown>).__probe = {
    shownAgents,
    /** The agent the person sees: its chat is on screen, also behind a palette or a panel, or another tab of it. Null:
     *  a page or Settings covers the room. */
    seen: (): string | null => {
      const chat = chats()[0]
      if (chat) return !chat.closest('[inert]') && chat.getBoundingClientRect().width > 0 ? chat.dataset.retainedChat ?? null : null
      const w = (window as unknown as { __switch: Record<string, { getState(): Record<string, unknown> }> }).__switch
      return w.page.getState().page === 'agents' && !w.settings.getState().settingsOpen ? w.projects.getState().activeProjectId as string | null : null
    },
    /** The agent whose box or terminal holds the cursor. */
    focused: (): string | null => document.activeElement?.closest<HTMLElement>('[data-retained-chat]')?.dataset.retainedChat ?? null,
    start(from: string, to: string, toHandle: string, timeoutMs: number) {
      return new Promise((done) => {
        const t: Record<string, number | null> = { gone: null, frame: null, words: null, usable: null }
        let at: number | null = null
        let block = 0
        let last = now()
        const heard = (e: Event): void => {
          if (at !== null || !e.isTrusted) return
          if (e instanceof KeyboardEvent && !/^Digit/.test(e.code)) return
          at = e.timeStamp
          last = now()
        }
        addEventListener('keydown', heard, true)
        addEventListener('pointerdown', heard, true)
        const chan = new MessageChannel()
        let after: (() => void) | null = null
        chan.port1.onmessage = () => after?.()
        const frame = (): void => {
          if (at === null) { last = now(); raf(frame); return }
          block = Math.max(block, now() - last)
          // The page as this frame will paint it; stamped once the paint is over.
          const chat = chatOf(to)
          const live = !!chat && [...chat.querySelectorAll('[data-terminal-webgl-host] canvas')].some((c) => (drawn.get(c) ?? 0) >= at!)
          const said = !!chat && (chat.textContent ?? '').includes(`${toHandle} message 25`)
          const is: Record<string, boolean> = {
            gone: !shownAgents().includes(from),
            frame: [...document.querySelectorAll<HTMLElement>(`[data-pinned-chat-slot="${to}"]`)].some(shown),
            words: live || said,
            usable: live && !!chat && chat.contains(document.activeElement),
          }
          after = () => {
            for (const k of Object.keys(t)) if (t[k] === null && is[k]) t[k] = now() - at!
            last = now()
            if (Object.values(t).some((v) => v === null) && now() - at! < timeoutMs) { raf(frame); return }
            removeEventListener('keydown', heard, true)
            removeEventListener('pointerdown', heard, true)
            done({ ...t, block })
          }
          chan.port2.postMessage(0)
        }
        raf(frame)
      })
    },
  }
}

/** `SWITCH_STORAGE='K5_CHAT_STAGE_OFF=1'`: localStorage for a run. */
const envStorage = (): Record<string, string> => Object.fromEntries((process.env.SWITCH_STORAGE ?? '').split(',').filter(Boolean).map((p) => p.split('=') as [string, string]))

export async function openApp(page: Page, appUrl: string, daemon: StubDaemon, opts: { remote: boolean; storage?: Record<string, string> }): Promise<void> {
  await installTauriShim(page)
  await page.addInitScript(({ port, remote, handles, version, storage }) => {
    const t = (window as unknown as { __TAURI_INTERNALS__: { invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown> } }).__TAURI_INTERNALS__
    const base = t.invoke
    t.invoke = (cmd, args) => {
      if (cmd === 'daemon_ws_url' && !remote) return Promise.resolve({ state: 'available', port, token: 'stub-token' })
      // The app and its daemon are one version, or the gate waits for an update.
      if (cmd === 'plugin:app|version' || cmd === 'get_current_version') return Promise.resolve(version)
      if (cmd === 'k2_agents_list') {
        const path = String(args?.projectPath ?? '')
        const handle = handles.find((h) => path.endsWith(h))
        return Promise.resolve(handle ? [{ name: handle, agentType: 'custom', isManager: false }] : [])
      }
      if (/^(k2_secret_|connect_)/.test(cmd) && cmd !== 'connect_hosts_read') return Promise.resolve(null)
      return base(cmd, args)
    }
    localStorage.setItem('k2.style.migrated', '1')
    for (const [k, v] of Object.entries(storage)) localStorage.setItem(k, v)
  }, { port: daemon.port, remote: opts.remote, handles: AGENT_HANDLES, version: STUB_VERSION, storage: opts.storage ?? envStorage() })
  await page.addInitScript(probe)
  await page.goto(appUrl, { waitUntil: 'load' })
  if (opts.remote) {
    await page.evaluate((port) => {
      const hosts = (window as unknown as { __switch: { hosts: { getState(): { addHost(h: unknown): void; selectHost(h: unknown): void } } } }).__switch.hosts.getState()
      const host = { id: 'stub', label: 'Stub', hostname: '127.0.0.1', port, secure: false, username: 'owner', token: 'stub-token', remember: false, lastConnectedAt: null }
      hosts.addHost(host)
      hosts.selectHost(host)
    }, daemon.port)
  }
}
export const AGENT_HANDLES = Array.from({ length: 12 }, (_, i) => `agent-${String(i + 1).padStart(2, '0')}`)

interface Probe { start(from: string, to: string, handle: string, timeoutMs: number): Promise<SwitchTimes>; focused(): string | null; seen(): string | null; shownAgents(): string[] }
type ProbeWindow = { __probe: Probe }
export const focusedAgent = (page: Page): Promise<string | null> => page.evaluate(() => (window as unknown as ProbeWindow).__probe.focused())
export const shownAgents = (page: Page): Promise<string[]> => page.evaluate(() => (window as unknown as ProbeWindow).__probe.shownAgents())

/** The key that opens agent `n` (1 to 10). */
export const keyOf = (n: number): string => { if (n > 10) throw new Error(`no key for agent ${n}`); return `Meta+${n % 10}` }
/** The terminal on screen draws, and these agents have their rows in the Active list: before that their keys open nothing. The
 *  two come from different requests, in either order. When each was there, counted from the page's start. */
export async function ready(page: Page, agents: StubAgent[]): Promise<{ terminal: number; rows: number }> {
  const at = await page.evaluateHandle((ids) => {
    const seen = { terminal: 0, rows: 0 }
    const look = (): void => {
      if (!seen.terminal && document.querySelector('[data-terminal-webgl-host] canvas')) seen.terminal = Math.round(performance.now())
      if (!seen.rows && ids.every((id) => document.querySelector(`[data-active-row="${id}"]`))) seen.rows = Math.round(performance.now())
      if (!seen.terminal || !seen.rows) requestAnimationFrame(look)
    }
    look()
    return seen
  }, agents.map((a) => a.projectId))
  await expect.poll(() => at.evaluate((s) => s.terminal > 0 && s.rows > 0), { timeout: 30_000 }).toBe(true)
  return at.evaluate((s) => ({ ...s }))
}
/** Its row in the Active list. */
export const rowOf = (page: Page, a: StubAgent) => page.locator(`[data-active-row="${a.projectId}"]`)

export async function timeSwitch(page: Page, from: StubAgent, to: StubAgent, by: 'key' | 'click', timeoutMs = 4000): Promise<SwitchTimes> {
  if (by === 'click') await rowOf(page, to).hover()
  const timed = page.evaluate(([f, t, h, ms]) => (window as unknown as ProbeWindow).__probe.start(f as string, t as string, h as string, ms as number), [from.projectId, to.projectId, to.handle, timeoutMs] as const)
  if (by === 'key') await page.keyboard.press(keyOf(to.n))
  else await rowOf(page, to).click()
  return timed
}
