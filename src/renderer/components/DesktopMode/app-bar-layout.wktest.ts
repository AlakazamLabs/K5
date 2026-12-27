// The App Bar on real boxes, in the Mac app's engine, with its own stylesheet:
// in the middle, as large as it can be; in a narrow window every icon shrinks
// alike to 28 px at least, then only the right side scrolls, and the pinned
// apps, + and the divider stay in sight. A count over an icon isn't cut off
// in what scrolls. jsdom has no layout, so only a browser shows this.

import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { webkit, type Browser } from 'playwright'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'

const css = readFileSync(resolve(__dirname, 'desktop-bar.css'), 'utf8')
const app = (side: string, i: number): string =>
  `<span data-dock-app-wrap="" data-dock-side="${side}"><button data-dock-item="" data-dock-app="${side}-${i}"><svg width="20" height="20"></svg></button><span data-dock-badge="count">2</span></span>`
const page = (style: string, temporary: number): string => `<!doctype html><html data-style="${style}"><head><style>
  *, ::before, ::after { box-sizing: border-box }
  body { margin: 0; --type-sm: 11px }
  [data-desktop-bar] { position: fixed; inset: auto 0 0 0; height: 40px; --dm-strip-h: 40px }
</style><style>${css}</style></head><body><div data-desktop-bar=""><nav data-desktop-dock="" data-material="frost" data-dock-motion="slide" data-dock-state="shown">
  ${[0, 1, 2, 3].map((i) => app('pinned', i)).join('')}<button data-dock-item="" data-dock-plus=""><svg width="20" height="20"></svg></button>
  ${temporary ? `<span data-dock-sep=""></span><span data-dock-temporary="">${Array.from({ length: temporary }, (_, i) => app('temporary', i)).join('')}</span>` : ''}
</nav></div></body></html>`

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
