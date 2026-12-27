// The App Bar on real boxes, in the Mac app's engine, with its own stylesheet:
// in the middle, as large as it can be; in a narrow window every icon shrinks
// alike to 28 px at least, then only the right side scrolls, and the pinned
// apps, + and the divider stay in sight. A count over an icon isn't cut off
// in what scrolls. All of it between the bar's two groups, never over them,
// also when one of them grows. jsdom has no layout, so only a browser shows this.

import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { webkit, type Browser } from 'playwright'
import { watchAppBarRoom } from '@/lib/desktop-mode/app-bar-room'
import { keepInSight } from '@/lib/desktop-mode/keep-in-sight'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'

const css = readFileSync(resolve(__dirname, 'desktop-bar.css'), 'utf8')
const app = (side: string, i: number): string =>
  `<span data-dock-app-wrap="" data-dock-side="${side}"><button data-dock-item="" data-dock-app="${side}-${i}"><svg width="20" height="20"></svg></button><span data-dock-badge="count">2</span></span>`
const page = (style: string, temporary: number, groups: { left: number; right: number } = { left: 0, right: 0 }): string => `<!doctype html><html data-style="${style}"><head><style>
  *, ::before, ::after { box-sizing: border-box }
  body { margin: 0; --type-sm: 11px }
  [data-desktop-bar] { position: fixed; inset: auto 0 0 0; height: 40px; --dm-strip-h: 40px }
  [data-desktop-bar-strip] { display: flex; justify-content: space-between; height: 40px }
  [data-desktop-bar-strip] > * { display: flex; min-width: 0 }
  [data-desktop-bar-strip] > * > * { flex: none; height: 24px }
</style><style>${css}</style></head><body><div data-desktop-bar=""><div data-desktop-dock-slot=""><nav data-desktop-dock="" data-material="frost" data-dock-motion="slide" data-dock-state="shown">
  ${[0, 1, 2, 3].map((i) => app('pinned', i)).join('')}<button data-dock-item="" data-dock-plus=""><svg width="20" height="20"></svg></button>
  ${temporary ? `<span data-dock-sep=""></span><span data-dock-temporary="">${Array.from({ length: temporary }, (_, i) => app('temporary', i)).join('')}</span>` : ''}
</nav></div><div data-desktop-bar-strip=""><div data-desktop-bar-left=""><div style="width:${groups.left}px"></div></div><div data-desktop-bar-right=""><div style="width:${groups.right}px"></div></div></div></div></body></html>`

let browser: Browser
beforeAll(async () => {
  browser = await webkit.launch()
})
afterAll(async () => browser?.close())

async function measure(style: string, temporary: number, width: number) {
  const p = await browser.newPage({ viewport: { width, height: 400 } })
  await p.setContent(page(style, temporary))
  const seen = await p.evaluate(() => {
    const box = (e: Element) => {
      const r = e.getBoundingClientRect()
      return { left: r.left, right: r.right, top: r.top, bottom: r.bottom, w: r.width, h: r.height }
    }
    const all = (sel: string) => Array.from(document.querySelectorAll(sel)).map(box)
    const right = document.querySelector('[data-dock-temporary]')
    return {
      bar: box(document.querySelector('[data-desktop-dock]')!),
      pinned: all('[data-dock-side="pinned"] [data-dock-item], [data-dock-plus]'),
      temporary: all('[data-dock-side="temporary"] [data-dock-item]'),
      badges: all('[data-dock-side="temporary"] [data-dock-badge]'),
      sep: all('[data-dock-sep]'),
      right: right && { ...box(right), scrolls: right.scrollWidth > right.clientWidth + 1, down: right.scrollHeight > right.clientHeight + 1 },
    }
  })
  await p.close()
  return seen
}

for (const [style, full] of [
  ['glass', 40],
  ['terminal', 32],
] as const)
  describe(`the App Bar's room (${style})`, () => {
    it('guard: with room: full size, square, in the middle, nothing scrolls, and no count is cut off', async () => {
      for (const n of [0, 2, 9]) {
        const m = await measure(style, n, 1440)
        for (const b of [...m.pinned, ...m.temporary]) expect([Math.round(b.w), Math.round(b.h)]).toEqual([full, full])
        expect(Math.abs((m.bar.left + m.bar.right) / 2 - 720)).toBeLessThanOrEqual(1)
        expect(m.right?.scrolls ?? false).toBe(false)
        expect(m.right?.down ?? false).toBe(false)
        for (const b of m.badges) {
          expect(b.top).toBeGreaterThanOrEqual(m.right!.top)
          expect(b.right).toBeLessThanOrEqual(m.right!.right + 0.5)
        }
      }
    })

    it('guard: narrower: every icon gives way alike, square, before anything scrolls', async () => {
      const m = await measure(style, 12, style === 'glass' ? 720 : 620)
      const w = [...m.pinned, ...m.temporary].map((b) => b.w)
      expect(Math.min(...w)).toBeGreaterThanOrEqual(28)
      expect(Math.max(...w)).toBeLessThan(full)
      expect(Math.max(...w) - Math.min(...w)).toBeLessThanOrEqual(3)
      for (const b of [...m.pinned, ...m.temporary]) expect(Math.abs(b.w - b.h)).toBeLessThanOrEqual(1)
      expect(m.right!.scrolls).toBe(false)
    })

    it('guard: a window of 800 px with fifteen others open: all in sight, none under 28 px, nothing scrolls', async () => {
      const m = await measure(style, 15, 800)
      const w = [...m.pinned, ...m.temporary].map((b) => b.w)
      expect(Math.min(...w)).toBeGreaterThanOrEqual(28)
      expect(Math.max(...w)).toBeLessThanOrEqual(full)
      expect(Math.max(...w) - Math.min(...w)).toBeLessThanOrEqual(3)
      expect([m.right!.scrolls, m.bar.left >= 0, m.bar.right <= 800]).toEqual([false, true, true])
    })

    it('guard: between the two groups, never over them; in the window\'s middle, or as near as they leave room', async () => {
      for (const [width, temporary, left, right] of [
        [1280, 15, 300, 260],
        [1000, 15, 300, 260],
        [800, 15, 300, 260],
        [1280, 0, 300, 260],
        [1280, 0, 560, 100],
        [1280, 0, 100, 560],
      ] as const) {
        const p = await browser.newPage({ viewport: { width, height: 400 } })
        await p.setContent(page(style, temporary, { left, right }))
        const seen = await p.evaluate(async (fn) => {
          const $ = (s: string) => document.querySelector<HTMLElement>(s)!
          const watch = new Function(`return (${fn})`)() as (...els: HTMLElement[]) => void
          watch($('[data-desktop-bar]'), $('[data-desktop-bar-left]'), $('[data-desktop-bar-right]'))
          const at = () => {
            const box = (s: string) => $(s).getBoundingClientRect()
            const d = box('[data-desktop-dock]')
            const plus = box('[data-dock-plus]')
            return { from: box('[data-desktop-bar-left] > *').right, left: d.left, right: d.right, to: box('[data-desktop-bar-right] > *').left, plus: plus.right }
          }
          const first = at()
          // A group grows: the server's name gets longer.
          $('[data-desktop-bar-left] > *').style.width = `${$('[data-desktop-bar-left] > *').offsetWidth + 20}px`
          await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(r, 30))))
          return [first, at()]
        }, watchAppBarRoom.toString())
        await p.close()
        for (const m of seen) {
          const what = JSON.stringify({ width, temporary, left, right, m })
          expect(m.left - m.from, what).toBeGreaterThanOrEqual(7.5)
          expect(m.to - m.right, what).toBeGreaterThanOrEqual(7.5)
          expect(m.plus, what).toBeLessThanOrEqual(m.right)
          const w = m.right - m.left
          const middle = Math.min(Math.max(width / 2 - w / 2, m.from + 8), m.to - 8 - w)
          expect(Math.abs(m.left - middle), what).toBeLessThanOrEqual(1.5)
        }
      }
    })

    for (const zoom of [1, 1.5])
      it(`guard: the keyboard on any icon that scrolls: it and its ring are in sight as a whole, at ${zoom * 100} %`, async () => {
        const p = await browser.newPage({ viewport: { width: 520 * zoom, height: 400 } })
        await p.setContent(page(style, 14))
        const cut = await p.evaluate(
          ([fn, z]) => {
            document.documentElement.style.zoom = String(z)
            const bring = new Function(`return (${fn as string})`)() as (box: Element, el: Element) => void
            const box = document.querySelector('[data-dock-temporary]')!
            const icons = Array.from(box.querySelectorAll<HTMLElement>('[data-dock-item]'))
            /** How much of the ring (2px, 2px out) lies outside what scrolls, in window px. */
            const outside = (el: Element): number => {
              const [a, b] = [el.getBoundingClientRect(), box.getBoundingClientRect()]
              const ring = 4 * (z as number)
              return Math.round(Math.max(0, a.right + ring - b.right, b.left - (a.left - ring)))
            }
            const scrolls = box.scrollWidth > box.clientWidth
            const go = (el: HTMLElement, then: boolean): number => {
              el.focus()
              if (then) bring(box, el)
              return outside(el)
            }
            const order = [...icons, ...[...icons].reverse()]
            const alone = order.map((el) => go(el, false))
            box.scrollLeft = 0
            return { scrolls, alone, brought: order.map((el) => go(el, true)) }
          },
          [keepInSight.toString(), zoom] as const,
        )
        await p.close()
        // A browser's own focus leaves some of them out of sight.
        expect(Math.max(...cut.alone)).toBeGreaterThan(4)
        expect(cut.scrolls).toBe(true)
        expect(cut.brought).toEqual(cut.brought.map(() => 0))
      })

    it('guard: too narrow for that: 28 px, only the right side scrolls, and the left side is whole in sight', async () => {
      const m = await measure(style, 20, 420)
      for (const b of [...m.pinned, ...m.temporary]) expect(Math.round(b.w)).toBe(28)
      expect([m.right!.scrolls, m.right!.down]).toEqual([true, false])
      expect([m.bar.left >= 0, m.bar.right <= 420]).toEqual([true, true])
      for (const b of [...m.pinned, ...m.sep]) expect([b.left >= m.bar.left, b.right <= m.right!.left + 4]).toEqual([true, true])
      // Some of the right side is in sight.
      expect(m.right!.w).toBeGreaterThan(60)
    })
  })
