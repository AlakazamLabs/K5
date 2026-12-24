// Under Settings no agent is on screen, so no key typed there may reach one: not the agent Settings opened over, not
// any other.
//
// Opening Settings puts the cursor out of the room, but something in the room can take it back in the moment before
// Settings is drawn (a terminal that has just connected focuses itself), and the browser leaves the cursor where it is
// as the room is hidden, until it takes it out itself a moment later. That moment is taken here by hand: the cursor
// is put back in the agent's terminal, or its message box, as Settings opens, and a letter and Esc come as Settings
// is drawn. The letter reaches no agent, and Esc closes Settings as ever.
import { expect, test, type Page } from '@playwright/test'
import { focusedAgent, keyOf, openApp, serveApp, shownAgents } from './harness'
import { makeAgents, startStubDaemon, type StubDaemon } from './stub-daemon'

const agents = makeAgents(12, [1, 2, 5, 8], [3, 7])
let app: Awaited<ReturnType<typeof serveApp>>
let daemon: StubDaemon
test.beforeAll(async () => { app = await serveApp() })
test.afterAll(() => app.close())
test.afterEach(async ({ page }) => { await page.close(); await daemon.close() })

type W = { __switch: Record<string, { getState(): Record<string, unknown> }> }
const settingsOpen = (page: Page): Promise<boolean> => page.evaluate(() => (window as unknown as W).__switch.settings.getState().settingsOpen as boolean)

async function go(page: Page, n: number): Promise<void> {
  await page.keyboard.press(keyOf(n))
  const id = agents[n - 1].projectId
  await expect.poll(() => shownAgents(page), { timeout: 15_000 }).toEqual([id])
  await expect.poll(() => focusedAgent(page), { timeout: 15_000 }).toBe(id)
  await page.waitForTimeout(300)
}

for (const [field, selector] of [['terminal', '[data-k2-shadow-input]'], ['message box', '[data-compose-bar] textarea']] as const)
  test(`guard: the cursor back in the ${field} of the agent Settings opens over, before Settings is drawn: a key typed reaches no agent, and Esc still closes Settings`, async ({ page }) => {
    daemon = await startStubDaemon({ rtt: 2, agents })
    await openApp(page, app.url, daemon, { remote: false, storage: { 'k2.workspaceSwitchFocus': field === 'terminal' ? 'terminal' : 'composer' } })
    await page.waitForFunction(() => document.querySelector('[data-terminal-webgl-host] canvas'), undefined, { timeout: 30_000 })
    await page.waitForTimeout(1500)
    await go(page, 2)
    await go(page, 4)
    daemon.inputs.length = 0
    daemon.calls.length = 0

    // Settings opens (as a menu command does), and in the same moment the cursor goes back into the agent's field.
    // The keys come in the step that draws Settings, before the browser takes the cursor out of the hidden field
    // itself: as the browser sends them, to whatever has the cursor (an `input` for the box, as typing writes it).
    const what = await page.evaluate((sel) => new Promise<{ took: boolean; drawn: boolean; held: boolean; heldAtEsc: boolean }>((done) => {
      const w = window as unknown as W
      const into = document.querySelector<HTMLElement>(`[data-retained-chat="p04"] ${sel}`)
      const press = (key: string): void => {
        const at = document.activeElement as HTMLElement
        if (at.dispatchEvent(new KeyboardEvent('keydown', { key, code: key === 'z' ? 'KeyZ' : key, bubbles: true, cancelable: true })) && key === 'z' && at instanceof HTMLTextAreaElement && document.activeElement === at)
          document.execCommand('insertText', false, 'z')
      }
      const watch = new MutationObserver(() => {
        if (!document.querySelector('[data-settings-shell]')) return
        watch.disconnect()
        const held = document.activeElement === into
        press('z')
        // Esc a step later, once Settings listens for it.
        const next = new MessageChannel()
        next.port1.onmessage = () => {
          const heldAtEsc = document.activeElement === into
          press('Escape')
          done({ took, drawn: into?.checkVisibility() === false, held, heldAtEsc })
        }
        next.port2.postMessage(0)
      })
      watch.observe(document.body, { childList: true, subtree: true })
      ;(w.__switch.settings.getState().openSettings as () => void)()
      into?.focus()
      const took = !!into && document.activeElement === into
    }), selector)
    expect(what, 'the cursor is in the field as Settings opens, and Settings hides it').toMatchObject({ took: true, drawn: true })
    console.log(`the cursor in the hidden ${field} as Settings is drawn: ${what.held}; at Esc: ${what.heldAtEsc}`)
    await expect.poll(() => settingsOpen(page), { message: 'Esc closes Settings' }).toBe(false)
    await page.waitForTimeout(500)

    const typed = daemon.inputs.filter((i) => /z|\x1b/.test(i.text)).map((i) => `${i.agent}: ${JSON.stringify(i.text)}`)
    const sent = daemon.calls.filter((c) => /send-message|thread\/post/.test(c.path) && JSON.stringify(c.body ?? '').includes('z')).map((c) => c.path)
    const boxes = await page.evaluate(() => [...document.querySelectorAll<HTMLElement>('[data-retained-chat]')].filter((c) => [...c.querySelectorAll('textarea')].some((t) => t.value.includes('z'))).map((c) => c.dataset.retainedChat))
    expect({ typed, sent, boxes }).toEqual({ typed: [], sent: [], boxes: [] })
  })
