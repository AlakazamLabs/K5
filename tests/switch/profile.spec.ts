// Where one switch's time goes. SWITCH_PROFILE=<file> keeps a Chromium CPU profile; WebKit prints its phases.
import { test } from '@playwright/test'
import { writeFileSync } from 'node:fs'
import { keyOf, openApp, serveApp, timeSwitch } from './harness'
import { makeAgents, startStubDaemon } from './stub-daemon'

test('profile', async ({ page, browserName }) => {
  const agents = makeAgents(12, [1, 2, 5, 8], [3, 7])
  const daemon = await startStubDaemon({ rtt: 2, agents })
  const app = await serveApp()
  await page.addInitScript(() => {
    const now = () => performance.now()
    const s: { reads: number; readMs: number; by: Record<string, number>; from: Record<string, [number, number]> } = { reads: 0, readMs: 0, by: {}, from: {} }
    const stacks = (): boolean => !!(window as unknown as { __stacks?: boolean }).__stacks
    const timed = (name: string, f: () => unknown): unknown => { const t = now(); try { return f() } finally { s.reads++; const d = now() - t; s.readMs += d; s.by[name] = (s.by[name] ?? 0) + d; if (stacks()) { const at = name + ' < ' + (new Error().stack ?? '').split('\n').slice(2).map((l) => l.trim().replace(/^at /, '').split(/[@ (]/)[0]).filter((x) => x && !/^(timed|get|run|react_stack|runWithFiberInDEV)$/.test(x)).slice(0, 5).join(' < '); const c = (s.from[at] ??= [0, 0]); c[0]++; c[1] += d } } }
    for (const [proto, names] of [[Element.prototype, ['clientWidth', 'clientHeight', 'scrollTop', 'scrollHeight', 'scrollWidth', 'scrollLeft']], [HTMLElement.prototype, ['offsetWidth', 'offsetHeight', 'offsetTop', 'offsetLeft', 'offsetParent', 'innerText']]] as const)
      for (const n of names) {
        const d = Object.getOwnPropertyDescriptor(proto, n)
        if (d?.get) Object.defineProperty(proto, n, { ...d, get() { return timed(n, () => d.get!.call(this)) } })
      }
    for (const n of ['getBoundingClientRect', 'getClientRects', 'checkVisibility', 'focus'] as const) {
      const proto = (n === 'focus' ? HTMLElement.prototype : Element.prototype) as unknown as Record<string, (...a: unknown[]) => unknown>
      const real = proto[n]
      proto[n] = function (this: unknown, ...a: unknown[]) { return timed(n, () => real.apply(this, a)) }
    }
    const gcs = window.getComputedStyle.bind(window)
    window.getComputedStyle = ((...a: Parameters<typeof gcs>) => {
      const c = gcs(...a)
      return new Proxy(c, { get: (t, k) => { const v = timed('computedStyle', () => Reflect.get(t, k, t)); return typeof v === 'function' ? (v as (...x: unknown[]) => unknown).bind(t) : v } })
    }) as typeof window.getComputedStyle
    const out: string[] = []
    ;(window as unknown as { __phases: string[] }).__phases = out
    addEventListener('keydown', (e) => {
      if (!/^Digit/.test(e.code)) return
      const t0 = e.timeStamp
      s.reads = 0; s.readMs = 0; s.by = {}; s.from = {}
      const start = now()
      queueMicrotask(() => {
        // After the app's own handler and React's render in it (it runs first: capture on window).
      })
      setTimeout(() => { out.push(`  first task after ${Math.round(now() - t0)}`) }, 0)
      requestAnimationFrame(() => {
        const raf = now() - t0
        const reads = `${s.reads} layout reads ${Math.round(s.readMs)} ms ${JSON.stringify(Object.fromEntries(Object.entries(s.by).filter(([, v]) => v >= 1).map(([k, v]) => [k, Math.round(v)])))}`
        const c = new MessageChannel()
        c.port1.onmessage = () => { for (const [k, v] of Object.entries(s.from).sort((a, b) => b[1][1] - a[1][1]).slice(0, 28)) out.push(`      ${v[0]}x ${v[1].toFixed(1)} ms ${k}`); out.push(`handler ${Math.round(start - t0)} raf ${Math.round(raf)} painted ${Math.round(now() - t0)} | ${reads} | nodes ${document.querySelectorAll('*').length}`) }
        c.port2.postMessage(0)
      })
    }, true)
  })
  if (process.env.SWITCH_STACKS) await page.addInitScript(() => { (window as unknown as { __stacks: boolean }).__stacks = true })
  await openApp(page, app.url, daemon, { remote: false })
  await page.waitForFunction(() => document.querySelector('[data-terminal-webgl-host] canvas'), undefined, { timeout: 30_000 })
  await page.waitForTimeout(3000)
  for (const n of [2, 3, 4, 5, 6, 1, 2]) { await page.keyboard.press(keyOf(n)); await page.waitForTimeout(700) }
  if (process.env.SWITCH_TRACE) await page.context().browser()!.startTracing(page, { path: process.env.SWITCH_TRACE, categories: ['devtools.timeline', 'disabled-by-default-devtools.timeline', 'disabled-by-default-devtools.timeline.invalidationTracking', 'disabled-by-default-blink.debug.layout', 'blink'] })
  const cdp = process.env.SWITCH_PROFILE && browserName === 'chromium' ? await page.context().newCDPSession(page) : null
  if (cdp) { await cdp.send('Profiler.enable'); await cdp.send('Profiler.setSamplingInterval', { interval: 200 }); await cdp.send('Profiler.start') }
  for (const n of [1, 2, 1, 2, 1, 2]) console.log(JSON.stringify(await timeSwitch(page, agents[n === 1 ? 1 : 0], agents[n - 1], 'key'))), await page.waitForTimeout(500)
  if (process.env.SWITCH_TRACE) await page.context().browser()!.stopTracing()
  if (cdp) writeFileSync(process.env.SWITCH_PROFILE!, JSON.stringify((await cdp.send('Profiler.stop')).profile))
  console.log((await page.evaluate(() => (window as unknown as { __phases: string[] }).__phases)).join('\n'))
  await page.close(); await daemon.close(); app.close()
})
