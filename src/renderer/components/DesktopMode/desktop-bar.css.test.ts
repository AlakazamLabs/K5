// The dock's look (desktop-bar.css, DesktopDock.tsx), fail loud on: the
// background count reads at 4.5:1 or more (the primary button's own pair,
// never white on the plain accent), Terminal's dock frame takes the shared
// cut like its buttons (with its whole edge, so the cut's diagonal meets one),
// and the sheet forces nothing.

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
const dockSrc = readFileSync(join(__dirname, 'DesktopDock.tsx'), 'utf8')
const nav = dockSrc.slice(dockSrc.indexOf('<nav'), dockSrc.indexOf('>\n', dockSrc.indexOf('<nav')))

describe('desktop-bar.css', () => {
  it('guard: the background count is the primary button\'s pair (fill under its label colour)', () => {
    const body = rule('[data-dock-badge="background"]')
    expect(body).toMatch(/background:\s*var\(--color-accent-fill\)/)
    expect(body).toMatch(/color:\s*var\(--color-on-accent\)/)
    expect(body).not.toMatch(/var\(--color-accent\)/)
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
