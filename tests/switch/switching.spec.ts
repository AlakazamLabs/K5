// What a switch between agents must never get wrong, in the built app: where a key goes, what a chat keeps, and that
// the daemon isn't asked for more than before.
import { expect, test, type Page } from '@playwright/test'
import { focusedAgent, keyOf, openApp, rowOf, serveApp, shownAgents } from './harness'
import { makeAgents, startStubDaemon, type StubDaemon } from './stub-daemon'

const FOCUS = 'k2.workspaceSwitchFocus'
const agents = makeAgents(12, [1, 2, 5, 8], [3, 7])
let app: Awaited<ReturnType<typeof serveApp>>
test.beforeAll(async () => { app = await serveApp() })
test.afterAll(() => app.close())

let daemon: StubDaemon
async function open(page: Page, opts: { rtt?: number; remote?: boolean; focus?: 'composer' | 'terminal'; visit?: number[] } = {}): Promise<void> {
  daemon = await startStubDaemon({ rtt: opts.rtt ?? 2, agents })
  await openApp(page, app.url, daemon, { remote: opts.remote ?? false, storage: { [FOCUS]: opts.focus ?? 'composer' } })
  await page.waitForFunction(() => document.querySelector('[data-terminal-webgl-host] canvas'), undefined, { timeout: 30_000 })
  await page.waitForTimeout(1500)
  for (const n of opts.visit ?? []) await go(page, n)
}
test.afterEach(async ({ page }) => { await page.close(); await daemon.close() })

async function go(page: Page, n: number): Promise<void> {
  await page.keyboard.press(keyOf(n))
  await settled(page, n)
}
async function settled(page: Page, n: number): Promise<void> {
  const id = agents[n - 1].projectId
  await expect.poll(() => shownAgents(page), { timeout: 15_000 }).toEqual([id])
  await expect.poll(() => focusedAgent(page), { timeout: 15_000 }).toBe(id)
  await page.waitForTimeout(300)
}
/** Every message box's words, by agent (a chat that isn't in the page has none). */
const boxes = (page: Page): Promise<Record<string, string>> => page.evaluate(() => Object.fromEntries([...document.querySelectorAll<HTMLElement>('[data-retained-chat]')].map((c) => [c.dataset.retainedChat!, [...c.querySelectorAll<HTMLTextAreaElement>('[data-compose-bar] textarea')].map((t) => t.value).join('')]).filter(([, v]) => v)))
/** The agents whose terminals were dialed, in order. */
const grids = (): number[] => daemon.sockets.filter((s) => s.path.endsWith('/grid')).map((s) => Number(new URLSearchParams(s.query).get('session')?.slice(-2)))
const typedInto = (): Record<string, string> => {
  const out: Record<string, string> = {}
  for (const i of daemon.inputs) out[i.agent] = (out[i.agent] ?? '') + i.text
  return out
}

for (const [where, opts] of [['a kept chat', { visit: [2, 1] }], ['a chat never opened', {}], ['a chat never opened, on a server 80 ms away', { rtt: 80, remote: true }]] as const) {
  test(`keys right after the hotkey go to the new agent's message box: ${where}`, async ({ page }) => {
    await open(page, opts)
    await page.evaluate(() => { const w = window as unknown as { __keys: number[] }; w.__keys = []; addEventListener('keydown', (e) => w.__keys.push(e.timeStamp), true) })
    await page.keyboard.press(keyOf(2))
    await page.keyboard.type('hello there')
    const at = await page.evaluate(() => (window as unknown as { __keys: number[] }).__keys)
    console.log(`first key ${Math.round(at[2] - at[1])} ms after the hotkey, last ${Math.round(at[at.length - 1] - at[1])} ms`)
    await settled(page, 2)
    await expect.poll(() => boxes(page)).toEqual({ p02: 'hello there' })
    expect(daemon.inputs).toEqual([])
  })
  test(`and to its terminal when that takes the cursor: ${where}`, async ({ page }) => {
    await open(page, { ...opts, focus: 'terminal' })
    await page.keyboard.press(keyOf(2))
    await page.keyboard.type('ls -la')
    await page.keyboard.press('Enter')
    await settled(page, 2)
    if (where === 'a kept chat') await expect.poll(typedInto).toEqual({ 'agent-02': 'ls -la\r' })
    // A terminal being connected takes no keys yet, and they are lost, as they always were: to nobody else.
    else expect(Object.keys(typedInto()).filter((a) => a !== 'agent-02')).toEqual([])
    expect(await boxes(page)).toEqual({})
  })
}

test('quickly through five agents: a key typed at each never lands in another', async ({ page }) => {
  await open(page, { visit: [2, 3, 4] })
  for (const [n, c] of [[5, 'e'], [6, 'f'], [2, 'b'], [3, 'c'], [4, 'd']] as const) {
    await page.keyboard.press(keyOf(n))
    await page.keyboard.type(c)
  }
  await settled(page, 4)
  const words = await boxes(page)
  const want: Record<string, string> = { p05: 'e', p06: 'f', p02: 'b', p03: 'c', p04: 'd' }
  for (const [id, text] of Object.entries(words)) expect(text, id).toBe(want[id])
  // The last one always has its own.
  expect(words.p04).toBe('d')
  expect(daemon.inputs).toEqual([])
})

test('a click on an agent gives its box the cursor, and the old agent keeps its draft', async ({ page }) => {
  await open(page, { visit: [2, 1] })
  await page.keyboard.type('half a thou')
  await rowOf(page, agents[1]).click()
  await settled(page, 2)
  await page.keyboard.type('to two')
  await rowOf(page, agents[0]).click()
  await settled(page, 1)
  await page.keyboard.type('ght')
  expect(await boxes(page)).toEqual({ p01: 'half a thought', p02: 'to two' })
})

test('a chat comes back as it was left: its place in the Thread, the same terminal, no new size', async ({ page }) => {
  await open(page, { visit: [2, 3, 1] })
  const list = page.locator('[data-retained-chat="p01"] [data-testid="thread-overlay-list"]')
  await list.evaluate((e) => { e.scrollTop = 700 })
  await page.waitForTimeout(400)
  const grids = daemon.sockets.filter((s) => s.path.endsWith('/grid')).length
  daemon.resizes.length = 0
  // 3 has two columns: its neighbour's chat must not take its width.
  for (const n of [2, 1, 3, 1, 2, 1]) await go(page, n)
  expect(await list.evaluate((e) => e.scrollTop)).toBe(700)
  const sizes = new Map<string, Set<string>>()
  for (const r of daemon.resizes) sizes.set(r.agent, (sizes.get(r.agent) ?? new Set()).add(`${r.cols}x${r.rows}`))
  for (const [agent, seen] of sizes) expect([...seen], `${agent} asked for more than one size`).toHaveLength(1)
  // Only agent 3's second column (a plain terminal, not kept) connects again.
  expect(daemon.sockets.filter((s) => s.path.endsWith('/grid')).slice(grids).every((s) => s.query.includes('00000009'))).toBe(true)
})

test('Settings over the agents and back, then a switch: the right chat, where it was left', async ({ page }) => {
  await open(page, { visit: [3, 2, 1] })
  const two = page.locator('[data-retained-chat="p02"] [data-testid="thread-overlay-list"]')
  await go(page, 2)
  await two.evaluate((e) => { e.scrollTop = 900 })
  await page.waitForTimeout(400)
  await go(page, 1)
  await page.evaluate(() => (window as unknown as { __switch: { settings: { getState(): { openSettings(): void; closeSettings(): void } } } }).__switch.settings.getState().openSettings())
  await page.waitForTimeout(500)
  await page.evaluate(() => (window as unknown as { __switch: { settings: { getState(): { openSettings(): void; closeSettings(): void } } } }).__switch.settings.getState().closeSettings())
  await expect.poll(() => shownAgents(page)).toEqual(['p01'])
  await go(page, 2)
  expect(await two.evaluate((e) => e.scrollTop)).toBe(900)
  await go(page, 3)
  await expect(page.locator('[data-retained-chat="p03"]').getByText('agent-03 message 25')).toBeInViewport()
})

test('a dialog in a chat dims the whole window, over the layer the chats are on', async ({ page }) => {
  await open(page, { visit: [2, 1] })
  const top = await page.evaluate(() => {
    const dim = document.createElement('div')
    dim.style.cssText = 'position:fixed;inset:0;z-index:50;background:rgba(0,0,0,.5);pointer-events:auto'
    document.querySelector('[data-retained-chat="p01"]')!.appendChild(dim)
    const beside = document.createElement('div')
    beside.style.cssText = 'position:absolute;inset:0;z-index:5;pointer-events:auto'
    document.querySelector('[data-pinned-chat-stage]')!.parentElement!.appendChild(beside)
    const r = dim.parentElement!.getBoundingClientRect()
    const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2) === dim
    dim.remove(); beside.remove()
    return hit
  })
  expect(top).toBe(true)
})

test('the window made smaller while a chat is out of sight: it has the new size when it comes back', async ({ page }) => {
  await open(page, { visit: [2, 1] })
  await page.setViewportSize({ width: 1200, height: 700 })
  await go(page, 2)
  const same = await page.evaluate(() => { const c = document.querySelector('[data-retained-chat="p02"]')!.getBoundingClientRect(); const a = document.querySelector('[data-tab-group-index="0"] [data-toast-host="workspace"]')!.getBoundingClientRect(); return [c.width - a.width, c.height - a.height, c.left - a.left, c.top - a.top].map(Math.round) })
  expect(same).toEqual([0, 0, 0, 0])
})

test('Tab and Shift+Tab never walk into a chat that is out of sight', async ({ page }) => {
  await open(page, { visit: [2, 3, 1] })
  const reached = new Set<string>()
  // From the first frame after a switch, both ways round the window.
  for (const key of ['Tab', 'Shift+Tab']) {
    await page.keyboard.press(keyOf(2)); await page.keyboard.press(keyOf(1))
    for (let i = 0; i < 160; i++) {
      await page.keyboard.press(key)
      const id = await page.evaluate(() => document.activeElement?.closest<HTMLElement>('[data-retained-chat]')?.dataset.retainedChat)
      if (id) reached.add(id)
    }
  }
  expect([...reached]).toEqual(['p01'])
})

for (const fading of [false, true]) test(`a chat is out of reach in the step that takes it off the screen: nothing in it can be seen, or take the cursor${fading ? ' (the pill fading out)' : ''}`, async ({ page }) => {
  await open(page, { visit: [2, 3, 1] })
  // What shows itself in a chat (the pill to the newest message) must not stay behind.
  const left = await page.evaluate(async (fading) => {
    const pill = document.querySelector<HTMLElement>('[data-retained-chat="p01"] [data-thread-jump-pill]')
    pill?.setAttribute('data-shown', '')
    await new Promise((r) => setTimeout(r, 500))
    // On its way out (it stays a moment, to fade) as the person leaves.
    if (fading) pill?.removeAttribute('data-shown')
    const w = window as unknown as { __switch: { projects: { getState(): { setActiveWorkspace(p: string, w: string): void } } } }
    w.__switch.projects.getState().setActiveWorkspace('p02', 'w02')
    await Promise.resolve()
    const parked = [...document.querySelectorAll<HTMLElement>('[data-pinned-chat-parked]')]
    const all = parked.flatMap((c) => [c, ...c.querySelectorAll<HTMLElement>('*')])
    return { pill: !!pill, parked: parked.map((c) => c.dataset.retainedChat).sort(), seen: all.filter((e) => getComputedStyle(e).visibility !== 'hidden').map((e) => `${e.tagName} ${e.className}`.slice(0, 80)).slice(0, 5) }
  }, fading)
  expect(left).toEqual({ pill: true, parked: ['p01', 'p03'], seen: [] })
})

for (const focus of ['composer', 'terminal', 'off'] as const) test(`a press on something that takes no cursor, then keys: never to an agent out of sight (auto-select: ${focus})`, async ({ page }) => {
  daemon = await startStubDaemon({ rtt: 2, agents })
  await openApp(page, app.url, daemon, { remote: false, storage: { [FOCUS]: focus } })
  await page.waitForFunction(() => document.querySelector('[data-terminal-webgl-host] canvas'), undefined, { timeout: 30_000 })
  for (const n of [2, 4, 1, 4]) { await page.keyboard.press(keyOf(n)); await page.waitForTimeout(700) }
  expect(await shownAgents(page)).toEqual(['p04'])
  for (const press of [() => page.mouse.click(1000, 12), () => page.locator('[data-retained-chat="p04"]').getByText('agent-04 message 24').click(), () => rowOf(page, agents[3]).click()]) {
    await press()
    await page.waitForTimeout(500)
    await page.keyboard.type('hey')
  }
  await page.waitForTimeout(300)
  const got = { ...typedInto(), ...Object.fromEntries(Object.entries(await boxes(page)).map(([id, text]) => [id.replace('p', 'agent-'), text])) }
  expect(got).toEqual({ 'agent-04': 'heyheyhey' })
})

test('a far server drops every line: the terminal on screen is back, and takes keys, before the kept ones', async ({ page }) => {
  // Six, and the last one stays: its lines are the youngest, so they drop last.
  await open(page, { rtt: 80, remote: true, focus: 'terminal', visit: [2, 3, 4, 5, 6] })
  // Five chats there, not the ten of this computer: the first has gone.
  expect(await page.evaluate(() => [...document.querySelectorAll<HTMLElement>('[data-retained-chat]')].map((c) => c.dataset.retainedChat).sort())).toEqual(['p02', 'p03', 'p04', 'p05', 'p06'])
  await expect.poll(() => daemon.openGrids()).toBe(5)
  daemon.sockets.length = 0
  daemon.calls.length = 0
  daemon.drop()
  await expect.poll(() => grids().length, { timeout: 30_000 }).toBeGreaterThanOrEqual(5)
  await expect.poll(() => daemon.openGrids(), { timeout: 30_000 }).toBe(5)
  // Two ways back. A line of events is up again within half a second: all five ask at once. If not, each starts with its
  // own spawn call, and can only ask when that is answered (which is first is the server's affair). Either way, from
  // when it can ask, nobody but the one kept dial there may be goes before the one on screen.
  const spawn = daemon.calls.filter((c) => c.path.endsWith('/v2/spawn') && (c.body as { agent_name?: string }).agent_name === 'p06').at(-1)
  const asked = spawn ? spawn.at + 80 : 0
  const dials = daemon.sockets.filter((x) => x.path.endsWith('/grid')).map((x) => ({ at: x.at, agent: Number(new URLSearchParams(x.query).get('session')?.slice(-2)) }))
  const its = dials.find((d) => d.agent === 6)!.at
  const before = dials.filter((d) => d.agent !== 6 && d.at > asked && d.at < its).length
  console.log(`AHEAD ${before} (${spawn ? 'each by its spawn' : 'all at once'}); order ${dials.map((d) => d.agent).join(' ')}`)
  expect(before).toBeLessThanOrEqual(1)
  daemon.inputs.length = 0
  await page.keyboard.type('back')
  await expect.poll(typedInto).toEqual({ 'agent-06': 'back' })
})

test('another agent picked with a dialog open: closing it gives the cursor to the new one, never back to the old', async ({ page }) => {
  await open(page, { visit: [2, 1] })
  await page.keyboard.type('one')
  const palette = (fn: 'open' | 'close'): Promise<void> => page.evaluate((f) => (window as unknown as { __switch: { palette: { getState(): Record<string, () => void> } } }).__switch.palette.getState()[f](), fn)
  await palette('open')
  await expect.poll(() => page.evaluate(() => document.activeElement?.tagName)).toBe('INPUT')
  // As a row of it does: switch, and close.
  await page.evaluate(() => {
    const w = window as unknown as { __switch: { projects: { getState(): { setActiveWorkspace(p: string, w: string): void } }; palette: { getState(): { close(): void } } } }
    w.__switch.projects.getState().setActiveWorkspace('p05', 'w05')
    w.__switch.palette.getState().close()
  })
  const at = new Set<string | null>()
  for (let i = 0; i < 40; i++) { at.add(await focusedAgent(page)); await page.keyboard.press('x') }
  await settled(page, 5)
  expect([...at].filter((x) => x !== null && x !== 'p05')).toEqual([])
  expect((await boxes(page)).p01).toBe('one')
})
