// The bottom bar's two groups on real boxes, in the Mac app's engine: however
// narrow the window (320 CSS px is 800 px at 250 %; an extra one can be 600),
// nothing of one is drawn over the other. The fit and its rules are the
// app's; the items are stand-ins as wide as the real ones. jsdom has no
// layout, so only a browser shows this.

import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { build } from 'esbuild'
import { webkit, type Browser } from 'playwright'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'

const read = (f: string): string => readFileSync(resolve(__dirname, f), 'utf8')
const rules = [...read('../../globals.css').split('\n').filter((l) => /^[^ *].*data-top-bar-(fit|glyph).*\{.*\}$/.test(l)), read('desktop-bar.css')].join('\n')

/** The bar as DesktopBottomBar.tsx has it, around the stand-ins. */
const strip = /data-desktop-bar-strip=""/.test(read('DesktopBottomBar.tsx')) && read('DesktopBottomBar.tsx')
const usesFit = strip && /ref=\{fit\.bar\}/.test(strip) && /ref=\{fit\.left\}/.test(strip) && /ref=\{fit\.right\}/.test(strip)

const entry = `
  import React from 'react'
  import { createRoot } from 'react-dom/client'
  import { useTopBarFit } from '../TopBar/top-bar-fit'
  const Item = ({ w, ...p }) => <span data-item="" style={{ width: w, height: 24, flex: 'none' }} {...p} />
  const Pipe = () => <span data-item="" data-top-bar-pipe="" style={{ width: 1, height: 16, margin: '0 4px', flex: 'none' }} />
  function Bar({ tabs, gap, more, people, call }) {
    const fit = useTopBarFit()
    const on = window.__fit
    return (
      <div data-desktop-bar-strip="" ref={on ? fit.bar : undefined}>
        <div data-desktop-bar-left="" ref={on ? fit.left : undefined}>
          <div style={{ display: 'flex', flex: 'none', gap, alignItems: 'center' }}>
            <Item w={tabs} />
            <button data-item="" data-server-switcher=""><i style={{ width: 16 }} /><span data-top-bar-label="server">Studio</span><i style={{ width: 12 }} /></button>
          </div>
        </div>
        <div data-desktop-bar-right="" ref={on ? fit.right : undefined} style={on ? { flexShrink: 0 } : undefined}>
          <Item w={28} data-desktop-overview-button="" />
          {people ? <Item w={96} data-top-bar-optional="" /> : null}
          <div data-top-bar-cluster="" style={{ display: 'flex', flex: 'none', gap: 4, alignItems: 'center' }}>
            {more ? <Item w={more} /> : null}
            {people ? <Item w={80} /> : null}
            {people || call ? <Item w={24} {...(call ? { 'data-top-bar-live': '' } : {})} /> : null}
            {call ? <Item w={260} /> : null}
            {people || call ? <Pipe /> : null}
            <div data-top-bar-usage=""><button data-item="" style={{ display: 'flex', height: 24, padding: '0 6px' }}><i data-top-bar-label="usage" style={{ width: 33 }} /><i data-top-bar-glyph="" style={{ width: 14 }} /></button></div>
            <Pipe /><Item w={28} /><Item w={28} /><Item w={28} /><Pipe /><Item w={28} data-admin-profile="" />
          </div>
        </div>
      </div>
    )
  }
  const root = createRoot(document.getElementById('root'))
  window.show = (p) => root.render(<Bar {...p} />)
`

let browser: Browser
let script = ''
beforeAll(async () => {
  browser = await webkit.launch()
  const out = await build({ stdin: { contents: entry, loader: 'tsx', resolveDir: __dirname }, bundle: true, write: false, format: 'iife', jsx: 'automatic', define: { 'process.env.NODE_ENV': '"production"' } })
  script = out.outputFiles[0].text
})
afterAll(async () => browser?.close())

for (const [style, inset, padding, tabs, gap] of [
  ['glass', 8, 0, 214, 8],
  ['terminal', 0, 12, 228, 0],
] as const)
  describe(`the bottom bar's groups (${style})`, () => {
    it('guard: from 1000 to 320 px and back, no item is drawn over another, and with room everything is there', async () => {
      const p = await browser.newPage({ viewport: { width: 1000, height: 200 } })
      await p.setContent(`<!doctype html><html data-style="${style}"><head><style>
        *, ::before, ::after { box-sizing: border-box } body { margin: 0 } i { flex: none; height: 12px }
        button { border: 0; margin: 0; font: 11px monospace; flex: none }
        #root { padding: 0 ${inset}px }
        [data-server-switcher] { width: 140px; height: 24px; display: flex; gap: 6px; align-items: center; padding: 0 12px }
        [data-server-switcher] [data-top-bar-label] { flex: 1 }
        [data-desktop-bar-strip] { display: flex; align-items: center; justify-content: space-between; padding-inline: ${padding}px }
        [data-desktop-bar-strip] > * { display: flex; align-items: center; min-width: 0; gap: 4px }
      </style><style>${rules}</style></head><body><div data-desktop-bar="" style="position: static"><div id="root"></div></div></body></html>`)
      await p.evaluate((on) => void ((window as unknown as { __fit: boolean }).__fit = on), Boolean(usesFit))
      await p.addScriptTag({ content: script })
      await p.evaluate((props) => (window as unknown as { show(p: object): void }).show(props), { tabs, gap })
      const at = async (width: number) => {
        await p.setViewportSize({ width, height: 200 })
        return p.evaluate(async () => {
          await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(r, 5))))
          const items = (side: string) => Array.from(document.querySelectorAll(`[data-desktop-bar-${side}] [data-item]`), (e) => e.getBoundingClientRect()).filter((r) => r.width > 0)
          const [l, r] = [items('left'), items('right')]
          return {
            step: document.querySelector<HTMLElement>('[data-desktop-bar-strip]')!.dataset.topBarFit ?? 'none',
            gap: Math.min(...r.map((b) => b.left)) - Math.max(...l.map((b) => b.right)),
            in: Math.min(...l.map((b) => b.left)) >= 0 && Math.max(...r.map((b) => b.right)) <= innerWidth,
            there: l.length + r.length,
          }
        })
      }
      const full = await at(1000)
      expect(full.there).toBe(10)
      const widths = Array.from({ length: 69 }, (_, i) => 1000 - i * 10)
      for (const width of [...widths, ...[...widths].reverse()]) {
        const m = await at(width)
        const what = JSON.stringify({ width, m })
        expect(m.gap, what).toBeGreaterThanOrEqual(7.5)
        expect(m.in, what).toBe(true)
      }
      // At the narrowest: the page tabs and the profile.
      expect((await at(320)).there).toBe(2)
      expect((await at(1000)).there).toBe(10)
      // People, the voice button and the ready pill before Usage; then a call.
      // At the narrowest only the profile stays, in a call its button too.
      const show = (more: object) => p.evaluate((props) => (window as unknown as { show(p: object): void }).show(props), { tabs, gap, ...more })
      for (const [more, least] of [
        [{ people: true }, 2],
        [{ call: true }, 3],
        [{ people: true, call: true }, 3],
      ] as const) {
        await show(more)
        for (const width of [...widths, ...[...widths].reverse()]) {
          const m = await at(width)
          const what = JSON.stringify({ more, width, m })
          expect(m.gap, what).toBeGreaterThanOrEqual(7.5)
          expect(m.in, what).toBe(true)
        }
        expect((await at(320)).there, JSON.stringify(more)).toBe(least)
      }
      // They leave while they are hidden: what fits again comes back.
      await show({})
      const alone = (await at(520)).there
      await show({ people: true, call: true })
      expect((await at(520)).there).toBe(3)
      await show({})
      expect((await at(520)).there).toBe(alone)
      expect(alone).toBeGreaterThan(3)
      // Something joins the right group: it gives way at once.
      await at(640)
      await p.evaluate((props) => (window as unknown as { show(p: object): void }).show(props), { tabs, gap, more: 60 })
      expect((await at(640)).gap).toBeGreaterThanOrEqual(7.5)
      await p.close()
    })
  })
