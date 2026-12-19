// How long a switch between agents takes: the numbers, printed and kept as JSON. Not a gate (they depend on the
// machine); the gate on the work a switch does is counts.spec.ts.
//
//   SWITCH_OUT=/tmp/switch.json npx playwright test --config tests/switch/playwright.config.ts measure
import { test, type Page } from '@playwright/test'
import { writeFileSync } from 'node:fs'
import { openApp, serveApp, shownAgents, timeSwitch, type SwitchTimes } from './harness'
import { makeAgents, startStubDaemon, type StubAgent } from './stub-daemon'

const SAMPLES = 20
/** One trip to this computer's daemon, and to a server behind a tunnel (with a 40 Mbit/s line). */
const PLACES = [
  { name: 'local', rtt: 2, bytesPerMs: 0, remote: false, settle: 600 },
  { name: 'remote', rtt: 80, bytesPerMs: 5000, remote: true, settle: 1500 },
] as const
type Row = { place: string; by: string; visit: string; n: number } & Record<string, string | number>
const rows: Row[] = []
const raw: Record<string, SwitchTimes[]> = {}

const stat = (xs: (number | null)[]): string => {
  const ok = xs.filter((x): x is number => x !== null).sort((a, b) => a - b)
  if (!ok.length) return 'never'
  const mid = ok[Math.floor(ok.length / 2)]
  return `${Math.round(mid)} / ${Math.round(ok[ok.length - 1])}${ok.length < xs.length ? ` (${xs.length - ok.length} never)` : ''}`
}
function note(place: string, by: string, visit: string, times: SwitchTimes[]): void {
  raw[`${place} ${by} ${visit}`] = times
  rows.push({ place, by, visit, n: times.length, gone: stat(times.map((t) => t.gone)), frame: stat(times.map((t) => t.frame)), words: stat(times.map((t) => t.words)), usable: stat(times.map((t) => t.usable)), block: stat(times.map((t) => t.block)) })
}

for (const place of PLACES)
  for (const by of ['key', 'click'] as const)
    test(`${place.name}, by ${by}`, async ({ browser }) => {
      const agents = makeAgents(12, [1, 2, 5, 8], [3, 7])
      const app = await serveApp()
      const first: SwitchTimes[] = []
      const again: SwitchTimes[] = []
      const kept: SwitchTimes[] = []
      for (let load = 0; load < 2; load++) {
        const daemon = await startStubDaemon({ rtt: place.rtt, bytesPerMs: place.bytesPerMs, agents })
        const page: Page = await (await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 2, colorScheme: 'dark' })).newPage()
        await openApp(page, app.url, daemon, { remote: place.remote })
        await page.waitForFunction(() => document.querySelector('[data-terminal-webgl-host] canvas'), undefined, { timeout: 30_000 })
        await page.waitForTimeout(3000)
        let at = agents.find((a) => a.projectId === 'p01')!
        const go = async (to: StubAgent): Promise<SwitchTimes> => {
          // Eleven and twelve have no key.
          const t = await timeSwitch(page, at, to, to.n > 10 ? 'click' : by)
          at = to
          await page.waitForTimeout(place.settle)
          const on = await shownAgents(page)
          if (on.join() !== to.projectId) throw new Error(`on ${on.join()} after a switch to ${to.projectId}`)
          return t
        }
        const timed = (a: StubAgent): boolean => by === 'click' || a.n <= 10
        for (const a of agents.slice(1)) { const t = await go(a); if (timed(a)) first.push(t) }
        // Round all twelve: each was last on screen eleven agents ago, more than are kept.
        for (const a of agents) { const t = await go(a); if (timed(a) && again.length < SAMPLES) again.push(t) }
        // Back and forth between four.
        for (const n of [1, 2, 3, 4]) await go(agents[n - 1])
        for (let i = 0; i < 12 && kept.length < SAMPLES; i++) kept.push(await go(agents[[0, 1, 2, 3][i % 4]]))
        await page.context().close()
        await daemon.close()
      }
      app.close()
      note(place.name, by, 'first visit', first)
      note(place.name, by, 'visited, not kept', again)
      note(place.name, by, 'visited, kept', kept)
      console.table(rows.filter((r) => r.place === place.name && r.by === by))
      if (process.env.SWITCH_OUT) writeFileSync(process.env.SWITCH_OUT, JSON.stringify({ rows, raw }, null, 1))
    })
