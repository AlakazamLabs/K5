// The dock's buttons are glyphs only, so each one carries its words twice:
// an accessible name (aria-label, kept when hover tips are off) and a hover
// tip (`title={tip(...)}`). Read from the source: every button the dock
// draws, the apps, + and the pin.

import { readFileSync } from 'fs'
import { join } from 'path'
import { describe, expect, it } from 'vitest'

const src = readFileSync(join(__dirname, 'DesktopDock.tsx'), 'utf8')
const buttons = src.split('<button').slice(1).map((b) => b.slice(0, b.indexOf('>\n')))

describe('the dock says what its buttons do', () => {
  it('guard: every dock button has an accessible name and a hover tip', () => {
    const dock = buttons.filter((b) => b.includes('data-dock-item'))
    expect(dock.length).toBeGreaterThanOrEqual(3)
    for (const b of dock) {
      expect(b).toMatch(/aria-label=/)
      expect(b).toMatch(/title=\{tip\(/)
    }
  })

  it('guard: + and the pin name what they do', () => {
    const plus = buttons.find((b) => b.includes('data-dock-plus')) ?? ''
    const pin = buttons.find((b) => b.includes('data-dock-pin')) ?? ''
    expect(plus).toContain('aria-label="Open a window"')
    expect(plus).toContain("tip('Open a window')")
    expect(pin).toContain('aria-label="Keep the dock shown"')
    expect(pin).toContain("'Keep the dock shown'")
  })
})
