// Each app's icon over its running mark on real boxes, in the Mac app's engine:
// at every size a button can have, 1.5px at least stay free between what the
// icon draws and the mark, the hollow one too; and the icon stays inside its
// button. The icons and the stylesheet are the app's own.

import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { build } from 'esbuild'
import { webkit, type Browser } from 'playwright'
import { afterAll, beforeAll, describe, expect, it } from 'vitest'

const renderer = resolve(__dirname, '../..')
const css = readFileSync(resolve(__dirname, 'desktop-bar.css'), 'utf8')
const entry = `
  import React from 'react'
  import { createRoot } from 'react-dom/client'
  import { dockKindIcon } from '@/lib/desktop-mode/dock-kinds'
  import { DOC_KINDS } from '@/lib/doc-kinds'
  const kinds = ['chat', 'terminal', 'browser', 'file', 'changes', 'design', 'mobile', 'remote-desktop', 'files', 'agent', 'history', 'workspace', ...DOC_KINDS.map((k) => 'doc:' + k.id)]
  const root = createRoot(document.querySelector('[data-dock-row]'))
  window.show = (width, mark) => root.render(kinds.map((kind) => {
    const Icon = dockKindIcon(kind)
    return <span key={kind} data-dock-app-wrap="" style={{ flex: 'none', width }}><button data-dock-item="" data-kind={kind}><Icon size={20} /><span data-dock-run={mark} /></button></span>
  }))
`

let browser: Browser
let script = ''
beforeAll(async () => {
  browser = await webkit.launch()
  const out = await build({
    stdin: { contents: entry, loader: 'tsx', resolveDir: __dirname },
    bundle: true, write: false, format: 'iife', jsx: 'automatic', define: { 'process.env.NODE_ENV': '"production"' },
    alias: { '@': renderer, '@shared': resolve(renderer, '../shared') },
  })
  script = out.outputFiles[0].text
})
afterAll(async () => browser?.close())

for (const [style, full] of [
  ['glass', 40],
  ['terminal', 32],
] as const)
  describe(`an app's icon and its mark (${style})`, () => {
    it('guard: 1.5px free between them at every size, solid and hollow; the icon is 16 to 20px and inside its button', async () => {
      const p = await browser.newPage({ viewport: { width: 1600, height: 200 } })
      await p.setContent(`<!doctype html><html data-style="${style}"><head><style>*, ::before, ::after { box-sizing: border-box } body { margin: 0 } svg { display: block }</style><style>${css}</style></head><body><div data-desktop-bar=""><nav data-desktop-dock=""><div data-dock-row=""></div></nav></div></body></html>`)
      await p.addScriptTag({ content: script })
      for (let width = 28; width <= full; width++)
        for (const mark of ['', 'minimised']) {
          await p.evaluate(([w, m]) => (window as unknown as { show(w: number, m: string): void }).show(w as number, m as string), [width, mark] as const)
          const seen = await p.evaluate(async () => {
            await new Promise((r) => requestAnimationFrame(() => setTimeout(r, 5)))
            return Array.from(document.querySelectorAll('[data-dock-item]'), (el) => {
              const b = el.getBoundingClientRect()
              const svg = el.querySelector('svg')!
              let top = Infinity
              let bottom = -Infinity
              for (const s of svg.querySelectorAll<SVGGraphicsElement>('path, rect, circle, line, polyline, polygon, ellipse')) {
                const m = s.getScreenCTM()!
                const box = s.getBBox()
                const look = getComputedStyle(s)
                const half = look.stroke === 'none' ? 0 : parseFloat(look.strokeWidth) / 2
                top = Math.min(top, m.f + m.d * (box.y - half))
                bottom = Math.max(bottom, m.f + m.d * (box.y + box.height + half))
              }
              return { kind: el.getAttribute('data-kind'), gap: el.querySelector('[data-dock-run]')!.getBoundingClientRect().top - bottom, top: top - b.top, size: svg.getBoundingClientRect().width }
            })
          })
          expect(seen.length).toBeGreaterThan(15)
          for (const s of seen) {
            const what = JSON.stringify({ width, mark, ...s })
            expect(s.gap, what).toBeGreaterThanOrEqual(1.5)
            expect(s.top, what).toBeGreaterThanOrEqual(2)
            expect(s.size, what).toBeGreaterThanOrEqual(15.9)
            expect(s.size, what).toBeLessThanOrEqual(20.1)
          }
        }
      await p.close()
    })
  })
