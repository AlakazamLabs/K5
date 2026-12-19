// The work one switch between two kept chats does, in counts, so it can't creep back: how often the page is asked for
// its layout after something changed (each makes the browser lay it out on the spot), whether a chat or a style sheet
// leaves or enters it, and how many times it goes to the daemon. The same with three chats kept as with all.
import { expect, test, type Page } from '@playwright/test'
import { keyOf, openApp, serveApp } from './harness'
import { makeAgents, startStubDaemon, type StubDaemon } from './stub-daemon'

/** What it does today. Less is welcome: lower the number then. */
const LAYOUTS_FORCED = 6
const DAEMON_CALLS = 10
const SOCKETS = 2

/** On a clock of their own, so a slow machine may count them in: which agent to open next time (1.5 s after the last
 *  switch), when the agent was last used (once in five minutes), and a poll. */
const NOT_THE_SWITCH = /settings\/update$|touch-interaction$|home-chat\/status$/

interface Counts { forced: number; by: string[]; chatsMoved: number; stylesheets: number; calls: string[]; sockets: string[] }

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    const w = window as unknown as { __work: { on: boolean; dirty: boolean; forced: number; by: string[]; chatsMoved: number; stylesheets: number } }
    const c = (w.__work = { on: false, dirty: false, forced: 0, by: [], chatsMoved: 0, stylesheets: 0 })
    const read = (name: string): void => {
      if (!c.on || !c.dirty) return
      c.dirty = false
      c.forced++
      c.by.push(name)
    }
    for (const [proto, names] of [
      [Element.prototype, ['clientWidth', 'clientHeight', 'scrollTop', 'scrollHeight', 'scrollWidth', 'scrollLeft']],
      [HTMLElement.prototype, ['offsetWidth', 'offsetHeight', 'offsetTop', 'offsetLeft', 'offsetParent', 'innerText']],
    ] as const) for (const n of names) {
      const d = Object.getOwnPropertyDescriptor(proto, n)!
      Object.defineProperty(proto, n, { ...d, get() { read(n); return d.get!.call(this) as unknown } })
    }
    for (const [proto, n] of [[Element.prototype, 'getBoundingClientRect'], [Element.prototype, 'getClientRects'], [Element.prototype, 'scrollIntoView'], [HTMLElement.prototype, 'focus']] as const) {
      const real = (proto as unknown as Record<string, (...a: unknown[]) => unknown>)[n]
      ;(proto as unknown as Record<string, unknown>)[n] = function (this: unknown, ...a: unknown[]) { read(n); return real.apply(this, a) }
    }
    const changed = (node?: unknown): void => {
      if (!c.on) return
      c.dirty = true
      if (node instanceof HTMLElement) {
        if (node.dataset.retainedChat) c.chatsMoved++
        if (node.matches('style') || node.querySelector('style')) c.stylesheets++
      }
    }
    for (const n of ['appendChild', 'insertBefore', 'removeChild', 'replaceChild'] as const) {
      const real = Node.prototype[n] as (...a: unknown[]) => unknown
      ;(Node.prototype as unknown as Record<string, unknown>)[n] = function (this: Node, ...a: unknown[]) { if (this.isConnected) changed(a[0]); return real.apply(this, a) }
    }
    for (const n of ['setAttribute', 'removeAttribute'] as const) {
      const real = Element.prototype[n] as (...a: unknown[]) => unknown
      ;(Element.prototype as unknown as Record<string, unknown>)[n] = function (this: Element, ...a: unknown[]) { if (this.isConnected) changed(); return real.apply(this, a) }
    }
  })
})

async function open(page: Page, url: string, visit: number[]): Promise<StubDaemon> {
  const daemon = await startStubDaemon({ rtt: 2, agents: makeAgents(12, [1, 2], []) })
  await openApp(page, url, daemon, { remote: false })
  await page.waitForFunction(() => document.querySelector('[data-terminal-webgl-host] canvas'), undefined, { timeout: 30_000 })
  await page.waitForTimeout(2000)
  for (const n of visit) { await page.keyboard.press(keyOf(n)); await page.waitForTimeout(900) }
  return daemon
}

/** The median switch of five, back and forth between agents 1 and 2. */
async function countSwitch(page: Page, daemon: StubDaemon): Promise<Counts> {
  const all: Counts[] = []
  for (const n of [1, 2, 1, 2, 1]) {
    await page.waitForTimeout(1800)
    daemon.calls.length = 0
    daemon.sockets.length = 0
    await page.evaluate(() => Object.assign((window as unknown as { __work: object }).__work, { on: true, dirty: false, forced: 0, by: [], chatsMoved: 0, stylesheets: 0 }))
    await page.keyboard.press(keyOf(n))
    // Until the frame that shows it, and what follows at once.
    const c = await page.evaluate(() => new Promise<Omit<Counts, 'calls' | 'sockets'>>((r) => requestAnimationFrame(() => setTimeout(() => { const w = (window as unknown as { __work: Counts & { on: boolean } }).__work; w.on = false; r({ forced: w.forced, by: w.by, chatsMoved: w.chatsMoved, stylesheets: w.stylesheets }) }, 0))))
    await page.waitForTimeout(700)
    all.push({ ...c, calls: daemon.calls.map((x) => `${x.method} ${x.path}`).filter((c) => !NOT_THE_SWITCH.test(c)), sockets: daemon.sockets.map((s) => s.path) })
  }
  return all.sort((a, b) => a.forced - b.forced)[2]
}

test('a switch between kept chats does no more than it did', async ({ page }) => {
  const app = await serveApp()
  const few = await open(page, app.url, [3, 2])
  const three = await countSwitch(page, few)
  await page.close(); await few.close()
  app.close()
  expect(three.chatsMoved, 'a kept chat was taken out of the page or put back').toBe(0)
  expect(three.stylesheets, 'a <style> came or went with the switch').toBe(0)
  expect(three.forced, `layouts forced by ${three.by.join(', ')}`).toBeLessThanOrEqual(LAYOUTS_FORCED)
  expect(three.calls.length, three.calls.join('\n')).toBeLessThanOrEqual(DAEMON_CALLS)
  expect(three.sockets.length, three.sockets.join('\n')).toBeLessThanOrEqual(SOCKETS)
})

/** Kept today (kessel-term/retainedChat.ts). */
const KEPT = 10

test('as many chats as are kept cost what three do', async ({ page }) => {
  const app = await serveApp()
  const daemon = await open(page, app.url, [3, 2])
  const three = await countSwitch(page, daemon)
  for (const n of [4, 5, 6, 7, 8, 9, 10, 1, 2]) { await page.keyboard.press(keyOf(n)); await page.waitForTimeout(900) }
  expect(await page.evaluate(() => document.querySelectorAll('[data-retained-chat]').length)).toBe(KEPT)
  const all = await countSwitch(page, daemon)
  await page.close(); await daemon.close(); app.close()
  expect(all.forced).toBeLessThanOrEqual(three.forced)
  expect(all.calls.length).toBeLessThanOrEqual(three.calls.length)
  expect(all.sockets.length).toBeLessThanOrEqual(three.sockets.length)
})
