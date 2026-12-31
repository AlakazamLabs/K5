// What becomes of each key typed into a terminal right after a switch, on a far server: when it was typed, whether the
// terminal took it, whether it was handed to the socket at once or later (and how the sockets stood), and when the
// server had it. Every key typed with the cursor in a kept chat's terminal has to arrive, once, in order.
import { expect, test, type Page } from '@playwright/test'
import { focusedAgent, keyOf, openApp, ready, rowOf, serveApp, shownAgents } from './harness'
import { makeAgents, startStubDaemon, type StubDaemon } from './stub-daemon'

const agents = makeAgents(12, [1, 2, 5, 8], [3, 7])
const KEPT = [2, 3, 4, 5]
/** Longer than any way back and forth: what isn't there by then doesn't come. */
const GIVE_UP_MS = 12_000
let app: Awaited<ReturnType<typeof serveApp>>
let daemon: StubDaemon
test.beforeAll(async () => { app = await serveApp() })
test.afterAll(() => app.close())
test.afterEach(async ({ page }) => { await page.close(); await daemon.close() })

interface Key { i: number; key: string; at: number; in: string | null; wanted: string | null; place: string; taken: boolean; sentAtOnce: boolean; left: string; sockets: string }
interface Sent { at: number; session: string; text: string; state: number }
type W = { __typed: Key[]; __sent: Sent[]; __grids: { ws: WebSocket; session: string; at: number }[]; __switch: Record<string, { getState(): Record<string, unknown> }> }

/** Before the app's own code: every grid socket, and every input handed to one. */
function record(): void {
  const w = window as unknown as W
  w.__typed = []
  w.__sent = []
  w.__grids = []
  const Real = window.WebSocket
  window.WebSocket = class extends Real {
    constructor(url: string | URL, protocols?: string | string[]) {
      super(url, protocols)
      const u = new URL(String(url), location.href)
      if (u.pathname.endsWith('/sessions/grid')) w.__grids.push({ ws: this, session: u.searchParams.get('session') ?? '', at: Date.now() })
    }
    send(data: string | ArrayBufferLike | Blob | ArrayBufferView): void {
      if (typeof data === 'string' && data.includes('"input"')) {
        const m = JSON.parse(data) as { action?: string; text?: string }
        if (m.action === 'input') w.__sent.push({ at: Date.now(), session: new URL(this.url).searchParams.get('session') ?? '', text: m.text ?? '', state: this.readyState })
      }
      super.send(data)
    }
  } as typeof WebSocket
  addEventListener('keydown', (e) => {
    if (e.key.length !== 1 || e.metaKey) return
    const el = document.activeElement
    const chat = el?.closest<HTMLElement>('[data-retained-chat]')?.dataset.retainedChat ?? null
    const n = chat === null ? '' : String(Number(chat.slice(1))).padStart(2, '0')
    const before = w.__sent.length
    const k: Key = {
      i: w.__typed.length, key: e.key, at: Date.now(), in: chat, wanted: w.__switch.projects.getState().activeProjectId as string | null,
      place: `${el?.tagName ?? 'none'}${el?.closest('[data-terminal-container]') ? ' terminal' : ''}`, taken: false, sentAtOnce: false, left: '',
      sockets: w.__grids.filter((g) => g.session.endsWith(n)).map((g) => `${['CONNECTING', 'OPEN', 'CLOSING', 'CLOSED'][g.ws.readyState]} since ${Date.now() - g.at} ms`).join(' + ') || 'none',
    }
    w.__typed.push(k)
    // Once every listener has had it.
    setTimeout(() => {
      k.taken = e.defaultPrevented
      k.sentAtOnce = w.__sent.slice(before).some((s) => s.text.includes(e.key))
      k.left = el instanceof HTMLTextAreaElement ? el.value : ''
    }, 0)
  }, true)
}

for (const by of ['key', 'promise', 'row'] as const) for (const round of [1, 2] as const)
  test(`a server 80 ms away, terminal, by ${by}, round ${round}: each key arrives, once and in order`, async ({ page }) => {
    daemon = await startStubDaemon({ rtt: 80, agents })
    const said: string[] = []
    page.on('console', (m) => { if (/grid|reconnect|resync|cli-timing.*ensure-pinned-chat/i.test(m.text())) said.push(`${Date.now()} ${m.text().slice(0, 160)}`) })
    /** When each agent was picked first, to see when the server heard of its chat. */
    const picked: Record<string, number> = {}
    await page.addInitScript(record)
    await openApp(page, app.url, daemon, { remote: true, storage: { 'k2.workspaceSwitchFocus': 'terminal', 'k2.debug.cliTiming': '1' } })
    const at = await ready(page, agents.slice(0, 5))
    console.log(`READY by ${by}, round ${round}: the first terminal draws ${at.terminal} ms after the page began, the Active list has them after ${at.rows} ms`)
    await page.waitForTimeout(1500)
    for (const n of KEPT) {
      picked[agents[n - 1].path] = Date.now()
      await page.keyboard.press(keyOf(n))
      await expect.poll(() => shownAgents(page), { timeout: 15_000 }).toEqual([agents[n - 1].projectId])
      await expect.poll(() => focusedAgent(page), { timeout: 15_000 }).toBe(agents[n - 1].projectId)
      await page.waitForTimeout(600)
    }
    await page.evaluate(() => { const w = window as unknown as W; w.__typed.length = 0; w.__sent.length = 0 })
    daemon.inputs.length = 0
    const begun = Date.now()
    const want: Record<string, string> = {}
    for (let i = 0; i < 40; i++) {
      const n = KEPT[(i * 3 + Math.floor(i / 4)) % 4]
      if (by === 'key') await page.keyboard.press(keyOf(n))
      else if (by === 'row') await rowOf(page, agents[n - 1]).click()
      else await page.evaluate((id) => { void Promise.resolve().then(() => (window as unknown as { __switch: { projects: { getState(): { setActiveProject(id: string): void } } } }).__switch.projects.getState().setActiveProject(id)) }, agents[n - 1].projectId)
      const c = String.fromCharCode(96 + n)
      await page.keyboard.press(c)
      want[agents[n - 1].handle] = (want[agents[n - 1].handle] ?? '') + c
      if (i % 3 === 2) await page.waitForTimeout(250)
    }
    const typedBy = Date.now()
    const got = (): Record<string, string> => {
      const out: Record<string, string> = {}
      for (const i of daemon.inputs) out[i.agent] = (out[i.agent] ?? '') + i.text.replace(/[^a-z]/g, '')
      return out
    }
    const count = (): number => Object.values(got()).join('').length
    while (count() < 40 && Date.now() - typedBy < GIVE_UP_MS) await page.waitForTimeout(50)
    const { keys, sent } = await page.evaluate(() => ({ keys: (window as unknown as W).__typed, sent: (window as unknown as W).__sent }))
    const fate = (k: Key): string => (k.sentAtOnce ? 'sent at once' : k.taken ? 'taken, not sent at once (kept or dropped)' : `NOT TAKEN by the terminal, left in its box: ${JSON.stringify(k.left)}`)
    const by3: Record<string, number> = {}
    for (const k of keys) by3[fate(k).replace(/: .*/, '')] = (by3[fate(k).replace(/: .*/, '')] ?? 0) + 1
    const letters = sent.map((s) => s.text.replace(/[^a-z]/g, '')).join('').length
    console.log(`KEYS by ${by}, round ${round}: 40 typed, ${letters} handed to a socket, ${count()} at the server, the last ${daemon.inputs.length ? daemon.inputs[daemon.inputs.length - 1].at - typedBy : '-'} ms after the last key; ${JSON.stringify(by3)}`)
    for (const k of keys.filter((x) => !x.sentAtOnce)) console.log(`KEY ${k.i} ${k.key} at +${k.at - begun} ms, cursor in ${k.place}/${k.in}, wanted ${k.wanted}: ${fate(k)}; sockets ${k.sockets}`)
    for (const s of sent.filter((x) => x.state !== 1 || x.text.length > 1)) console.log(`SENT at +${s.at - begun} ms to ${s.session.slice(-2)}: ${JSON.stringify(s.text)}, socket state ${s.state}`)
    for (const l of said) console.log(`SAID +${Number(l.split(' ')[0]) - begun} ms ${l.slice(l.indexOf(' ') + 1)}`)
    for (const [path, at] of Object.entries(picked)) {
      const ensure = daemon.calls.find((c) => c.at >= at && c.path.endsWith('/ensure-pinned-chat') && (c.body as { project?: string }).project === path)
      const spawn = daemon.calls.find((c) => c.at >= at && c.path.endsWith('/v2/spawn') && (c.body as { cwd?: string }).cwd === path)
      const between = daemon.calls.filter((c) => c.at >= at && ensure && c.at < ensure.at)
      console.log(`START ${path.slice(-2)}: the server heard of its chat ${ensure ? ensure.at - at : '-'} ms after it was picked, of its terminal ${spawn ? spawn.at - at : '-'} ms; before that it had ${between.length} other requests: ${[...new Set(between.map((c) => c.path.replace('/cli/', '')))].slice(0, 12).join(' ')}`)
    }
    console.log(`DIALED ${daemon.sockets.filter((s) => s.path.endsWith('/grid')).map((s) => `${new URLSearchParams(s.query).get('session')?.slice(-2)} at +${s.at - begun}`).join(', ')}`)
    expect(got()).toEqual(want)
  })
