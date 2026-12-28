// Home → Tickets, a ticket of another server than the window's, which answers after three seconds. Its reply box
// takes the cursor only from somebody who has done nothing since they opened it: words typed into the search field
// meanwhile stay there, and Enter sends no comment. Real keys, in the real app.
import { expect, test, type Page } from '@playwright/test'
import { connectToMockDaemon, FREEZE_CSS, installMockDaemon, installTauriShim } from './mock-daemon'

const SERVER = 'studio.example.invalid'
const LOADS_MS = 3000
const TICKET = {
  id: 'aaaaaaaa-0000-4000-8000-000000000001', projectId: 'p-atlas', sessionId: null, sessionKind: null, agentName: 'atlas', kind: 'question', title: 'Which paper for the menu?', body: 'Pick one.', options: null,
  priority: 0, status: 'waiting', answer: null, createdAt: 1700000000, updatedAt: 1700000000, answeredAt: null, commentCount: 0, assignees: ['sam'], projectPath: '/srv/atlas', projectName: 'atlas', linked: true,
}

async function boot(page: Page): Promise<{ comments: unknown[]; asked: () => number }> {
  const comments: unknown[] = []
  let asked = 0
  await installTauriShim(page)
  await installMockDaemon(page)
  await page.route(`https://${SERVER}/**`, async (r) => {
    const headers = { 'access-control-allow-origin': '*', 'access-control-allow-headers': r.request().headers()['access-control-request-headers'] ?? '*', 'access-control-allow-methods': '*' }
    const path = new URL(r.request().url()).pathname
    if (r.request().method() === 'OPTIONS') return r.fulfill({ status: 204, headers })
    if (path.endsWith('/feedback/comment')) comments.push(r.request().postDataJSON())
    if (!path.endsWith('/feedback/show')) return r.fulfill({ headers, json: { ok: true, username: 'sam', owner: false, role: 'member' } })
    asked++
    await new Promise((done) => setTimeout(done, LOADS_MS))
    return r.fulfill({ headers, json: { ...TICKET, workspace: 'atlas', comments: [], canonicalSessionId: null } })
  })
  await page.goto('/', { waitUntil: 'domcontentloaded' })
  await page.addStyleTag({ content: FREEZE_CSS })
  await expect(page.getByText('Connecting…')).toBeVisible({ timeout: 30_000 })
  await connectToMockDaemon(page)
  await expect(page.getByText('Connecting…')).toBeHidden({ timeout: 40_000 })
  await page.evaluate(async ([server, ticket]) => {
    const [scope, hosts, tickets, instance, nav, view] = await Promise.all([
      import('/kessel/server-scope.ts'), import('/stores/connect-host.ts'), import('/lib/home-tickets.ts'), import('/stores/home-tickets-instance.ts'), import('/stores/nav-mode.ts'), import('/stores/page-view.ts'),
    ])
    // Signed in there with a login, and its list is read: only the ticket itself still has to load.
    scope.setOwnerKeyProbe(() => false)
    const engine = instance.homeTicketsEngine()
    Object.assign(engine, { refresh: async () => {}, setShowClosed: async () => {}, acquire: () => () => {} })
    const store = hosts.useConnectHostStore
    store.setState({ hosts: [...store.getState().hosts, { id: 'studio', label: 'Studio', hostname: server, port: 443, secure: true, token: 'made-up', username: 'sam', remember: false, lastConnectedAt: null }] })
    engine.store.setState({ order: [server], servers: { [server]: { hostKey: server, label: 'Studio', state: 'live', rows: tickets.tagRows(server, 'Studio', [ticket]), count: 1, fetchedAt: Date.now(), detail: null } } })
    nav.useNavModeStore.setState({ mode: 'home', pending: null })
    view.usePageViewStore.getState().setPage('feedback')
  }, [SERVER, TICKET] as const)
  await expect(page.getByTestId('home-tickets')).toBeVisible()
  return { comments, asked: () => asked }
}

const reply = (page: Page) => page.getByTestId('ticket-compose').locator('textarea')

test('guard: words typed into the search field while a ticket of another server loads all stay there, and Enter sends no comment', async ({ page }) => {
  const app = await boot(page)
  await page.locator('[data-home-ticket-row]').getByText(TICKET.title).click()
  await expect(page.getByText('Loading the discussion…')).toBeVisible()
  const search = page.getByRole('searchbox', { name: 'Search tickets' })
  await search.click()
  // Longer than it loads.
  await page.keyboard.type('which paper', { delay: 400 })
  await expect(reply(page)).toBeVisible()
  await page.keyboard.press('Enter')
  await page.waitForTimeout(500)
  expect({ search: await search.inputValue(), reply: await reply(page).inputValue(), comments: app.comments, asked: app.asked() }).toEqual({ search: 'which paper', reply: '', comments: [], asked: 1 })
})

for (const clicks of [1, 2])
  test(`guard: ${clicks === 1 ? 'clicked' : 'double-clicked'}, then nothing touched: the reply box has the cursor`, async ({ page }) => {
    await boot(page)
    await page.locator('[data-home-ticket-row]').getByText(TICKET.title).click({ clickCount: clicks })
    await expect(reply(page)).toBeFocused({ timeout: LOADS_MS + 5000 })
    await page.keyboard.type('The thick one')
    await expect(reply(page)).toHaveValue('The thick one')
  })
