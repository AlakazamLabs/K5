// Desktop mode's grid (desktop-mode.css), fail loud on the rules that keep
// the shell tidy: no row (and no gap) above the sidebar when there is no
// button strip; the bottom bar runs the full width and the sidebar ends
// above it; the strip never widens a collapsed rail's column; in Glass
// the bottom bar has no hairline and no top bar's margin under it; and
// every rule sits under the mode's own mark.

import { readFileSync } from 'fs'
import { join } from 'path'
import { describe, expect, it } from 'vitest'

const css = readFileSync(join(__dirname, 'desktop-mode.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
const rules = Array.from(css.matchAll(/([^{}]+)\{([^}]*)\}/g), (m) => ({ sel: m[1].trim(), body: m[2] }))
const rule = (sel: string): string => {
  const r = rules.find((x) => x.sel === sel)
  if (!r) throw new Error(`no rule for ${sel}`)
  return r.body
}

describe('desktop-mode.css', () => {
  it('guard: no strip means two rows, the sidebar from the top', () => {
    expect(rule('[data-desktop-shell]')).toMatch(/grid-template-rows:\s*minmax\(0, 1fr\) auto/)
    expect(rule('[data-desktop-shell] > :first-child')).toMatch(/grid-area:\s*1 \/ 1 \/ 2 \/ 2/)
    expect(rule('[data-desktop-shell][data-sidebar-top]')).toMatch(/grid-template-rows:\s*auto minmax\(0, 1fr\) auto/)
  })

  it('guard: the bottom bar runs the full width, the sidebar ends above it, the desktop keeps its place', () => {
    // No strip: the sidebar is row 1, the bar row 2 across both columns.
    expect(rule('[data-desktop-shell] > [data-desktop-bar]')).toMatch(/grid-area:\s*2 \/ 1 \/ 3 \/ 3/)
    expect(rule('[data-desktop-shell] > [data-call-tile-area]')).toMatch(/grid-area:\s*1 \/ 2 \/ 2 \/ 3/)
    // With the strip: the sidebar is row 2 under it, the bar row 3 across both.
    expect(rule('[data-desktop-shell][data-sidebar-top] > :first-child')).toMatch(/grid-area:\s*2 \/ 1 \/ 3 \/ 2/)
    expect(rule('[data-desktop-shell][data-sidebar-top] > [data-desktop-bar]')).toMatch(/grid-area:\s*3 \/ 1 \/ 4 \/ 3/)
    expect(rule('[data-desktop-shell][data-sidebar-top] > [data-call-tile-area]')).toMatch(/grid-area:\s*1 \/ 2 \/ 3 \/ 3/)
    expect(css).not.toContain('!important')
  })

  it('guard: the strip never sets the column width', () => {
    expect(rule('[data-desktop-shell] > [data-desktop-sidebar-top]')).toMatch(/width:\s*0;\s*min-width:\s*100%/)
  })

  it('guard: Glass bottom bar: no hairline, no margin under it', () => {
    const body = rule('[data-style="glass"] [data-chrome="bar"][data-bar-edge="bottom"]:not([data-zen-root] *)')
    expect(body).toMatch(/margin-bottom:\s*0/)
    expect(body).toMatch(/border-top-width:\s*0/)
  })

  it('guard: no :has() (attributes React sets instead)', () => {
    expect(css).not.toContain(':has(')
  })

  it('every rule is the mode\'s own', () => {
    for (const r of rules) expect(r.sel).toMatch(/\[data-desktop-shell\]|\[data-bar-edge="bottom"\]|\[data-desktop-sidebar-top\]/)
  })
})
