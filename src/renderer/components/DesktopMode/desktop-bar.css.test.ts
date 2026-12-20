// The dock's look (desktop-bar.css, DesktopDock.tsx), fail loud on: the
// background count reads at 4.5:1 or more (the primary button's own pair,
// never white on the plain accent), Terminal's dock frame takes the shared
// cut like its buttons (with its whole edge, so the cut's diagonal meets one),
// the count's digit sits on the type scale at the hint size (the smallest
// size a person reads) inside a badge that still fits it, and the sheet
// forces nothing.

import { readFileSync } from 'fs'
import { join } from 'path'
import { describe, expect, it } from 'vitest'

const css = readFileSync(join(__dirname, 'desktop-bar.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
const rules = Array.from(css.matchAll(/([^{}]+)\{([^}]*)\}/g), (m) => ({ sel: m[1].trim(), body: m[2] }))
const rule = (sel: string): string => {
  const r = rules.find((x) => x.sel === sel)
  if (!r) throw new Error(`no rule for ${sel}`)
  return r.body
}
const typeSm = (style: string): number => {
  const tokens = JSON.parse(readFileSync(join(__dirname, '../../../../styles', style, 'tokens.json'), 'utf8'))
  return parseFloat(String(tokens.type.sm.$value))
}
const px = (body: string, prop: string): number => {
  const m = body.match(new RegExp(`(?:^|;)\\s*${prop}:\\s*([0-9.]+)px`))
  if (!m) throw new Error(`no ${prop} in px`)
  return parseFloat(m[1])
}
const dockSrc = readFileSync(join(__dirname, 'DesktopDock.tsx'), 'utf8')
const nav = dockSrc.slice(dockSrc.indexOf('<nav'), dockSrc.indexOf('>\n', dockSrc.indexOf('<nav')))

describe('desktop-bar.css', () => {
  it('guard: the background count is the primary button\'s pair (fill under its label colour)', () => {
    const body = rule('[data-dock-badge="background"]')
    expect(body).toMatch(/background:\s*var\(--color-accent-fill\)/)
    expect(body).toMatch(/color:\s*var\(--color-on-accent\)/)
    expect(body).not.toMatch(/var\(--color-accent\)/)
  })

  it('guard: the count\'s digit is on the type scale at the hint size, and the badge still fits it', () => {
    const body = rule('[data-dock-badge]')
    expect(body).toMatch(/font-size:\s*var\(--type-sm\)/)
    expect(body).toMatch(/font-weight:\s*600/)
    for (const style of ['glass', 'terminal']) {
      const size = typeSm(style)
      expect(size).toBeGreaterThanOrEqual(11)
      // a line-height-1 digit with at least 2px above and below, and a round
      // badge at least as wide as it is tall
      expect(body).toMatch(/line-height:\s*1\s*;/)
      expect(px(body, 'height')).toBeGreaterThanOrEqual(size + 4)
      expect(px(body, 'min-width')).toBeGreaterThanOrEqual(px(body, 'height'))
    }
  })

  it('guard: Terminal\'s dock frame takes the shared cut, with its whole edge', () => {
    expect(nav).toContain('data-k2-chamfer="surface"')
    expect(rule('html[data-style="terminal"] [data-desktop-dock]')).not.toMatch(/border-bottom-width/)
  })

  it('guard: no :has() and nothing forced', () => {
    expect(css).not.toContain(':has(')
    expect(css).not.toContain('!important')
  })
})
