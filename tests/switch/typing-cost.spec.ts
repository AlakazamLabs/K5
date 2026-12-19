// What a key in the message box and the pointer over the agents' rows cost with eight chats kept ready. Printed, not a
// gate. A build from before 0.47.7 keeps five by itself: the agents are pinned here, which raises its cap to eight.
import { test } from '@playwright/test'
import { openApp, rowOf, serveApp } from './harness'
import { makeAgents, startStubDaemon } from './stub-daemon'

test('typing and pointing with eight chats kept', async ({ page }) => {
  const agents = makeAgents(8, [1, 2, 5, 8], [])
  const daemon = await startStubDaemon({ rtt: 2, agents, pinned: true })
  const app = await serveApp()
  await openApp(page, app.url, daemon, { remote: false })
  await page.waitForFunction(() => document.querySelector('[data-terminal-webgl-host] canvas'), undefined, { timeout: 30_000 })
  await page.waitForTimeout(2500)
  for (const n of [2, 3, 4, 5, 6, 7, 8, 1]) { await page.keyboard.press(`Meta+${n}`); await page.waitForTimeout(700) }
  console.log('kept', await page.evaluate(() => document.querySelectorAll('[data-retained-chat]').length))
  // From the key or the pointer's move to the frame that shows it.
  await page.evaluate(() => {
    const w = window as unknown as { __cost: number[]; __armed: string }
    w.__cost = []; w.__armed = ''
    const at = (ty: string) => addEventListener(ty, (e) => {
      if (w.__armed !== ty) return
      if (ty === 'pointermove') w.__armed = ''
      const t0 = e.timeStamp
      const m = new MessageChannel()
      let work = 0
      const c = new MessageChannel(); c.port1.onmessage = () => { work = performance.now() - t0 }; c.port2.postMessage(0)
      requestAnimationFrame(() => { m.port1.onmessage = () => w.__cost.push(Math.max(work, 0), performance.now() - t0); m.port2.postMessage(0) })
    }, true)
    at('keydown'); at('pointermove')
  })
  const read = async (what: string): Promise<void> => {
    const xs = await page.evaluate(() => { const w = window as unknown as { __cost: number[] }; const c = w.__cost; w.__cost = []; return c })
    const mid = (from: number): string => { const s = xs.filter((_, i) => i % 2 === from).sort((a, b) => a - b); return `${s[s.length >> 1].toFixed(0)} / ${s[s.length - 1].toFixed(0)}` }
    console.log(`${what}: work ${mid(0)} ms, on screen ${mid(1)} ms (median / worst of ${xs.length / 2})`)
  }
  await page.locator('[data-retained-chat="p01"] [data-testid="agent-session-thread"] [data-compose-bar] textarea').first().click()
  await page.evaluate(() => { (window as unknown as { __armed: string }).__armed = 'keydown' })
  for (const c of 'the quick brown fox jumps over the lazy dog') await page.keyboard.press(c === ' ' ? 'Space' : c, { delay: 5 }), await page.waitForTimeout(40)
  await read('a key in the Thread box')
  for (let i = 0; i < 24; i++) {
    await page.evaluate(() => { (window as unknown as { __armed: string }).__armed = 'pointermove' })
    await rowOf(page, agents[(i * 3) % 8]).hover()
    await page.waitForTimeout(120)
  }
  await read('the pointer onto another row')
  await page.close(); await daemon.close(); app.close()
})
