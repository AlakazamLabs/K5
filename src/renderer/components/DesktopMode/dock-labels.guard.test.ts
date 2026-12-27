// The dock's buttons are glyphs only, so each one carries its words twice:
// an accessible name (aria-label, kept when hover tips are off) and a hover
// tip (`title={tip(...)}`). Read from the source: every button the dock
// draws, the apps and +.

import { readFileSync } from 'fs'
import { join } from 'path'
import { describe, expect, it } from 'vitest'

const src = readFileSync(join(__dirname, 'DesktopDock.tsx'), 'utf8')
const buttons = src.split('<button').slice(1).map((b) => b.slice(0, b.indexOf('>\n')))

describe('the bar says what it is and what its buttons do', () => {
  it('guard: people read "App Bar", never "dock": in the bar, its menus and the shortcut', () => {
    const hotkey = readFileSync(join(__dirname, '../../../shared/hotkeys.ts'), 'utf8').match(/toggleDesktopDock', label: '([^']+)'/)?.[1]
    const row = readFileSync(join(__dirname, '../Settings/sections/KeybindingsSection.tsx'), 'utf8').match(/toggleDesktopDock: \{ name: '([^']+)'/)?.[1]
    expect([hotkey, row]).toEqual(['Show or Hide the App Bar', 'Show or hide the App Bar'])
    expect(src).toContain('aria-label="App Bar"')
    const words = [...src.matchAll(/(?:label|title|aria-label)[:=]\s*\{?(?:tip\()?['"`]([^'"`]+)['"`]/g)].map((m) => m[1])
    expect(words.length).toBeGreaterThan(3)
    expect(words.filter((w) => /dock/i.test(w))).toEqual([])
  })

  it('guard: every dock button has an accessible name and a hover tip', () => {
    const dock = buttons.filter((b) => b.includes('data-dock-item'))
    expect(dock.length).toBeGreaterThanOrEqual(2)
    for (const b of dock) {
      expect(b).toMatch(/aria-label=/)
      expect(b).toMatch(/title=\{tip\(/)
    }
  })

  it('guard: + names what it does', () => {
    const plus = buttons.find((b) => b.includes('data-dock-plus')) ?? ''
    expect(plus).toContain('aria-label="Open a window"')
    expect(plus).toContain("tip('Open a window')")
  })
})
