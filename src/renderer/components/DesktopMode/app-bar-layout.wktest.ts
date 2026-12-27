// The App Bar on real boxes, in the Mac app's engine, with its own stylesheet:
// in the middle, as large as it can be; in a narrow window every icon shrinks
// alike to 28 px at least, then only the right side scrolls, and the pinned
// apps, + and the divider stay in sight. A count over an icon isn't cut off
// in what scrolls. All of it between the bar's two groups, or in a row of its
// own above them, never over them while it is kept shown. jsdom has no layout, so only a browser shows this.

import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { webkit, type Browser, type Page } from 'playwright'
import { watchAppBarRoom } from '@/lib/desktop-mode/app-bar-room'
import { keepInSight, noteScrollsOn, watchFrontApp } from '@/lib/desktop-mode/keep-in-sight'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'

const css = readFileSync(resolve(__dirname, 'desktop-bar.css'), 'utf8')
const app = (side: string, i: number): string =>
  `<span data-dock-app-wrap="" data-dock-side="${side}"><button data-dock-item="" data-dock-app="${side}-${i}"><svg width="20" height="20"></svg></button><span data-dock-badge="count">2</span></span>`
const page = (style: string, temporary: number, groups: { left: number; right: number; kept?: boolean; pinned?: number } = { left: 0, right: 0 }): string => `<!doctype html><html data-style="${style}"><head><style>
  *, ::before, ::after { box-sizing: border-box }
  body { margin: 0; --type-sm: 11px }
  [data-desktop-bar] { position: fixed; inset: auto 0 0 0; --dm-strip-h: 40px }
  [data-desktop-bar-strip] { display: flex; justify-content: space-between; height: 40px }
  [data-desktop-bar-strip] > * { display: flex; min-width: 0 }
  [data-desktop-bar-strip] > * > * { flex: none; height: 24px }
</style><style>${css}</style></head><body><div data-desktop-bar="" ${groups.kept ? 'data-dock-pinned=""' : ''}><div data-desktop-dock-slot=""><nav data-desktop-dock="" data-material="frost" data-dock-motion="slide" data-dock-state="shown"><div data-dock-row="">
  ${Array.from({ length: groups.pinned ?? 4 }, (_, i) => app('pinned', i)).join('')}<button data-dock-item="" data-dock-plus=""><svg width="20" height="20"></svg></button>
  ${temporary ? `<span data-dock-sep=""></span><span data-dock-temporary="">${Array.from({ length: temporary }, (_, i) => app('temporary', i)).join('')}</span>` : ''}
</div></nav></div><div data-desktop-bar-strip=""><div data-desktop-bar-left=""><div style="width:${groups.left}px"></div></div><div data-desktop-bar-right=""><div style="width:${groups.right}px"></div></div></div></div></body></html>`

let browser: Browser
beforeAll(async () => {
  browser = await webkit.launch()
})
afterAll(async () => browser?.close())

async function measure(style: string, temporary: number, width: number) {
  const p = await browser.newPage({ viewport: { width, height: 400 } })
  await p.setContent(page(style, temporary))
  // The whole width, where the right side may scroll.
  await p.evaluate(() => document.querySelector('[data-desktop-bar]')!.setAttribute('data-dock-wide', ''))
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

/** The page with the bar's real watcher on it. */
async function open(style: string, width: number, temporary: number, groups: Parameters<typeof page>[2]) {
  const p = await browser.newPage({ viewport: { width, height: 400 } })
  await p.setContent(page(style, temporary, groups))
  await p.evaluate((fn) => {
    const $ = (s: string) => document.querySelector<HTMLElement>(s)!
    const watch = new Function(`return (${fn})`)() as (...els: HTMLElement[]) => void
    watch($('[data-desktop-bar]'), $('[data-desktop-bar-left]'), $('[data-desktop-bar-right]'))
  }, watchAppBarRoom.toString())
  return p
}

/** Where things are once a change has settled. */
const where = (p: Page) =>
  p.evaluate(async () => {
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(r, 10))))
    const $ = (s: string) => document.querySelector<HTMLElement>(s)!
    const box = (s: string) => $(s).getBoundingClientRect()
    const d = box('[data-desktop-dock]')
    const right = document.querySelector('[data-dock-temporary]')
    return {
      wide: $('[data-desktop-bar]').hasAttribute('data-dock-wide'),
      from: box('[data-desktop-bar-left] > *').right,
      to: box('[data-desktop-bar-right] > *').left,
      strip: box('[data-desktop-bar-strip]').top,
      barTop: box('[data-desktop-bar]').top,
      left: d.left,
      right: d.right,
      top: d.top,
      bottom: d.bottom,
      plus: box('[data-dock-plus]').right,
      smallest: Math.min(...Array.from(document.querySelectorAll('[data-dock-item]'), (e) => e.getBoundingClientRect().width)),
      scrolls: (right ? right.scrollWidth > right.clientWidth + 1 : false) || Math.max(...Array.from(document.querySelectorAll('[data-dock-item]'), (e) => e.getBoundingClientRect().right)) > d.right,
    }
  })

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

    it('guard: between the two groups, in the window\'s middle or as near as they leave room; without the room a row of its own above them; never over them', async () => {
      for (const [width, temporary, left, right, pinned, row] of [
        [1280, 15, 300, 260, 4, style === 'glass'],
        [1000, 15, 300, 260, 4, true],
        [1000, 5, 300, 260, 4, false],
        [800, 15, 330, 260, 4, true],
        [640, 15, 300, 260, 4, true],
        [640, 0, 300, 260, 4, true],
        [1280, 0, 300, 260, 4, false],
        [1280, 0, 560, 100, 4, false],
        [1280, 0, 100, 560, 4, false],
        [800, 3, 300, 260, 10, true],
        [520, 6, 200, 160, 10, true],
      ] as const) {
        const p = await open(style, width, temporary, { left, right, pinned, kept: true })
        for (const grown of [0, 20]) {
          if (grown) await p.evaluate((by) => void (document.querySelector<HTMLElement>('[data-desktop-bar-left] > *')!.style.width = `${document.querySelector<HTMLElement>('[data-desktop-bar-left] > *')!.offsetWidth + by}px`), grown)
          const m = await where(p)
          const what = JSON.stringify({ width, temporary, left, right, pinned, grown, m })
          expect(m.wide, what).toBe(row)
          if (row) {
            // Above the groups, whole, in the middle, and the desktop ends above it.
            expect(m.bottom, what).toBeLessThanOrEqual(m.strip + 0.5)
            expect(Math.abs(m.barTop - m.top), what).toBeLessThanOrEqual(0.5)
            expect(Math.abs((m.left + m.right) / 2 - width / 2), what).toBeLessThanOrEqual(1)
            expect([m.left >= 0, m.right <= width], what).toEqual([true, true])
          } else {
            expect(m.left - m.from, what).toBeGreaterThanOrEqual(7.5)
            expect(m.to - m.right, what).toBeGreaterThanOrEqual(7.5)
            const w = m.right - m.left
            const middle = Math.min(Math.max(width / 2 - w / 2, m.from + 8), m.to - 8 - w)
            expect(Math.abs(m.left - middle), what).toBeLessThanOrEqual(1.5)
            // Between the groups every app is in sight.
            expect([m.smallest >= 27.5, m.scrolls], what).toEqual([true, false])
          }
          expect(m.plus, what).toBeLessThanOrEqual(m.right)
        }
        await p.close()
      }
    })

    it('guard: narrower px by px the row comes once, as soon as not every app fits at 28 px; wider again it goes once, with room for one more icon', async () => {
      const gap = style === 'glass' ? 8 : 4
      const p = await open(style, 1010, 5, { left: 300, right: 260, kept: true })
      const at = async (width: number) => {
        await p.setViewportSize({ width, height: 400 })
        return where(p)
      }
      const widths = Array.from({ length: 131 }, (_, i) => 1010 - i)
      const down: boolean[] = []
      for (const w of widths) {
        const m = await at(w)
        down.push(m.wide)
        if (!m.wide) expect([w, m.smallest >= 27.5, m.scrolls]).toEqual([w, true, false])
      }
      const up: boolean[] = []
      for (const w of [...widths].reverse()) up.push((await at(w)).wide)
      up.reverse()
      const [came, went] = [down.indexOf(true), up.indexOf(true)]
      expect(went).toBeGreaterThan(0)
      expect(down).toEqual(widths.map((_, i) => i >= came))
      expect(up).toEqual(widths.map((_, i) => i >= went))
      expect(came - went).toBe(28 + gap)
      await p.close()
    })

    it('guard: one app opened and closed at the edge brings the row, and it stays', async () => {
      const p = await open(style, style === 'glass' ? 960 : 915, 5, { left: 300, right: 260, kept: true })
      const wide = async () => (await where(p)).wide
      const more = () => p.evaluate(() => void document.querySelector('[data-dock-temporary]')!.append(document.querySelector('[data-dock-side="temporary"]')!.cloneNode(true)))
      const fewer = () => p.evaluate(() => document.querySelector('[data-dock-temporary]')!.lastElementChild!.remove())
      const seen = [await wide()]
      for (const step of [more, fewer, more, fewer]) {
        await step()
        seen.push(await wide())
      }
      expect(seen).toEqual([false, true, true, true, true])
      // Two fewer: there is room to spare.
      await fewer()
      expect(await wide()).toBe(false)
      await p.close()
    })

    it('guard: narrower or wider, the app in front stays in sight, on the right side and when all of it scrolls', async () => {
      for (const [temporary, pinned, front, to] of [
        [15, 4, '[data-dock-app="temporary-14"]', 480],
        [3, 10, '[data-dock-app="pinned-9"]', 320],
      ] as const) {
        const p = await open(style, 1700, temporary, { left: 200, right: 160, pinned, kept: true })
        await p.evaluate(
          ([sel, keep, note, watch]) => {
            document.querySelector(sel)!.setAttribute('data-cur', '')
            const start = new Function(`${keep}; ${note}; return (${watch})`)() as (boxes: Element[]) => void
            start([document.querySelector('[data-dock-temporary]')!, document.querySelector('[data-dock-row]')!])
          },
          [front, keepInSight.toString(), noteScrollsOn.toString(), watchFrontApp.toString()] as const,
        )
        for (const width of [to, to + 60, to - 20]) {
          await p.setViewportSize({ width, height: 400 })
          await where(p)
          const m = await p.evaluate((sel) => {
            const el = document.querySelector(sel)!
            const nav = document.querySelector('[data-desktop-dock]')!.getBoundingClientRect()
            const right = el.closest('[data-dock-temporary]')?.getBoundingClientRect() ?? nav
            const a = el.getBoundingClientRect()
            return { left: a.left - Math.max(nav.left, right.left), right: Math.min(nav.right, right.right) - a.right }
          }, front)
          const what = JSON.stringify({ front, width, m })
          expect(m.left, what).toBeGreaterThanOrEqual(3.5)
          expect(m.right, what).toBeGreaterThanOrEqual(3.5)
        }
        await p.close()
      }
    })

    it('guard: not kept shown and short of room: the whole width, at the window\'s foot, over the groups while it is called up', async () => {
      const p = await open(style, 800, 15, { left: 330, right: 260 })
      const m = await where(p)
      expect([m.wide, m.right - m.left > 400, m.bottom > m.strip]).toEqual([true, true, true])
      expect(m.barTop).toBeGreaterThanOrEqual(m.strip - 0.5)
      await p.close()
    })

    it('guard: an icon cut at an end shows no count, one in sight does; Terminal says with a line and the tray\'s colour that it goes on', async () => {
      const p = await open(style, 480, 15, { left: 200, right: 160, kept: true })
      const seen = await p.evaluate((note) => {
        const box = document.querySelector<HTMLElement>('[data-dock-temporary]')!
        const mark = new Function(`return (${note})`)() as (box: Element) => void
        const wide = box.scrollWidth
        const out = [0, 50, box.scrollWidth].map((to) => {
          box.scrollLeft = to
          mark(box)
          const b = box.getBoundingClientRect()
          const counts = Array.from(box.querySelectorAll('[data-dock-app-wrap]'), (wrap) => {
            const r = wrap.getBoundingClientRect()
            const count = wrap.querySelector('[data-dock-badge]')!.getBoundingClientRect()
            const cut = r.left < b.left + (box.hasAttribute('data-more-start') ? 5.5 : -1) || count.right > b.right - (box.hasAttribute('data-more-end') ? 5.5 : -1)
            return cut === (getComputedStyle(wrap.querySelector('[data-dock-badge]')!).opacity === '0')
          })
          const end = getComputedStyle(box, '::after')
          return { counts: counts.every(Boolean), end: end.content !== 'none' && end.position === 'sticky', fade: getComputedStyle(box).maskImage !== 'none', wide: box.scrollWidth }
        })
        return { out, wide }
      }, noteScrollsOn.toString())
      const terminal = style === 'terminal'
      expect(seen.out.map((o) => o.counts)).toEqual([true, true, true])
      expect(seen.out.map((o) => o.end)).toEqual([terminal, terminal, false])
      expect(seen.out.map((o) => o.fade)).toEqual([!terminal, !terminal, !terminal])
      // The line takes no room.
      expect(seen.out.map((o) => o.wide)).toEqual([seen.wide, seen.wide, seen.wide])
      await p.close()
    })

    if (style === 'terminal')
      it('guard: beyond the line there is only the tray, up to its frame, at each end where it goes on; the frame is whole', async () => {
        for (const [temporary, pinned, width] of [
          [3, 10, 320],
          [15, 4, 480],
        ] as const) {
          const p = await open(style, width, temporary, { left: 120, right: 100, pinned, kept: true })
          // Every app in one loud colour, the tray, its line and its frame each in theirs.
          await p.addStyleTag({
            content: `:root { --color-bg-surface: rgb(250, 250, 250); --color-control-edge: rgb(0, 0, 200); --color-border: rgb(0, 160, 0); --color-divider: rgb(250, 250, 250) }
              html [data-desktop-dock] [data-dock-item] { background: rgb(200, 0, 0) !important; border-color: rgb(200, 0, 0) !important } [data-dock-badge] { visibility: hidden }`,
          })
          await where(p)
          const tight = pinned === 10
          for (const end of tight ? (['left', 'right'] as const) : (['right'] as const)) {
            await p.evaluate(
              ([to, note]) => {
                const box = [...document.querySelectorAll<HTMLElement>('[data-dock-temporary], [data-dock-row]')].find((e) => e.scrollWidth > e.clientWidth + 1)!
                const mark = new Function(`return (${note})`)() as (box: Element) => void
                // Short of the very end, at several places: some app lies under the edge each time.
                box.scrollLeft = to === 'left' ? box.scrollWidth : 0
                mark(box)
              },
              [end, noteScrollsOn.toString()] as const,
            )
            for (const back of [0, 7, 14, 21]) {
              await p.evaluate(
                ([to, by]) => {
                  const box = [...document.querySelectorAll<HTMLElement>('[data-dock-temporary], [data-dock-row]')].find((e) => e.scrollWidth > e.clientWidth + 1)!
                  box.scrollLeft = to === 'left' ? box.scrollWidth - box.clientWidth - (by as number) : (by as number)
                },
                [end, back] as const,
              )
              const nav = await p.evaluate(() => {
                const r = document.querySelector('[data-desktop-dock]')!.getBoundingClientRect()
                return { x: r.left, y: r.top, width: r.width, height: r.height }
              })
              const png = (await p.screenshot({ clip: { ...nav, y: nav.y + nav.height / 2, height: 1 } })).toString('base64')
              const row = await p.evaluate(async (data) => {
                const img = new Image()
                img.src = `data:image/png;base64,${data}`
                await img.decode()
                const c = document.createElement('canvas')
                c.width = img.width
                c.height = 1
                const g = c.getContext('2d')!
                g.drawImage(img, 0, 0)
                const d = g.getImageData(0, 0, img.width, 1).data
                return Array.from({ length: img.width }, (_, i) => `${d[i * 4]},${d[i * 4 + 1]},${d[i * 4 + 2]}`)
              }, png)
              // From the frame inwards: the frame, 5px of tray, the line.
              const seen = (end === 'left' ? row : row.reverse()).slice(0, 7)
              expect(seen.join(' '), JSON.stringify({ width, end, back })).toBe(['0,160,0', ...Array(5).fill('250,250,250'), '0,0,200'].join(' '))
            }
          }
          await p.close()
        }
      })

    it('guard: hardly wider than one icon, what scrolls still shows it whole, and bringing it in again moves nothing', async () => {
      const p = await open(style, 480, 15, { left: 200, right: 160, kept: true })
      for (const width of [40, 57, 87]) {
        const seen = await p.evaluate(
          ([fn, w]) => {
            const bring = new Function(`return (${fn})`)() as (box: Element, el: Element) => void
            const box = document.querySelector<HTMLElement>('[data-dock-temporary]')!
            box.style.flex = `0 0 ${w}px`
            const icons = Array.from(box.querySelectorAll('[data-dock-item]'))
            return [...icons, ...[...icons].reverse()].map((el) => {
              bring(box, el)
              const at = box.scrollLeft
              const [a, b] = [el.getBoundingClientRect(), box.getBoundingClientRect()]
              bring(box, el)
              return { whole: a.left >= b.left - 0.5 && a.right <= b.right + 0.5, still: box.scrollLeft === at }
            })
          },
          [keepInSight.toString(), width] as const,
        )
        expect(seen.filter((x) => !x.whole || !x.still), String(width)).toEqual([])
      }
      await p.close()
    })

    it('guard: px by px, no count is ever cut: one that would reach the end where it goes on isn\'t there, one clear of it is', async () => {
      for (const [width, temporary, pinned] of [
        [480, 15, 4],
        [320, 3, 10],
      ] as const) {
        const p = await open(style, width, temporary, { left: 120, right: 100, pinned, kept: true })
        await where(p)
        const seen = await p.evaluate((note) => {
          const mark = new Function(`return (${note})`)() as (box: Element) => void
          const box = [...document.querySelectorAll<HTMLElement>('[data-dock-temporary], [data-dock-row]')].find((e) => e.scrollWidth > e.clientWidth + 1)!
          const out: { at: number; count: number; from: number; to: number; shown: boolean }[] = []
          for (let at = 0; at <= box.scrollWidth - box.clientWidth; at++) {
            box.scrollLeft = at
            mark(box)
            const b = box.getBoundingClientRect()
            const goesOn = box.scrollLeft < box.scrollWidth - box.clientWidth - 1
            for (const wrap of box.querySelectorAll('[data-dock-app-wrap]')) {
              const badge = wrap.querySelector('[data-dock-badge]')!
              const c = badge.getBoundingClientRect()
              // Where it goes on: the line, or all but gone in the fade. One px
              // from its end counts as the end.
              out.push({ at, count: b.right - c.right, from: wrap.getBoundingClientRect().left - b.left, to: goesOn ? 6 : -1, shown: getComputedStyle(badge).opacity === '1' })
            }
          }
          return out
        }, noteScrollsOn.toString())
        expect(seen.filter((x) => x.shown && x.count < x.to - 0.6), String(width)).toEqual([])
        expect(seen.filter((x) => !x.shown && x.count > x.to + 0.6 && x.from > 6.6), String(width)).toEqual([])
        await p.close()
      }
    })

    it('guard: all of it scrolled, then wide enough again: every count in sight shows, one cut at an end doesn\'t', async () => {
      const p = await open(style, 320, 6, { left: 120, right: 100, pinned: 10, kept: true })
      await p.evaluate(
        ([keep, note, watch]) => {
          const start = new Function(`${keep}; ${note}; return (${watch})`)() as (boxes: Element[]) => void
          start([document.querySelector('[data-dock-temporary]')!, document.querySelector('[data-dock-row]')!])
        },
        [keepInSight.toString(), noteScrollsOn.toString(), watchFrontApp.toString()] as const,
      )
      await where(p)
      await p.evaluate((note) => {
        const row = document.querySelector<HTMLElement>('[data-dock-row]')!
        row.scrollLeft = row.scrollWidth
        ;(new Function(`return (${note})`)() as (box: Element) => void)(row)
      }, noteScrollsOn.toString())
      const counts = () =>
        p.evaluate(() => {
          const box = document.querySelector('[data-dock-temporary]')!
          const right = box.getBoundingClientRect()
          return Array.from(document.querySelectorAll('[data-dock-app-wrap]'), (wrap) => {
            const r = wrap.getBoundingClientRect()
            const scrolls = wrap.closest('[data-dock-temporary]') !== null && right.width > 0
            const count = wrap.querySelector('[data-dock-badge]')!.getBoundingClientRect()
            const cut = scrolls && (r.left < right.left + (box.hasAttribute('data-more-start') ? 5.5 : -1) || count.right > right.right - (box.hasAttribute('data-more-end') ? 5.5 : -1))
            return { cut, shown: getComputedStyle(wrap.querySelector('[data-dock-badge]')!).opacity === '1' }
          })
        })
      for (const width of [540, 1400]) {
        await p.setViewportSize({ width, height: 400 })
        await where(p)
        const seen = await counts()
        expect(seen.filter((c) => c.shown === c.cut), String(width)).toEqual([])
        // The narrower one has both kinds.
        if (width === 540) expect(seen.some((c) => c.cut)).toBe(true)
      }
      await p.close()
    })

    it('guard: another style, other gaps: the room is worked out again', async () => {
      const p = await open(style, 1056, 1, { left: 300, right: 260, pinned: 11, kept: true })
      const wide = async () => (await where(p)).wide
      const turn = (to: string) => p.evaluate((s) => void (document.documentElement.dataset.style = s), to)
      const other = style === 'glass' ? 'terminal' : 'glass'
      expect(await wide()).toBe(style === 'glass')
      await turn(other)
      expect(await wide()).toBe(other === 'glass')
      await turn(style)
      expect(await wide()).toBe(style === 'glass')
      await p.close()
    })

    it('guard: a window too narrow even for the pinned ones alone: the icons scroll as one row, its frame stays, and the keyboard reaches each of them', async () => {
      const p = await open(style, 320, 3, { left: 120, right: 100, pinned: 10, kept: true })
      const out = await p.evaluate((fn) => {
        const bring = new Function(`return (${fn})`)() as (box: Element, el: Element) => void
        const nav = document.querySelector('[data-desktop-dock]')!
        const row = document.querySelector('[data-dock-row]')!
        const icons = Array.from(nav.querySelectorAll<HTMLElement>('[data-dock-item]'))
        let far = 0
        const seen = [...icons, ...[...icons].reverse()].map((el) => {
          el.focus()
          bring(row, el)
          far = Math.max(far, row.scrollLeft)
          const [a, b] = [el.getBoundingClientRect(), nav.getBoundingClientRect()]
          return nav.scrollLeft === 0 && a.width >= 27.5 && a.left - 4 >= b.left - 0.5 && a.right + 4 <= b.right + 0.5
        })
        return [...seen, far > 0]
      }, keepInSight.toString())
      expect(out).toEqual(out.map(() => true))
      const m = await where(p)
      expect([m.left >= 0, m.right <= 320, m.bottom <= m.strip + 0.5]).toEqual([true, true, true])
      await p.close()
    })

    for (const zoom of [1, 1.5])
      it(`guard: the keyboard on any icon that scrolls: it and its ring are in sight as a whole, at ${zoom * 100} %`, async () => {
        const p = await browser.newPage({ viewport: { width: 520 * zoom, height: 400 } })
        await p.setContent(page(style, 14))
        await p.evaluate(() => document.querySelector('[data-desktop-bar]')!.setAttribute('data-dock-wide', ''))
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
