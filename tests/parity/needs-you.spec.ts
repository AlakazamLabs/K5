// The "Needs you" triangle and window in the real app, on the mocked daemon (mock-daemon.ts), in WebKit and Chromium.
// The bar at 800, 1024, 1280, 1440 and 1920 px: nothing while nobody waits; then divider, triangle and number after the
// page buttons, which don't move. The window: the agent's own view flush beside the list; after a choice the terminal
// works as any terminal (keys, Esc, arrows, paste); and the gate: for every way of opening, picking and swapping, and
// every move the person didn't make, Enter pressed every 50 ms for 6 s reaches no terminal; the reading views send
// nothing (what the terminals' sockets and the server's write routes received says where keys went).
import { expect, test, type Page } from '@playwright/test'
import { connectToMockDaemon, FREEZE_CSS, installMockDaemon, installTauriShim, MOCK_HOST, MOCK_PORT } from './mock-daemon'

const LONG = 'release-notes-and-documentation-writer'
const agent = (name: string, color: string) => ({
  id: `p-${name}`, name, handle: name, path: `/srv/${name}`, color, tabOrder: 0, lastOpenedAt: null, worktreeMode: 0, iconUrl: null, focusGroupId: null, pinned: 0, manuallyActive: 0,
  lastInteractionAt: null, createdAt: 1700000000, agentEnabled: 1, heartbeatEnabled: 0, agentMode: 'agent', stateId: null, heartbeatMode: 'off', heartbeatSchedule: null, heartbeatLastFire: null,
  workspaces: [{ id: `w-${name}`, projectId: `p-${name}`, sectionId: null, type: 'branch', branch: null, name: 'main', tabOrder: 0, worktreePath: null, navVisible: 1, createdAt: 1700000000 }],
})
const screen = (cols: number, rows: number): string => JSON.stringify({ event: 'snapshot', payload: { paneId: 'p', cols, rows, grid: [], scrollback: [], cursor: { row: 0, col: 0, visible: true }, version: 1, displayOffset: 0, mouseReport: false, sgrMouse: false, altScreen: false } })
const SCREEN = screen(80, 24)
const SESSION_SCREEN = (v: { cols: number; rows: number }): string => screen(v.cols, v.rows)

interface Frame { action: string; active?: boolean; cols?: number; rows?: number }
interface Sock { session: string; at: number; resizes: number; frames: Frame[]; closed?: boolean }
interface App { page: Page; keys: Record<string, string>; posts: string[]; resizes: Record<string, number>; sockets: Sock[]; size: (session: string) => { cols: number; rows: number } | null }

/** The run's terminals, for the wire count after every test, pass or fail. */
let last: App | null = null
test.afterEach(async ({}, info) => {
  await new Promise((r) => setTimeout(r, 300))
  console.log(`WIRE [${info.project.name}] ${info.title}: ${JSON.stringify(last?.keys ?? {})} posts ${JSON.stringify(last?.posts ?? [])} (${info.status})`)
  last = null
})

async function boot(page: Page, width: number, opts: { big?: boolean; behind?: string; height?: number; longName?: boolean } = {}): Promise<App> {
  const resizes: Record<string, number> = {}
  const sockets: Sock[] = []
  // A small stand-in for the server's sessions: one size per session, set by
  // its claimer (a claim with a size, or its resize); a resize from anyone
  // else is ignored while somebody holds the claim; every viewer gets the
  // session's screen at its size.
  const sessions = new Map<string, { cols: number; rows: number; claimer: Sock | null; views: Set<{ sock: Sock; send: (m: string) => void }> }>()
  const sessionOf = (id: string) => {
    let v = sessions.get(id)
    if (!v) sessions.set(id, (v = { ...(opts.big ? { cols: 200, rows: 60 } : { cols: 80, rows: 24 }), claimer: null, views: new Set() }))
    return v
  }
  const resizeTo = (id: string, cols: number, rows: number) => {
    const v = sessionOf(id)
    if (v.cols === cols && v.rows === rows) return
    v.cols = cols
    v.rows = rows
    for (const x of v.views) x.send(screen(cols, rows))
  }
  const keys: Record<string, string> = {}
  const posts: string[] = []
  await page.setViewportSize({ width, height: opts.height ?? 900 })
  await installTauriShim(page)
  await installMockDaemon(page)
  const on = (path: string, json: unknown): Promise<void> => page.route(`http://${MOCK_HOST}:${MOCK_PORT}/cli/${path}**`, (r) => r.fulfill({ json }))
  await on('projects/list', [
    agent('atlas', '#a855f7'),
    agent('briar', '#22c55e'),
    agent('cedar', '#3b82f6'),
    // A name long enough that a narrow tile header folds its view picker into a menu.
    ...(opts.longName ? [agent(LONG, '#f59e0b')] : []),
  ])
  await on('workspace/ensure-pinned-chat', { sessionId: 's-main', claudeSessionId: 'c-main', resumedExisting: true, command: 'claude', args: [], cols: 100, rows: 30, reused: true, provider: 'claude' })
  await page.route(`http://${MOCK_HOST}:${MOCK_PORT}/cli/sessions/lookup-by-agent**`, (r) => {
    const agentName = new URL(r.request().url()).searchParams.get('agent') ?? 'x'
    return r.fulfill({ json: { sessionAlive: true, sessionId: `s-${agentName}` } })
  })
  await page.route(`http://${MOCK_HOST}:${MOCK_PORT}/cli/sessions/v2/spawn**`, (r) => {
    const b = (r.request().postDataJSON() ?? {}) as { agent_name?: string }
    return r.fulfill({ json: { sessionId: `s-${b.agent_name ?? 'x'}`, agentName: b.agent_name ?? 'x', cols: 100, rows: 30, reused: true } })
  })
  // The server's routes that write into a session: none may be called from the window.
  await page.route(new RegExp(`^http://${MOCK_HOST}:${MOCK_PORT}/cli/(thread/(post|resend|answer|void)|sessions/inject|inject)`), (r) => {
    posts.push(new URL(r.request().url()).pathname)
    return r.fulfill({ json: { ok: true } })
  })
  // Each terminal answers with a screen, and what reaches it is kept by session.
  await page.routeWebSocket(new RegExp(`^ws://${MOCK_HOST}:${MOCK_PORT}/`), (ws) => {
    const session = new URL(ws.url()).searchParams.get('session') ?? ''
    const sock: Sock = { session, at: Date.now(), resizes: 0, frames: [] }
    sockets.push(sock)
    const grid = /grid/.test(ws.url())
    const view = { sock, send: (msg: string) => ws.send(msg) }
    if (grid) {
      sessionOf(session).views.add(view)
      // The attach screen once connected, at the session's size (a big session: left at 200×60 by a big window).
      setTimeout(() => ws.send(SESSION_SCREEN(sessionOf(session))), 50)
    }
    ws.onClose(() => {
      sock.closed = true
      const v = sessions.get(session)
      v?.views.delete(view)
      if (v?.claimer === sock) v.claimer = null
    })
    ws.onMessage((m) => {
      try {
        const said = JSON.parse(String(m)) as { action?: string; text?: string; active?: boolean; cols?: number; rows?: number }
        if (said.action && said.action !== 'ack') sock.frames.push({ action: said.action, active: said.active, cols: said.cols, rows: said.rows })
        if (said.action === 'input') keys[session] = (keys[session] ?? '') + (said.text ?? '')
        const v = sessionOf(session)
        if (said.action === 'set_active') {
          if (said.active) {
            v.claimer = sock
            if (said.cols && said.rows) resizeTo(session, said.cols, said.rows)
          } else if (v.claimer === sock) v.claimer = null
        }
        if (said.action === 'resize') {
          resizes[session] = (resizes[session] ?? 0) + 1
          sock.resizes++
          if (said.cols && said.rows && (v.claimer === null || v.claimer === sock)) resizeTo(session, said.cols, said.rows)
        }
      } catch {
        /* binary acks */
      }
    })
  })
  await page.goto('/', { waitUntil: 'domcontentloaded' })
  await page.addStyleTag({ content: FREEZE_CSS })
  await expect(page.getByText('Connecting…')).toBeVisible({ timeout: 30_000 })
  await connectToMockDaemon(page)
  await expect(page.getByText('Connecting…')).toBeHidden({ timeout: 40_000 })
  await page.evaluate(async () => {
    const [view, nav, projects] = await Promise.all([import('/stores/page-view.ts'), import('/stores/nav-mode.ts'), import('/stores/projects.ts')])
    await projects.useProjectsStore.getState().fetchProjects()
    nav.useNavModeStore.setState({ mode: 'server', pending: null })
    view.usePageViewStore.getState().setPage('agents')
  })
  if (opts.behind) {
    // The agent's own page behind the window.
    await page.evaluate(async (id) => {
      const projects = await import('/stores/projects.ts')
      projects.useProjectsStore.getState().setActiveWorkspace(id, id.replace(/^p-/, 'w-'))
    }, opts.behind)
    await page.waitForTimeout(2500)
  }
  last = { page, keys, posts, resizes, sockets, size: (id: string) => (sessions.get(id) ? { cols: sessions.get(id)!.cols, rows: sessions.get(id)!.rows } : null) }
  return last
}

/** Who waits on the window's server, in this order (longest first): their main chats, or the session named after
 *  a colon ("p-atlas:p-atlas:sc:rev"). */
async function waiting(page: Page, ids: string[]): Promise<void> {
  await page.evaluate(async (ids) => {
    const a = await import('/stores/activity.ts')
    const sc = await import('/kessel/server-scope.ts')
    const st = a.activityStore(sc.primaryScope()) as unknown as { setState: (p: object) => void }
    const zero = { working: 0, monitoring: 0, waiting: 0, idle: 0, unverifiable: 0 }
    const workspaces = new Map<string, unknown>()
    const rows = new Map<string, unknown>()
    const now = Date.now()
    ids.forEach((entry, i) => {
      const [id, ...rest] = entry.split(':')
      const agentName = rest.length ? rest.join(':') : id
      workspaces.set(a.workspaceKey(id, null), { projectId: id, workspacePath: null, display: 'waiting', counts: { ...zero, waiting: 1 }, since: null, live: 1, busy: 0 })
      const since = now - (60 - i) * 60_000
      rows.set(`s-${agentName}`, { sessionId: `s-${agentName}`, agentName, projectId: id, workspacePath: null, harness: 'claude', display: 'waiting', lead: { state: 'waiting', outcome: 'none', since, promptId: null }, children: { subagents: 0, shells: 0, monitors: 0, crons: 0 }, waitsOnPerson: { since, on: 'permission' } })
    })
    st.setState({ supported: true, workspaces, rows })
  }, ids)
}

const triangle = (page: Page) => page.locator('[data-chrome="bar"] [data-ny-triangle]:visible')
const tabs = (page: Page) => page.locator('[data-chrome="bar"] [data-nav-group] [data-nav-tab]:visible')
const box = async (page: Page, sel: string) => page.locator(sel).first().boundingBox()

for (const width of [800, 1024, 1280, 1440, 1920])
  test(`guard: ${width} px: nobody waiting, nothing in the bar; then the triangle after the page buttons, which stay put`, async ({ page }) => {
    await boot(page, width)
    await page.waitForTimeout(800)
    await expect(triangle(page)).toHaveCount(0)
    const before = await tabs(page).evaluateAll((els) => els.map((e) => Math.round(e.getBoundingClientRect().left)))
    await waiting(page, ['p-atlas', 'p-briar'])
    await expect(triangle(page)).toHaveCount(1)
    await expect(triangle(page)).toHaveAccessibleName('2 agents need you: atlas, briar')
    await page.waitForTimeout(400)
    const after = await tabs(page).evaluateAll((els) => els.map((e) => Math.round(e.getBoundingClientRect().left)))
    expect(after).toEqual(before)
    const t = (await triangle(page).boundingBox())!
    const last = (await tabs(page).last().boundingBox())!
    const bar = (await box(page, '[data-chrome="bar"]'))!
    // After the page buttons, inside the bar, and as tall as a page icon's box allows.
    expect(t.x).toBeGreaterThan(last.x + last.width)
    expect(t.y).toBeGreaterThanOrEqual(bar.y - 0.5)
    expect(t.y + t.height).toBeLessThanOrEqual(bar.y + bar.height + 0.5)
    await waiting(page, [])
    await expect(triangle(page)).toHaveCount(0)
  })

/** Access to an agent taken away: gone from its server's list for this login. */
async function hide(page: Page, id: string): Promise<void> {
  await page.evaluate(async (id) => {
    const p = await import('/stores/projects.ts')
    p.useProjectsStore.setState((st: { projects: Array<{ id: string }> }) => ({ projects: st.projects.filter((x) => x.id !== id) }))
  }, id)
}
const inTerminal = (page: Page) => page.evaluate(() => !!document.activeElement?.closest('[data-terminal-container]'))
const allKeys = (app: App) => Object.values(app.keys).join('')
/** Waits until the cursor is in the window's terminal / on a row; a failure says where it was instead. */
async function cursorIn(page: Page, what: 'terminal' | 'row', timeout: number): Promise<void> {
  const test = what === 'terminal' ? '[data-ny-agent] [data-terminal-container]' : '[data-ny-row]'
  try {
    await expect.poll(() => page.evaluate((sel) => !!document.activeElement?.closest(sel), test), { timeout }).toBe(true)
  } catch {
    throw new Error(`the cursor never reached ${what === 'terminal' ? "the window's terminal" : 'a row'} in ${timeout} ms: it was on ${await where(page)}`)
  }
}
/** Where the cursor is now, in words (for a failure's message). */
const where = (page: Page) =>
  page.evaluate(() => {
    const a = document.activeElement
    if (!a || a === document.body) return 'the page'
    if (a.closest('[data-terminal-container]')) return `a terminal (${a.closest('[data-ny-agent]') ? 'the window' : 'behind'})`
    const row = a.closest('[data-ny-row]')?.getAttribute('data-ny-row')
    if (row) return `the row ${row.split('|')[1]}`
    return `${a.tagName.toLowerCase()} ${[...a.attributes].map((x) => x.name).filter((n) => n.startsWith('data-')).join(' ')}`
  })


const dialog = (page: Page) => page.locator('[data-ny-window]')
const gateLine = (page: Page) => page.locator('[data-ny-gate-line]')
const row = (page: Page, id: string) => page.locator(`[data-ny-row$="|${id}"] button`)
/** The view picker's choice, in whichever form the tile's bar draws it. */
const viewChoice = (page: Page, name: string) => {
  const bar = page.locator('[data-ny-agent]')
  return bar.getByRole('radio', { name, exact: true }).or(bar.getByRole('tab', { name, exact: true })).or(bar.getByRole('button', { name, exact: true })).first()
}
/** Enter pressed every 50 ms, from now, for `ms`. */
async function hammer(page: Page, ms = 6000): Promise<void> {
  const until = Date.now() + ms
  while (Date.now() < until) {
    await page.keyboard.press('Enter')
    await page.waitForTimeout(50)
  }
}
/** After the hammering, longer than any pause: the terminal still shut, and "1" and "y" typed reach nothing. */
async function stillShut(page: Page, app: App, before = ''): Promise<void> {
  await page.waitForTimeout(1100)
  await expect(gateLine(page)).toHaveAttribute('data-ny-gate-line', 'shut')
  await page.keyboard.type('1')
  await page.keyboard.type('y')
  await page.waitForTimeout(300)
  expect(allKeys(app)).toBe(before)
}
/** After the hammering, longer than any pause, when the person chose `session` (the hammering only kept its wait
 *  going): the gate open for it, none of the Enters arrived, and "1" and "y" typed now reach it and nothing else. */
async function chosenAfterAll(page: Page, app: App, session: string, before = ''): Promise<void> {
  await page.waitForTimeout(1100)
  await expect(gateLine(page)).toHaveAttribute('data-ny-gate-line', 'open')
  expect(allKeys(app)).toBe(before)
  await page.keyboard.type('1')
  await page.keyboard.type('y')
  await expect.poll(() => app.keys[session] ?? '').toBe('1y')
  await page.waitForTimeout(300)
  expect(allKeys(app).length).toBe(before.length + 2)
}
/** Narrow, the agent shown went and the list is back (no terminal at all), or the terminal still shut: "1" and "y"
 *  reach nothing. */
async function noneOrShut(page: Page, app: App, before: string): Promise<void> {
  await page.waitForTimeout(1100)
  if ((await gateLine(page).count()) > 0) await expect(gateLine(page)).toHaveAttribute('data-ny-gate-line', 'shut')
  await page.keyboard.type('1')
  await page.keyboard.type('y')
  await page.waitForTimeout(300)
  expect(allKeys(app)).toBe(before)
}
/** The window open by a click on the triangle and its first agent's terminal there. */
async function openByClick(page: Page): Promise<void> {
  await triangle(page).click()
  await expect(dialog(page)).toBeVisible()
  await expect(page.locator('[data-ny-agent] [data-terminal-container]')).toHaveCount(1, { timeout: 20_000 })
}
/** After a choice: its pause over, the cursor in the terminal. */
async function chosen(page: Page): Promise<void> {
  await cursorIn(page, 'terminal', 20_000)
  await expect(gateLine(page)).toHaveAttribute('data-ny-gate-line', 'open')
  await page.waitForTimeout(700)
}

test('guard: the window: the agent\'s own view flush beside the list; after a click it works as any terminal (keys, Esc, arrows, paste); Esc in the list closes it', async ({ page }) => {
  const app = await boot(page, 1440)
  await waiting(page, ['p-atlas', 'p-briar'])
  await openByClick(page)
  const list = (await box(page, '[data-ny-list]'))!
  const view = (await box(page, '[data-ny-agent] [data-tile]'))!
  expect(Math.abs(view.x - (list.x + list.width))).toBeLessThan(1.5)
  await expect(page.locator('[data-ny-window] [data-compose-bar]')).toHaveCount(0)
  await chosen(page)
  await page.keyboard.type('y')
  await page.keyboard.press('Escape')
  await page.keyboard.press('ArrowUp')
  await page.evaluate(() => {
    const dt = new DataTransfer()
    dt.setData('text/plain', 'pasted')
    document.activeElement?.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }))
  })
  await expect.poll(() => app.keys['s-p-atlas'] ?? '').toBe('y\u001b\u001b[Apasted')
  await expect(dialog(page)).toBeVisible()
  await row(page, 'p-briar').focus()
  await page.keyboard.press('Escape')
  await expect(dialog(page)).toBeHidden()
})

test('guard: opened from the keyboard: the cursor on the row, the terminal says it is shut; Enter every 50 ms for 6 s reaches nothing', async ({ page }) => {
  const app = await boot(page, 1440)
  await waiting(page, ['p-atlas', 'p-briar'])
  await triangle(page).focus()
  await page.keyboard.press('Enter')
  await expect(dialog(page)).toBeVisible()
  await cursorIn(page, 'row', 10_000)
  await expect(gateLine(page)).toHaveText('Click into the terminal to answer.', { timeout: 20_000 })
  await hammer(page)
  await stillShut(page, app)
  // Held (the browser repeats it): nothing either.
  await page.keyboard.down('Enter')
  await page.keyboard.down('Enter')
  await page.keyboard.down('Enter')
  await page.keyboard.up('Enter')
  await page.waitForTimeout(1500)
  expect(allKeys(app)).toBe('')
})

// The Enter that opened it counts: a second one right after it (and a third) is Enter again and again.
for (const gap of [50, 200, 450])
  test(`guard: opened from the keyboard, Enter again ${gap} ms later: the first row is not chosen`, async ({ page }) => {
    const app = await boot(page, 1440)
    await waiting(page, ['p-atlas', 'p-briar'])
    // The page's own times of the Enters (the gap is what the window sees, not the test's wait).
    await page.evaluate(() => {
      const w = window as unknown as { __enters: number[] }
      w.__enters = []
      window.addEventListener('keydown', (e) => void (e.key === 'Enter' && w.__enters.push(performance.now())), true)
    })
    await triangle(page).focus()
    await page.keyboard.press('Enter')
    await expect(dialog(page)).toBeVisible()
    await page.waitForFunction((g) => {
      const t = (window as unknown as { __enters: number[] }).__enters
      return t.length > 0 && performance.now() - t[0] >= g - 30
    }, gap)
    await page.keyboard.press('Enter')
    const gaps = await page.evaluate(() => (window as unknown as { __enters: number[] }).__enters)
    expect(gaps.length).toBe(2)
    expect(gaps[1] - gaps[0], 'the second Enter came within the pause').toBeLessThan(500)
    await stillShut(page, app)
  })

// Every way the person opens it: Enter pressed every 50 ms from that moment for 6 s reaches nothing; once they stop,
// it opens (a key typed after the pause arrives).
const OPENERS: Array<[string, (page: Page) => Promise<void>]> = [
  ['a click on the triangle', async (page) => {
    await triangle(page).click()
  }],
  ['a click on a row', async (page) => {
    await triangle(page).focus()
    await page.keyboard.press('Enter')
    await expect(row(page, 'p-briar')).toBeVisible()
    await row(page, 'p-briar').click()
  }],
  ['Enter on a row', async (page) => {
    await triangle(page).focus()
    await page.keyboard.press('Enter')
    await cursorIn(page, 'row', 10_000)
    // Not straight after the Enter that opened the window (that's one press
    // again and again, and chooses nothing).
    await page.waitForTimeout(600)
    await page.keyboard.press('Enter')
  }],
  ['Terminal clicked in the view picker', async (page) => {
    await openByClick(page)
    await viewChoice(page, 'Thread').click()
    await page.waitForTimeout(300)
    await viewChoice(page, 'Terminal').click()
  }],
  ['a click on the shut terminal (its picture)', async (page) => {
    await triangle(page).focus()
    await page.keyboard.press('Enter')
    await expect(page.locator('[data-ny-agent] [data-terminal-container]')).toHaveCount(1, { timeout: 20_000 })
    await expect(page.locator('[data-ny-agent] [data-terminal-shut-layer]')).toHaveCount(1)
    await page.locator('[data-ny-agent] [data-terminal-shut-layer]').click()
  }],
]
for (const [how, open] of OPENERS)
  test(`guard: opened by ${how}: Enter every 50 ms for 6 s reaches nothing; after a pause, typing arrives`, async ({ page }) => {
    const app = await boot(page, 1440)
    await waiting(page, ['p-atlas', 'p-briar'])
    await open(page)
    await hammer(page)
    // Every opener above is a choice (the triangle's click chooses the first agent, by design): the hammering only
    // kept its wait going. Once it stops, the chosen one opens; none of the Enters arrive, typing after does.
    const chosenOne = how === 'a click on a row' ? 'p-briar' : 'p-atlas'
    await chosenAfterAll(page, app, `s-${chosenOne}`)
  })

// Moves the person didn't make, while Enter is pressed every 50 ms: nothing reaches the next terminal.
for (const width of [1440, 800]) {
  test(`guard: ${width} px: the agent shown goes while Enter is pressed again and again: nothing reaches the next one`, async ({ page }) => {
    const app = await boot(page, width)
    await waiting(page, ['p-atlas', 'p-briar'])
    await triangle(page).click()
    if (width === 800) await row(page, 'p-atlas').click()
    await chosen(page)
    const going = hammer(page)
    await page.waitForTimeout(400)
    const before = app.keys['s-p-atlas'] ?? ''
    await hide(page, 'p-atlas')
    await waiting(page, ['p-briar'])
    await going
    await page.waitForTimeout(300)
    expect(app.keys['s-p-briar'] ?? '').toBe('')
    expect((app.keys['s-p-atlas'] ?? '').length).toBeGreaterThanOrEqual(before.length)
    expect(await inTerminal(page)).toBe(false)
    await noneOrShut(page, app, allKeys(app))
    expect(app.keys['s-p-briar'] ?? '').toBe('')
  })

  test(`guard: ${width} px: the asking session changes while Enter is pressed again and again: nothing reaches the new one`, async ({ page }) => {
    const app = await boot(page, width)
    await waiting(page, ['p-atlas'])
    await triangle(page).click()
    if (width === 800) await row(page, 'p-atlas').click()
    await chosen(page)
    const going = hammer(page)
    await page.waitForTimeout(400)
    await waiting(page, ['p-atlas:p-atlas:sc:rev'])
    await going
    await page.waitForTimeout(300)
    expect(app.keys['s-p-atlas:sc:rev'] ?? '').toBe('')
    expect(await inTerminal(page)).toBe(false)
    await noneOrShut(page, app, allKeys(app))
    expect(app.keys['s-p-atlas:sc:rev'] ?? '').toBe('')
  })
}

test('guard: Tab to another row and Enter: that row is chosen; Tab never leads into a terminal', async ({ page }) => {
  const app = await boot(page, 1440)
  await waiting(page, ['p-atlas', 'p-briar'])
  await triangle(page).focus()
  await page.keyboard.press('Enter')
  await cursorIn(page, 'row', 10_000)
  for (let i = 0; i < 12; i++) {
    await page.keyboard.press('Tab')
    await page.keyboard.type('x')
  }
  await page.waitForTimeout(300)
  expect(allKeys(app)).toBe('')
  // Not straight after the Enter that opened the window (that one counts: one press again and again chooses nothing).
  await page.waitForTimeout(600)
  await row(page, 'p-briar').focus()
  await page.keyboard.press('Enter')
  await chosen(page)
  await page.keyboard.type('y')
  await expect.poll(() => app.keys['s-p-briar'] ?? '').toBe('y')
  expect(app.keys['s-p-atlas'] ?? '').toBe('')
})

test('guard: a new question in the same session: a second Enter 100 ms later is dropped; one 700 ms later arrives', async ({ page }) => {
  const app = await boot(page, 1440)
  await waiting(page, ['p-atlas'])
  await openByClick(page)
  await chosen(page)
  await page.keyboard.press('Enter')
  await expect.poll(() => app.keys['s-p-atlas'] ?? '').toBe('\r')
  // Question 2: the server says it waits since a new moment.
  await page.waitForTimeout(50)
  await waiting(page, ['p-atlas'])
  await page.waitForTimeout(100)
  await page.keyboard.press('Enter')
  await page.waitForTimeout(300)
  expect(app.keys['s-p-atlas'] ?? '').toBe('\r')
  await page.waitForTimeout(400)
  await page.keyboard.press('Enter')
  await expect.poll(() => app.keys['s-p-atlas'] ?? '').toBe('\r\r')
})

test('guard: the app losing focus shuts it; back to the same question it opens again', async ({ page }) => {
  const app = await boot(page, 1440)
  await waiting(page, ['p-atlas'])
  await openByClick(page)
  await chosen(page)
  await page.evaluate(() => window.dispatchEvent(new Event('blur')))
  await page.keyboard.type('n')
  await page.waitForTimeout(200)
  expect(allKeys(app)).toBe('')
  await page.evaluate(() => window.dispatchEvent(new Event('focus')))
  await page.waitForTimeout(700)
  await page.keyboard.type('y')
  await expect.poll(() => allKeys(app)).toBe('y')
})

// Thread, Chatter and Heartbeats are for reading: no message box, and nothing typed there reaches the session.
for (const name of ['Thread', 'Chatter', 'Heartbeats'])
  test(`guard: ${name} in the window: no message box; an empty Enter, text and Enter, and the control keys send nothing`, async ({ page }) => {
    const app = await boot(page, 1440)
    await waiting(page, ['p-atlas'])
    await openByClick(page)
    await chosen(page)
    await viewChoice(page, name).click()
    await page.waitForTimeout(500)
    await expect(page.locator('[data-ny-window] [data-compose-bar]')).toHaveCount(0)
    await page.locator('[data-ny-agent] [data-tile]').click({ position: { x: 200, y: 200 } })
    await page.keyboard.press('Enter')
    await page.keyboard.type('yes')
    await page.keyboard.press('Enter')
    for (const k of ['Control+C', 'Control+B', 'Control+X', 'Control+S']) await page.keyboard.press(k)
    await hammer(page, 1500)
    await page.waitForTimeout(300)
    await expect(dialog(page)).toBeVisible()
    expect(allKeys(app)).toBe('')
    expect(app.posts).toEqual([])
    // Back to Terminal from the keyboard: still shut.
    await viewChoice(page, 'Terminal').focus()
    await page.keyboard.press('Enter')
    await page.waitForTimeout(800)
    await page.keyboard.type('n')
    expect(allKeys(app)).toBe('')
    await stillShut(page, app)
  })

const layer = (page: Page) => page.locator('[data-ny-agent] [data-terminal-shut-layer]')

test('guard: a click on a row, then typing 300 ms later with nothing else touched: it arrives', async ({ page }) => {
  const app = await boot(page, 1440)
  await waiting(page, ['p-atlas', 'p-briar'])
  await triangle(page).focus()
  await page.keyboard.press('Enter')
  await expect(page.locator('[data-ny-agent] [data-terminal-container]')).toHaveCount(1, { timeout: 20_000 })
  await row(page, 'p-briar').click()
  await expect(page.locator('[data-ny-agent] [data-terminal-container]')).toHaveCount(1, { timeout: 20_000 })
  await page.waitForTimeout(300)
  await page.keyboard.type('y')
  await expect.poll(() => app.keys['s-p-briar'] ?? '').toBe('y')
})

test('guard: the shut terminal is a picture: a drag, right, middle or ⌘-click on it opens nothing; a plain click does', async ({ page }) => {
  const app = await boot(page, 1440)
  await waiting(page, ['p-atlas'])
  await triangle(page).focus()
  await page.keyboard.press('Enter')
  await expect(layer(page)).toHaveCount(1, { timeout: 20_000 })
  const b = (await layer(page).boundingBox())!
  const at = { x: b.x + b.width / 2, y: b.y + b.height / 2 }
  await page.mouse.move(at.x, at.y)
  await page.mouse.down()
  await page.mouse.move(at.x + 40, at.y + 5, { steps: 4 })
  await page.mouse.up()
  await layer(page).click({ button: 'right' })
  await layer(page).click({ button: 'middle' })
  await layer(page).click({ modifiers: ['Meta'] })
  await page.waitForTimeout(400)
  await expect(layer(page)).toHaveCount(1)
  await page.keyboard.type('n')
  expect(allKeys(app)).toBe('')
  // Past the system's double-click time: a click there now is a first click
  // again (one soon after counts as a second, and opens nothing).
  await page.waitForTimeout(1000)
  await layer(page).click({ position: { x: 20, y: 20 } })
  await cursorIn(page, 'terminal', 20_000)
  await page.waitForTimeout(300)
  await page.keyboard.type('y')
  await expect.poll(() => allKeys(app)).toBe('y')
})

test('guard: Space and Enter during the wait after a click: no new choice, nothing sent', async ({ page }) => {
  const app = await boot(page, 1440)
  await waiting(page, ['p-atlas', 'p-briar'])
  await triangle(page).focus()
  await page.keyboard.press('Enter')
  await expect(page.locator('[data-ny-agent] [data-terminal-container]')).toHaveCount(1, { timeout: 20_000 })
  await row(page, 'p-briar').click()
  await page.keyboard.press('Space')
  await page.keyboard.press('Enter')
  await page.waitForTimeout(800)
  expect(allKeys(app)).toBe('')
})

test('guard: Enter in the same moment as the triangle is clicked: nothing reaches the terminal behind', async ({ page }) => {
  const app = await boot(page, 1440)
  await waiting(page, ['p-atlas', 'p-briar'])
  // The page's own terminal behind holds the cursor (atlas, shown on the Agents page).
  await page.locator('[data-terminal-container]').first().click()
  await page.waitForTimeout(300)
  const before = allKeys(app)
  // The click and a key in the very same moment: the key goes where the
  // cursor is right after the click, before anything is drawn.
  await page.evaluate(() => {
    document.querySelector<HTMLElement>('[data-chrome="bar"] [data-ny-triangle]')?.click()
    const at = document.activeElement ?? document.body
    at.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', code: 'Enter', bubbles: true, cancelable: true }))
  })
  await page.waitForTimeout(600)
  expect(allKeys(app)).toBe(before)
})

test('guard: text put in by the system (dictation, Services) while shut: nothing reaches the session', async ({ page }) => {
  const app = await boot(page, 1440)
  await waiting(page, ['p-atlas'])
  await triangle(page).focus()
  await page.keyboard.press('Enter')
  await expect(layer(page)).toHaveCount(1, { timeout: 20_000 })
  await page.keyboard.insertText('dictated words')
  await page.evaluate(() => document.execCommand('insertText', false, 'more'))
  await page.waitForTimeout(400)
  expect(allKeys(app)).toBe('')
})


test('guard: typing steadily every 100 ms across a new question: nothing lands in it, nor what is typed after a pause, until a click into the terminal', async ({ page }) => {
  const app = await boot(page, 1440)
  await waiting(page, ['p-atlas'])
  await openByClick(page)
  await chosen(page)
  await page.keyboard.type('a')
  await expect.poll(() => app.keys['s-p-atlas'] ?? '').toBe('a')
  let changed = false
  const until = Date.now() + 3000
  for (let i = 0; Date.now() < until; i++) {
    if (!changed && i === 5) {
      // The question changes while the person is still typing.
      await waiting(page, ['p-atlas'])
      changed = true
    }
    await page.keyboard.type('b')
    await page.waitForTimeout(100)
  }
  const before = app.keys['s-p-atlas'] ?? ''
  // Typed before the new question arrived may have gone in; nothing after it.
  expect(before.replace(/^a/, '').length).toBeLessThanOrEqual(6)
  await page.waitForTimeout(700)
  await page.keyboard.type('2')
  await page.waitForTimeout(700)
  await page.keyboard.press('Enter')
  await page.waitForTimeout(700)
  expect(app.keys['s-p-atlas'] ?? '').toBe(before)
  await expect(gateLine(page)).toHaveText('Click into the terminal to answer.')
  await page.locator('[data-ny-agent] [data-terminal-container]').click()
  await cursorIn(page, 'terminal', 5_000)
  await page.keyboard.type('1')
  await expect.poll(() => (app.keys['s-p-atlas'] ?? '').endsWith('1')).toBe(true)
  expect((app.keys['s-p-atlas'] ?? '').length).toBe(before.length + 1)
})

test('guard: a session bigger than the window, shut: shown small with its label; the click makes it full size and sends no input', async ({ page }) => {
  const app = await boot(page, 1440, { big: true })
  await waiting(page, ['p-atlas'])
  // Only the window's own terminal counts (the page behind sizes its own).
  const since = Date.now()
  const windowResizes = (): number => app.sockets.filter((x) => x.session === 's-p-atlas' && x.at >= since).reduce((n, x) => n + x.resizes, 0)
  await triangle(page).focus()
  await page.keyboard.press('Enter')
  const label = page.locator('[data-ny-agent] [data-terminal-passive-pill]')
  await expect(label).toHaveText('Shown small to fit. Click to see it full size.', { timeout: 20_000 })
  // The label covers no row: the grid ends above it.
  const pic = (await page.locator('[data-ny-agent] [data-terminal-picture]').boundingBox())!
  const lb = (await label.boundingBox())!
  expect(lb.x).toBeLessThan(pic.x + 40)
  expect(app.sockets.some((x) => x.session === 's-p-atlas' && x.at >= since)).toBe(true)
  expect(windowResizes()).toBe(0)
  await layer(page).click({ position: { x: 30, y: 30 } })
  // Full size: the window's own size is asked for, and the label goes.
  await expect.poll(windowResizes, { timeout: 10_000 }).toBeGreaterThan(0)
  await expect(label).toHaveCount(0, { timeout: 10_000 })
  await page.waitForTimeout(500)
  expect(allKeys(app)).toBe('')
})


// ── The size: a picture never chosen claims nothing; a choice claims once and holds it while it stands. ──
const ATLAS = 's-p-atlas'
const windowSocks = (app: App, since: number) => app.sockets.filter((x) => x.session === ATLAS && x.at >= since)
const behindSocks = (app: App, since: number) => app.sockets.filter((x) => x.session === ATLAS && x.at < since)
const framesOf = (socks: Sock[]) => socks.flatMap((x) => x.frames)
const claimsOf = (socks: Sock[]) => framesOf(socks).filter((f) => f.action === 'set_active' && f.active === true).length
const sizeFrames = (socks: Sock[]) => framesOf(socks).filter((f) => f.action === 'resize' || (f.action === 'set_active' && f.active === true)).length
/** The terminal area of the window: more than one colour (never a blank square). */
async function notBlank(page: Page): Promise<void> {
  const { PNG } = await import('pngjs')
  const b = (await page.locator('[data-ny-agent] [data-terminal-picture]').boundingBox())!
  const png = PNG.sync.read(await page.screenshot({ clip: b }))
  const colours = new Set<number>()
  for (let i = 0; i < png.data.length && colours.size < 3; i += 4 * 7) colours.add((png.data[i] << 16) | (png.data[i + 1] << 8) | png.data[i + 2])
  expect(colours.size, 'the terminal area is one flat colour').toBeGreaterThan(1)
}
/** Opened from the keyboard, the agent shown, its terminal shut (narrow: Space on its row). */
async function openShut(page: Page, width: number): Promise<void> {
  await triangle(page).focus()
  await page.keyboard.press('Enter')
  await expect(dialog(page)).toBeVisible()
  if (width < 960) {
    await cursorIn(page, 'row', 10_000)
    await page.keyboard.press(' ')
  }
  await expect(layer(page)).toHaveCount(1, { timeout: 20_000 })
}
/** Shut and shown small: the whole grid inside the box, its last row on screen, the label beside it. */
async function smallAndWhole(page: Page): Promise<void> {
  const label = page.locator('[data-ny-agent] [data-terminal-passive-pill]')
  await expect(label).toHaveText('Shown small to fit. Click to see it full size.', { timeout: 20_000 })
  const box = (await page.locator('[data-ny-agent] [data-terminal-container]').boundingBox())!
  const grid = (await page.locator('[data-ny-agent] [data-terminal-container] [style*="scale("]').first().boundingBox())!
  const lb = (await label.boundingBox())!
  expect(grid.y + grid.height).toBeLessThanOrEqual(lb.y + 1)
  expect(lb.y + lb.height).toBeLessThanOrEqual(box.y + box.height + 1)
  await notBlank(page)
}

for (const width of [1440, 800])
  test(`guard: ${width} px, the agent's own page behind: opened shut, nothing claimed; chosen, the window's size once, held; closed, nothing from the page by itself, a click gives it its size back; opened again, nothing claimed`, async ({ page }) => {
    const app = await boot(page, width, { big: true, behind: 'p-atlas' })
    await waiting(page, ['p-atlas'])
    const behindSize = app.size(ATLAS)
    const since = Date.now()
    // Opened, shut: small and whole; nothing from the window's pane; the page keeps its size.
    await openShut(page, width)
    await smallAndWhole(page)
    await page.waitForTimeout(1500)
    expect(sizeFrames(windowSocks(app, since))).toBe(0)
    expect(app.size(ATLAS)).toEqual(behindSize)
    // Chosen: the window's size, once; the page behind doesn't take it back while the choice stands.
    await layer(page).click({ position: { x: 30, y: 30 } })
    await expect.poll(() => claimsOf(windowSocks(app, since)), { timeout: 10_000 }).toBe(1)
    const chosenAt = Date.now()
    await page.waitForTimeout(2000)
    expect(claimsOf(windowSocks(app, since))).toBe(1)
    expect(app.size(ATLAS)).not.toEqual(behindSize)
    const behindClaimsBefore = claimsOf(behindSocks(app, since))
    expect(behindSocks(app, since).flatMap((x) => x.frames).filter((f) => f.action === 'set_active' && f.active).length).toBe(behindClaimsBefore)
    expect(chosenAt).toBeGreaterThan(since)
    // Closed: nothing from the page behind by itself (it may not take the
    // size from another device or person); the window's size stays.
    const windowSize = app.size(ATLAS)
    const behindFrames = sizeFrames(behindSocks(app, since))
    await page.getByRole('button', { name: /close/i }).click()
    await expect(dialog(page)).toBeHidden()
    await page.waitForTimeout(2000)
    expect(sizeFrames(behindSocks(app, since))).toBe(behindFrames)
    expect(app.size(ATLAS)).toEqual(windowSize)
    // A click into it: its own size back (the one its claim carries).
    await page.locator('[data-terminal-container]').first().click()
    await expect.poll(() => claimsOf(behindSocks(app, since)), { timeout: 10_000 }).toBe(behindClaimsBefore + 1)
    const own = framesOf(behindSocks(app, since)).filter((f) => f.action === 'set_active' && f.active && f.cols).at(-1)!
    await expect.poll(() => app.size(ATLAS), { timeout: 10_000 }).toEqual({ cols: own.cols, rows: own.rows })
    const pageSize = app.size(ATLAS)
    // Opened again: shut, nothing claimed (no restore of the old claim); the
    // picture shows the page's own size now (shown small only if that is
    // bigger than the window), never blank.
    const again = Date.now()
    await openShut(page, width)
    await page.waitForTimeout(1500)
    await notBlank(page)
    await page.waitForTimeout(1500)
    expect(sizeFrames(windowSocks(app, again))).toBe(0)
    expect(app.size(ATLAS)).toEqual(pageSize)
    expect(allKeys(app)).toBe('')
  })

test('guard: chosen, then a new question and the app away and back: the claim and the size are held, nothing on the wire in between', async ({ page }) => {
  const app = await boot(page, 1440, { big: true })
  await waiting(page, ['p-atlas'])
  const since = Date.now()
  await openByClick(page)
  await chosen(page)
  await expect.poll(() => claimsOf(windowSocks(app, since)), { timeout: 10_000 }).toBeGreaterThan(0)
  await page.waitForTimeout(500)
  const n = framesOf(windowSocks(app, since)).filter((f) => f.action === 'set_active' || f.action === 'resize').length
  const size = app.size(ATLAS)
  // A new question: shut for a moment, open again by itself.
  await waiting(page, ['p-atlas'])
  await page.waitForTimeout(1200)
  // The app away and back.
  await page.evaluate(() => window.dispatchEvent(new Event('blur')))
  await page.waitForTimeout(400)
  await page.evaluate(() => window.dispatchEvent(new Event('focus')))
  await page.waitForTimeout(1200)
  expect(framesOf(windowSocks(app, since)).filter((f) => f.action === 'set_active' || f.action === 'resize').length).toBe(n)
  expect(app.size(ATLAS)).toEqual(size)
  await expect(page.locator('[data-ny-agent] [data-terminal-passive-pill]')).toHaveCount(0)
})

test('guard: another agent chosen: the first one lets its claim go', async ({ page }) => {
  const app = await boot(page, 1440, { big: true })
  await waiting(page, ['p-atlas', 'p-briar'])
  const since = Date.now()
  await openByClick(page)
  await chosen(page)
  await expect.poll(() => claimsOf(windowSocks(app, since)), { timeout: 10_000 }).toBeGreaterThan(0)
  await row(page, 'p-briar').click()
  // Let go: a release, or its socket gone (the server drops a claimer that leaves).
  const released = (): boolean =>
    windowSocks(app, since).every((x) => x.closed || x.frames.filter((f) => f.action === 'set_active').at(-1)?.active !== true)
  await expect.poll(released, { timeout: 10_000 }).toBe(true)
})

// The round everybody makes ten times a day: chosen, closed, opened again. The second opening starts with no choice.
for (const how of ['keyboard', 'triangle'] as const)
  test(`guard: chosen, closed, opened again by ${how}: Enter every 50 ms for 3 s, then "1" and "y", reach nothing before a choice`, async ({ page }) => {
    const app = await boot(page, 1440)
    await waiting(page, ['p-atlas', 'p-briar'])
    await openByClick(page)
    await chosen(page)
    await page.getByRole('button', { name: /close/i }).click()
    await expect(dialog(page)).toBeHidden()
    await page.waitForTimeout(800)
    const before = allKeys(app)
    if (how === 'keyboard') {
      await triangle(page).focus()
      await page.keyboard.press('Enter')
    } else {
      // A click on the triangle is a choice of the first agent by design: its question is the one it shows now,
      // and nothing reaches it during the click's wait (every Enter makes it wait again).
      await triangle(page).click()
    }
    await expect(dialog(page)).toBeVisible()
    await hammer(page, 3000)
    // By the keyboard nothing is chosen at all: still shut, nothing arrives. By the triangle the first agent is (by
    // design), on the question it shows now: the hammering only kept its wait going; none of the Enters arrive,
    // typing after it does, there and nowhere else.
    if (how === 'keyboard') await stillShut(page, app, before)
    else await chosenAfterAll(page, app, 's-p-atlas', before)
  })

// Shut and after the click, the terminal's first line stands at the very same place (a grid that fits, and one shown
// small: the same left edge and top inset), at any window size.
const gridOrigin = async (page: Page): Promise<{ x: number; y: number }> => {
  const b = (await page.locator('[data-ny-agent] [data-terminal-container] [style*="scale("]').first().boundingBox())!
  return { x: Math.round(b.x * 100) / 100, y: Math.round(b.y * 100) / 100 }
}
for (const [width, height] of [[1440, 900], [800, 900], [1440, 873]] as const)
  for (const big of [false, true])
    test(`guard: ${width}×${height}, ${big ? 'shown small' : 'a grid that fits'}: the first line shut and after the click at the same place`, async ({ page }) => {
      await boot(page, width, { big, height })
      await waiting(page, ['p-atlas'])
      await openShut(page, width)
      await page.waitForTimeout(1500)
      const shut = await gridOrigin(page)
      await layer(page).click({ position: { x: 30, y: 30 } })
      await expect(layer(page)).toHaveCount(0, { timeout: 10_000 })
      await page.waitForTimeout(1500)
      expect(await gridOrigin(page)).toEqual(shut)
    })

// A narrow header folds the view picker into a menu (drawn under the page's body, outside the window): Terminal
// clicked there opens the gate as the capsule does; picked from the keyboard there, it stays shut.
test('guard: narrow, the folded view menu: Terminal by the keyboard leaves it shut; clicked, it opens', async ({ page }) => {
  const app = await boot(page, 400, { longName: true })
  await waiting(page, [`p-${LONG}`])
  await openShut(page, 400)
  await expect(page.locator('[data-ny-agent] [data-tile-pick="compact"]')).toHaveCount(1, { timeout: 10_000 })
  const menu = page.locator('[data-ny-agent] [data-testid="tile-view-menu"]')
  await expect(menu).toBeVisible({ timeout: 10_000 })
  const pick = async (name: string, by: 'click' | 'keyboard'): Promise<void> => {
    await menu.click()
    const item = page.getByRole('menuitemradio', { name, exact: true })
    await expect(item).toBeVisible()
    if (by === 'click') await item.click()
    else {
      await item.focus()
      await page.keyboard.press('Enter')
    }
  }
  await pick('Thread', 'click')
  await page.waitForTimeout(300)
  await pick('Terminal', 'keyboard')
  await stillShut(page, app)
  await pick('Thread', 'click')
  await page.waitForTimeout(300)
  await pick('Terminal', 'click')
  await chosen(page)
  await page.keyboard.type('y')
  await expect.poll(() => app.keys[`s-p-${LONG}`] ?? '').toBe('y')
})

test('guard: closing the app with the window open and an agent at work: its question lies over the window, Enter on it quits nothing, Cancel leads back', async ({ page }) => {
  // The shell's side of closing: what the app hears of it, and how often it closes its window.
  await page.addInitScript(() => {
    const w = window as unknown as { __close?: number; __closed: number }
    w.__closed = 0
    type Shell = { invoke: (cmd: string, args?: { event?: string; handler?: number }) => Promise<unknown> }
    let shell: Shell | undefined
    Object.defineProperty(window, '__TAURI_INTERNALS__', {
      configurable: true,
      get: () => shell,
      set: (v: Shell) => {
        const invoke = v.invoke
        v.invoke = (cmd, args) => {
          if (cmd === 'plugin:event|listen' && args?.event === 'tauri://close-requested') w.__close = args.handler
          if (cmd !== 'plugin:window|destroy') return invoke(cmd, args)
          w.__closed++
          return Promise.resolve(null)
        }
        shell = v
      },
    })
  })
  const closed = () => page.evaluate(() => (window as unknown as { __closed: number }).__closed)
  await boot(page, 1440)
  await waiting(page, ['p-atlas'])
  await openByClick(page)
  await chosen(page)
  await page.evaluate(async () => {
    const { useActiveAgentsStore } = await import('/stores/active-agents.ts')
    useActiveAgentsStore.setState({ agents: new Map([['t1', { terminalId: 't1', tabId: 'tab', tabTitle: 'atlas', command: 'claude', status: 'active' }]]) as never, pollOnce: async () => {} })
    const w = window as unknown as { __close?: number; __TAURI_INTERNALS__: { runCallback: (id: number, e: object) => void } }
    if (w.__close === undefined) throw new Error('the app does not listen for its window being closed')
    w.__TAURI_INTERNALS__.runCallback(w.__close, { event: 'tauri://close-requested', id: 1, payload: null })
  })
  const question = page.getByRole('alertdialog', { name: 'Active Agents Running' })
  await expect(question).toBeVisible()
  await expect(question).toBeFocused()
  const cancel = question.getByRole('button', { name: 'Cancel', exact: true })
  const at = (await cancel.boundingBox())!
  const top = () => page.evaluate(([x, y]) => document.elementFromPoint(x, y)?.closest('[role="alertdialog"], [data-ny-window]')?.getAttribute('role') ?? 'something else', [at.x + at.width / 2, at.y + at.height / 2])
  expect(await top()).toBe('alertdialog')
  await page.keyboard.press('Enter')
  await page.waitForTimeout(700)
  await expect(question).toBeVisible()
  expect(await closed()).toBe(0)
  await cancel.click()
  await expect(question).toHaveCount(0)
  await expect(dialog(page)).toBeVisible()
  await expect.poll(() => page.evaluate(() => !!document.activeElement?.closest('[data-dialog-box]')?.querySelector('[data-ny-window], [data-ny-agent]') || !!document.activeElement?.closest('[data-ny-window]'))).toBe(true)
  expect(await closed()).toBe(0)
})
