// The tiles' status mark on the collapsed sidebar's pictures, on REAL boxes in a
// real engine (status-marks.wktest.ts: WebKit, the Mac app's; the .chromium
// one: Chromium, the Windows app's):
//   - slim, every agent shows exactly its own mark (needs you, working,
//     monitoring, failed, done; none idle or with no update), the stuck one
//     its bar, and no picture wears a ring;
//   - sliding out and back, frame by frame: the mark on the moving picture
//     gives way to the open row's own status while it comes (and back): on
//     every frame together at least nearly whole and never both whole, and at
//     rest exactly one of them;
//   - with reduced motion they switch at once, never both at once;
//   - the sidebar hidden (no pictures at all), the needs-you line at the
//     window's edge is the one sign: there for a terminal that waits, live,
//     and again after a peek; never for a card alone.

import { chromium, webkit, type Browser, type Page } from 'playwright'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'
import { appCss, bundle, openRailPage, type Opts } from './pictures-rail.page'

/** Contrast of two CSS colours as drawn over `ground` (each may be see-through). */
function contrastOf(fg: string, bg: string, ground: string): number {
  const g = document.createElement('canvas').getContext('2d', { willReadFrequently: true })!
  const paint = (...cs: string[]): number[] => {
    g.clearRect(0, 0, 1, 1)
    for (const c of cs) {
      g.fillStyle = 'black'
      g.fillStyle = c
      g.fillRect(0, 0, 1, 1)
    }
    return Array.from(g.getImageData(0, 0, 1, 1).data.slice(0, 3))
  }
  const lum = (c: number[]): number => c.map((v) => (v / 255 <= 0.03928 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4)).reduce((t, v, i) => t + v * [0.2126, 0.7152, 0.0722][i], 0)
  const [a, b] = [lum(paint(ground, bg, fg)), lum(paint(ground, bg))]
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05)
}

/** The list's own colour under a row: every layer from the page down. */
function groundOf(el: Element): string {
  const layers: string[] = []
  for (let e: Element | null = el.parentElement; e; e = e.parentElement) {
    const b = getComputedStyle(e).backgroundColor
    if (b && b !== 'rgba(0, 0, 0, 0)' && b !== 'transparent') layers.unshift(b)
  }
  const g = document.createElement('canvas').getContext('2d', { willReadFrequently: true })!
  g.fillStyle = document.documentElement.dataset.scheme === 'light' ? 'white' : 'black'
  g.fillRect(0, 0, 1, 1)
  for (const c of layers) {
    g.fillStyle = c
    g.fillRect(0, 0, 1, 1)
  }
  const d = g.getImageData(0, 0, 1, 1).data
  return `#${[d[0], d[1], d[2]].map((v) => v.toString(16).padStart(2, '0')).join('')}`
}

/** What each seeded agent shows (pictures-rail.page.ts, seedStates). */
const WANT: Record<string, string | null> = { p0: 'needs-you', p1: 'working', p2: 'monitoring', p3: 'failed', p4: 'done', p5: 'working', p6: null, p7: null }

/** For each seeded agent: how much of its slim mark shows and how much of its
 *  open row's own status, as the eye gets them (every opacity up the tree;
 *  hidden counts as none), and the ring if one is drawn. */
function readMarks(want: Record<string, string | null>): Record<string, { mark: number; status: number; kinds: string[]; rings: number }> {
  const seen = (el: Element | null): number => {
    let o = 1
    for (let e = el; e && e !== document.documentElement; e = e.parentElement) {
      const cs = getComputedStyle(e)
      if (cs.display === 'none' || cs.visibility === 'hidden') return 0
      o *= Number(cs.opacity)
    }
    const r = el?.getBoundingClientRect()
    return r && r.width > 0 && r.height > 0 ? o : 0
  }
  const out: Record<string, { mark: number; status: number; kinds: string[]; rings: number }> = {}
  for (const id of Object.keys(want)) {
    const marks = Array.from(document.querySelectorAll('[data-slim-mark]')).filter((m) => (m.closest('[data-project-id]')?.getAttribute('data-project-id') ?? m.closest('[data-picture-flyer]')?.getAttribute('data-picture-flyer')) === id)
    const row = document.querySelector(`[data-rail-inner] [data-project-id="${id}"] [data-agent-row]`)
    // The layout being left, while it fades: its copy, by the row's name (the
    // copy drops the agent's id).
    const name = `agent ${id.slice(1)}`
    const copies = Array.from(document.querySelectorAll('[data-picture-flight-still] [data-agent-row]')).filter((r) => r.querySelector('[data-agent-row-avatar] + div span')?.textContent === name)
    const STATUS = '[data-slot="status"][data-agent-status]:not([data-agent-status="idle"]):not([data-agent-status="no-update"]), [data-slot="working"][data-working]'
    const status = [row, ...copies].flatMap((r) => (r ? Array.from(r.querySelectorAll(STATUS)) : []))
    const pic = row?.querySelector('[data-agent-row-avatar]')
    const rings = pic ? ['::after', '::before'].filter((p) => !['none', 'normal'].includes(getComputedStyle(pic, p).content)).length + (row && getComputedStyle(row).boxShadow.includes('inset 0px 0px 0px') ? 1 : 0) : 0
    out[id] = {
      mark: Math.max(0, ...marks.map(seen)),
      status: Math.max(0, ...status.map(seen)),
      kinds: Array.from(new Set(marks.filter((m) => seen(m) > 0.5).map((m) => m.getAttribute('data-slim-mark')!))),
      rings,
    }
  }
  return out
}

export function statusMarksSuite(engine: 'chromium' | 'webkit'): void {
  describe(`the status marks on the collapsed sidebar's pictures (${engine})`, () => {
    let browser: Browser
    let script: string
    let css: string
    beforeAll(async () => {
      const exe = process.env.CHROMIUM_PATH
      browser = engine === 'chromium' ? await chromium.launch({ chromiumSandbox: true, ...(exe ? { executablePath: exe } : { channel: 'chromium' }) }) : await webkit.launch()
      ;[script, css] = await Promise.all([bundle(), appCss()])
    }, 120_000)
    afterAll(async () => browser?.close())

    async function open(o: Opts): Promise<Page> {
      const page = await openRailPage(browser, script, css, { pins: 8, ...o })
      await page.evaluate(() => (window as unknown as { seedStates: () => void }).seedStates())
      await page.waitForTimeout(200)
      return page
    }
    const read = (page: Page): ReturnType<typeof readMarks> extends infer R ? Promise<R> : never => page.evaluate(readMarks, WANT) as never

    for (const style of ['glass', 'terminal'] as const)
      for (const light of [false, true])
        it(`guard: ${style} ${light ? 'light' : 'dark'}, slim: each agent its own mark, the stuck one its bar, no ring anywhere`, async () => {
          const page = await open({ view: 'server', style, light })
          const got = await read(page)
          for (const [id, want] of Object.entries(WANT)) {
            expect([id, got[id].kinds]).toEqual([id, want ? [want] : []])
            expect([id, got[id].rings]).toEqual([id, 0])
          }
          const bars = await page.evaluate(() =>
            {
              // The bar as drawn, against the needs-you colour as the page resolves it.
              const probe = document.createElement('i')
              probe.style.color = 'var(--ny-edge)'
              document.body.append(probe)
              const ny = getComputedStyle(probe).color
              probe.remove()
              return Array.from(document.querySelectorAll('[data-rail-inner] [data-agent-row]')).filter((r) => getComputedStyle(r).borderLeftColor === ny).map((r) => r.closest('[data-project-id]')?.getAttribute('data-project-id'))
            },
          )
          expect(bars).toEqual(['p0'])
          // Nothing in the stylesheet draws a ring round a picture any more.
          expect(await page.evaluate(() => document.querySelectorAll('.dsl-ny-ring').length)).toBe(0)
          await page.close()
        })

    for (const style of ['glass', 'terminal'] as const)
      for (const light of [false, true])
        it(`guard: ${style} ${light ? 'light' : 'dark'}: the selected row shows by its fill alone, about 1.5:1 on the list, hover clearly weaker, slim and open`, async () => {
          const page = await open({ view: 'server', style, light })
          await page.evaluate((src) => Object.assign(window, { __c: new Function(`return (${src[0]})`)(), __g: new Function(`return (${src[1]})`)() }), [contrastOf.toString(), groundOf.toString()])
          const fill = (): Promise<{ selected: number; bar: string }> =>
            page.evaluate(() => {
              const w = window as unknown as { __c: typeof contrastOf; __g: typeof groundOf }
              const row = document.querySelector('[data-agent-row][aria-current="true"]')!
              const ground = w.__g(row)
              return { selected: w.__c(getComputedStyle(row).backgroundColor, ground, ground), bar: getComputedStyle(row).borderLeftColor }
            })
          const slim = await fill()
          await page.evaluate(() => (window as unknown as { collapse: (on: boolean) => void }).collapse(false))
          await page.waitForFunction(() => !document.querySelector('[data-pictures-rail]'))
          await page.waitForTimeout(500)
          const open_ = await fill()
          for (const [where, f] of [['slim', slim], ['open', open_]] as const) {
            expect([where, f.selected >= 1.45]).toEqual([where, true])
            expect([where, f.bar]).toEqual([where, 'rgba(0, 0, 0, 0)'])
          }
          // Hover stays the faint wash (4% white; light, the lightest wash): well under it.
          const hover = await page.evaluate(() => {
            const w = window as unknown as { __c: typeof contrastOf; __g: typeof groundOf }
            const row = document.querySelector('[data-agent-row]:not([aria-current="true"])')!
            const ground = w.__g(row)
            const light = document.documentElement.dataset.scheme === 'light'
            // The hover fill the rows paint: 4% white; light, the lightest wash.
            const hovered = light ? getComputedStyle(document.documentElement).getPropertyValue('--color-wash-1') : 'color-mix(in srgb, white 4%, transparent)'
            return w.__c(hovered, ground, ground)
          })
          expect(hover).toBeLessThan(open_.selected - 0.2)
          await page.close()
        })

    for (const [style, palette] of [['terminal', 'paper'], ['glass', 'veil'], ['bezel', 'porcelain'], ['glass-classic', 'veil']] as const)
      it(`guard: ${style} ${palette} (light): the rows' triangle holds 3:1 plain, hovered and selected`, async () => {
        const page = await open({ view: 'server', style: style === 'terminal' || style === 'bezel' ? 'terminal' : 'glass', light: true, collapsed: false })
        await page.evaluate(([s, p]) => Object.assign(document.documentElement.dataset, { style: s, palette: p, scheme: 'light' }), [style, palette])
        await page.evaluate((src) => Object.assign(window, { __c: new Function(`return (${src[0]})`)(), __g: new Function(`return (${src[1]})`)() }), [contrastOf.toString(), groundOf.toString()])
        const tri = (fill: 'own' | 'hover' | 'selected'): Promise<number> =>
          page.evaluate((fill) => {
            const w = window as unknown as { __c: typeof contrastOf; __g: typeof groundOf }
            const row = document.querySelector('[data-project-id="p0"] [data-agent-row]')!
            const slot = row.querySelector('[data-slot="status"][data-agent-status="needs-you"]')!
            const root = getComputedStyle(document.documentElement)
            const bg = fill === 'hover' ? root.getPropertyValue('--color-wash-1') : fill === 'selected' ? root.getPropertyValue('--row-selected-fill') : getComputedStyle(row).backgroundColor
            const ground = w.__g(row)
            return w.__c(getComputedStyle(slot).color, bg, ground)
          }, fill)
        await page.waitForTimeout(200)
        const plain = await tri('own')
        const hover = await tri('hover')
        await page.evaluate(() => (window as unknown as { select: (id: string) => void }).select('p0'))
        await page.waitForTimeout(200)
        const selected = await tri('own')
        const ratios = { plain, hover, selected, fill: await tri('selected') }
        for (const [k, r] of Object.entries(ratios)) expect([k, r >= 3, Math.round(r * 100) / 100]).toEqual([k, true, Math.round(r * 100) / 100])
        await page.close()
      })

    it('guard: Glass light, open rows: the triangle, done\'s check and the running dot hold 3:1 on the list and on the selected fill', async () => {
      const page = await open({ view: 'server', style: 'glass', light: true, collapsed: false })
      await page.evaluate((src) => Object.assign(window, { __c: new Function(`return (${src[0]})`)(), __g: new Function(`return (${src[1]})`)() }), [contrastOf.toString(), groundOf.toString()])
      const got = await page.evaluate(() => {
        const w = window as unknown as { __c: typeof contrastOf; __g: typeof groundOf }
        const out: Record<string, number> = {}
        for (const [id, sel] of [['p0', '[data-slot="status"][data-agent-status="needs-you"]'], ['p4', '[data-slot="status"][data-agent-status="done"]'], ['p7', '[data-slot="status"][data-agent-status="live"]'], ['p3', '[data-slot="status"][data-agent-status="failed"]']] as const) {
          const row = document.querySelector(`[data-project-id="${id}"] [data-agent-row]`)
          const slot = row?.querySelector(sel)
          if (!row || !slot) continue
          const ground = w.__g(row)
          out[id] = Math.min(w.__c(getComputedStyle(slot).color, getComputedStyle(row).backgroundColor, ground), w.__c(getComputedStyle(slot).color, getComputedStyle(document.documentElement).getPropertyValue('--row-selected-fill'), ground))
        }
        return out
      })
      expect(Object.keys(got).sort()).toEqual(['p0', 'p3', 'p4', 'p7'])
      for (const [id, r] of Object.entries(got)) expect([id, r >= 3]).toEqual([id, true])
      await page.close()
    })

    it('guard: Glass, a list scrolled a little: no edge blur over the first row while the sidebar slides', async () => {
      const page = await open({ view: 'server', style: 'glass' })
      await page.evaluate(() => document.querySelectorAll<HTMLElement>('[data-scroll-edges-list]').forEach((l) => (l.scrollTop = 6)))
      await page.waitForTimeout(200)
      const seen = page.evaluate(async () => {
        const bad: string[] = []
        const until = performance.now() + 1500
        while (performance.now() < until) {
          await new Promise((r) => requestAnimationFrame(r))
          if (!document.querySelector('[data-rail-moving]')) continue
          for (const e of Array.from(document.querySelectorAll('[data-rail-inner]:not([data-picture-flight-still]) [data-scroll-edge]'))) {
            const s = getComputedStyle(e)
            if (s.display !== 'none' && s.visibility !== 'hidden') bad.push(`${e.getAttribute('data-scroll-edge')} edge drawn while moving`)
          }
        }
        return Array.from(new Set(bad))
      })
      await page.mouse.move(700, 600)
      await page.mouse.move(34, 600, { steps: 3 })
      await page.waitForTimeout(30)
      await page.mouse.move(34, 601)
      expect(await seen).toEqual([])
      await page.close()
    })

    it('guard: Glass light: the slim marks and the rows have the same green and red, mixed toward the ink once (round one\'s colours)', async () => {
      const page = await open({ view: 'server', style: 'glass', light: true })
      const got = await page.evaluate(() => {
        const at = (v: string): string => {
          const i = document.createElement('i')
          i.style.color = v
          document.body.append(i)
          const c = getComputedStyle(i).color
          i.remove()
          return c
        }
        const fill = (id: string, kind: string): string => getComputedStyle(document.querySelector(`[data-project-id="${id}"] [data-slim-mark="${kind}"] svg circle:last-child`)!).fill
        return { working: fill('p1', 'working'), done: fill('p4', 'done'), failed: fill('p3', 'failed'), ok: at('var(--row-status-ok)'), err: at('var(--row-status-err)') }
      })
      expect([got.working, got.done]).toEqual([got.ok, got.ok])
      expect(got.failed).toBe(got.err)
      await page.close()
    })

    for (const light of [false, true])
      for (const how of ['pointer', 'keyboard'] as const)
        it(`guard: Glass ${light ? 'light' : 'dark'}, slid out by ${how} from a slim list scrolled within the room above its first picture: no top fade over the first row, 100 to 1500 ms after`, async () => {
          const page = await open({ view: 'server', style: 'glass', light })
          await page.evaluate(() => document.querySelectorAll<HTMLElement>('[data-rail-inner] [data-scroll-edges-list]').forEach((l) => (l.scrollTop = 6)))
          await page.waitForTimeout(200)
          const watch = page.evaluate(async () => {
            const bad: string[] = []
            const start = performance.now()
            while (performance.now() - start < 1600) {
              await new Promise((r) => requestAnimationFrame(r))
              const t = performance.now() - start
              if (t < 100) continue
              for (const f of Array.from(document.querySelectorAll('[data-rail-inner]:not([data-picture-flight-still]) [data-scroll-edges]'))) {
                const list = f.querySelector<HTMLElement>('[data-scroll-edges-list]')
                if (!list) continue
                // Scrolled no further than the empty room above the first picture.
                const pic = list.querySelector('[data-agent-row-avatar], .dsl-pic')
                const room = pic ? pic.getBoundingClientRect().top - list.getBoundingClientRect().top + list.scrollTop : 0
                if (list.scrollTop > room + 0.5) continue
                const top = f.querySelector('[data-scroll-edge="top"]')
                const s = top ? getComputedStyle(top) : null
                if (s && s.display !== 'none' && s.visibility !== 'hidden') bad.push(`top fade drawn at scroll ${list.scrollTop}`)
                const mask = getComputedStyle(list).getPropertyValue('--rail-fade-top').trim()
                if (mask && mask !== '0px') bad.push(`slim fade ${mask} at scroll ${list.scrollTop}`)
              }
            }
            return Array.from(new Set(bad))
          })
          if (how === 'pointer') {
            await page.mouse.move(700, 600)
            await page.mouse.move(34, 600, { steps: 3 })
            await page.waitForTimeout(30)
            await page.mouse.move(34, 601)
          } else {
            await page.evaluate(() => (document.querySelector('[data-rail-inner] [data-agent-row]') as HTMLElement).focus())
            await page.keyboard.press('Shift+Tab')
            await page.keyboard.press('Tab')
          }
          expect(await watch).toEqual([])
          await page.close()
        })

    async function frames(page: Page, go: () => Promise<void>, done: () => Promise<unknown>): Promise<Array<ReturnType<typeof readMarks>>> {
      await page.evaluate(() => {
        const w = window as unknown as { __frames: unknown[]; __watch: boolean }
        w.__frames = []
        w.__watch = true
      })
      await page.evaluate((want) => {
        const w = window as unknown as { __frames: unknown[]; __watch: boolean; __read: typeof readMarks }
        const tick = (): void => {
          if (!w.__watch) return
          w.__frames.push(w.__read(want))
          requestAnimationFrame(tick)
        }
        requestAnimationFrame(tick)
      }, WANT)
      await go()
      await done()
      await page.waitForTimeout(150)
      return page.evaluate(() => {
        const w = window as unknown as { __frames: Array<ReturnType<typeof readMarks>>; __watch: boolean }
        w.__watch = false
        return w.__frames
      })
    }
    const hover = async (page: Page): Promise<void> => {
      await page.mouse.move(700, 600)
      await page.mouse.move(34, 600, { steps: 3 })
      await page.waitForTimeout(30)
      await page.mouse.move(34, 601)
    }
    const away = (page: Page): Promise<void> => page.mouse.move(900, 600, { steps: 3 })
    const settledOpen = (page: Page): Promise<unknown> => page.waitForFunction(() => document.querySelector('[data-rail-open]') && !document.querySelector('[data-rail-moving], [data-picture-flight]'))
    const settledSlim = (page: Page): Promise<unknown> => page.waitForFunction(() => !document.querySelector('[data-rail-open], [data-rail-moving], [data-picture-flight]'))

    for (const style of ['glass', 'terminal'] as const)
      it(`guard: ${style}: sliding out and back, frame by frame: never a gap, never both whole, exactly one at rest`, async () => {
        const page = await open({ view: 'server', style })
        await page.evaluate((src) => Object.assign(window, { __read: new Function(`return (${src})`)() }), readMarks.toString())
        for (const [way, go, done] of [['out', () => hover(page), () => settledOpen(page)], ['back', () => away(page), () => settledSlim(page)]] as const) {
          const all = await frames(page, go, done)
          expect(all.length, `${way}: frames seen`).toBeGreaterThan(8)
          const bad: string[] = []
          all.forEach((f, i) => {
            for (const [id, want] of Object.entries(WANT)) {
              const { mark, status } = f[id]
              if (!want) {
                if (mark > 0.01) bad.push(`${way} frame ${i}: ${id} shows a mark`)
                continue
              }
              // Never a gap (together at least nearly one), never both whole.
              if (mark + status < 0.9) bad.push(`${way} frame ${i}: ${id} gap: mark ${mark.toFixed(2)} + status ${status.toFixed(2)}`)
              if (mark > 0.9 && status > 0.9) bad.push(`${way} frame ${i}: ${id} both: mark ${mark.toFixed(2)}, status ${status.toFixed(2)}`)
            }
          })
          if (process.env.SM_SERIES) for (const id of ['p0', 'p1']) console.log('SERIES', way, id, all.map((f) => `${f[id].mark.toFixed(2)}/${f[id].status.toFixed(2)}`).join(' '))
          expect(bad.slice(0, 12).join('; '), way).toBe('')
          const first = all[0]
          const last = all[all.length - 1]
          for (const [id, want] of Object.entries(WANT)) {
            if (!want) continue
            const [from, to] = way === 'out' ? [[1, 0], [0, 1]] : [[0, 1], [1, 0]]
            expect([id, way, 'start', Math.round(first[id].mark), Math.round(first[id].status)]).toEqual([id, way, 'start', ...from])
            expect([id, way, 'end', Math.round(last[id].mark), Math.round(last[id].status)]).toEqual([id, way, 'end', ...to])
          }
        }
        await page.close()
      })

    it('guard: the sidebar hidden: the edge line for a terminal that waits, live and after a peek; none for a card alone', async () => {
      const page = await openRailPage(browser, script, css, { view: 'server', style: 'glass', pins: 4 })
      const call = (f: string, ...a: unknown[]): Promise<void> => page.evaluate(([f, a]) => (window as unknown as Record<string, (...x: unknown[]) => void>)[f as string](...(a as unknown[])), [f, a] as const)
      const line = (): Promise<string> =>
        page.evaluate(() => {
          const l = document.querySelector('[data-edge-peek-line]') as HTMLElement | null
          if (!l) return 'none'
          const r = l.getBoundingClientRect()
          const probe = document.createElement('i')
          probe.style.color = 'var(--ny-edge)'
          document.body.append(probe)
          const ny = getComputedStyle(probe).color
          probe.remove()
          return `${r.left},${r.width},${r.height > 100},${getComputedStyle(l).backgroundColor === ny}`
        })
      await call('hide')
      await call('needs', [])
      await page.waitForTimeout(200)
      expect(await line()).toBe('none')
      await call('needs', ['p0'])
      await page.waitForTimeout(200)
      expect(await line()).toBe('0,3,true,true')
      await page.mouse.move(400, 300)
      await page.mouse.move(2, 300, { steps: 4 })
      await page.waitForFunction(() => document.querySelector('[data-edge-peek-box]'))
      await page.mouse.move(900, 400, { steps: 4 })
      await page.waitForFunction(() => !document.querySelector('[data-edge-peek-box]'))
      expect(await line()).toBe('0,3,true,true')
      await call('cards', ['p0'])
      await page.waitForTimeout(200)
      expect(await line()).toBe('none')
      await page.close()
    })

    it('guard: reduced motion: the mark and the row\'s status switch, never both at once', async () => {
      const page = await open({ view: 'server', style: 'glass', reduced: true })
      await page.evaluate((src) => Object.assign(window, { __read: new Function(`return (${src})`)() }), readMarks.toString())
      for (const [way, go, done] of [['out', () => hover(page), () => settledOpen(page)], ['back', () => away(page), () => settledSlim(page)]] as const) {
        const all = await frames(page, go, done)
        const both = all.flatMap((f, i) => Object.entries(WANT).filter(([id, w]) => w && f[id].mark > 0.05 && f[id].status > 0.05).map(([id]) => `${way} frame ${i}: ${id} mark ${f[id].mark.toFixed(2)} status ${f[id].status.toFixed(2)}`))
        expect(both.slice(0, 8).join('; '), way).toBe('')
      }
      await page.close()
    })
  })
}
