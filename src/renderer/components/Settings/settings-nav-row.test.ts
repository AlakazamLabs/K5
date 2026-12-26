// The cog's nav row (Settings.tsx) and the profile panel's (ProfilePanel.tsx)
// and their lists take their ring, place and padding from settings-nav-row.ts,
// so a ring or highlight fix to one can't miss the other. The ring itself is
// measured in Chromium and WebKit: settings-nav-ring.checks.ts.

import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { describe, expect, it } from 'vitest'
import { NAV_LIST, NAV_ROW_PAD, NAV_ROW_PAD_NESTED, NAV_ROW_PLACE } from './settings-nav-row'

const here = dirname(fileURLToPath(import.meta.url))
const read = (p: string): string => readFileSync(join(here, p), 'utf8')

/** The nav button component's source, from its name to the next function. */
function component(src: string, name: string): string {
  const start = src.indexOf(`function ${name}(`)
  expect(start, name).toBeGreaterThan(-1)
  const end = src.indexOf('\nfunction ', start + 1)
  return src.slice(start, end === -1 ? undefined : end)
}

describe('Settings nav rows share one place in the column', () => {
  it('guard: both nav buttons take the shared place and padding', () => {
    const cog = component(read('Settings.tsx'), 'SettingsNavButton')
    const panel = component(read('ProfilePanel/ProfilePanel.tsx'), 'PanelNavButton')
    expect(cog).toContain('${NAV_ROW_PLACE}')
    expect(cog).toContain('nested ? NAV_ROW_PAD_NESTED : NAV_ROW_PAD')
    expect(panel).toContain('${NAV_ROW_PLACE}')
    expect(panel).toContain('${NAV_ROW_PAD_NESTED}')
    // No row of their own flush with the column's right edge.
    for (const src of [cog, panel]) expect(src).not.toMatch(/\bml-1\.5 w-\[calc\(100%-6px\)\]/)
  })

  it('guard: both lists are the shared list', () => {
    for (const file of ['Settings.tsx', 'ProfilePanel/ProfilePanel.tsx']) {
      const src = read(file)
      expect(src, file).toMatch(/<nav [^>]*className=\{NAV_LIST\}>/)
      expect(src, file).not.toContain('settings-nav-scroll flex-1')
    }
  })

  it('guard: the app’s own ring, drawn inside the row; margins and padding keep labels in line and both sides even', () => {
    const cls = (c: string): string[] => c.split(/\s+/)
    const T = '[html[data-style=terminal]_&]:'
    // k2-focus (2px of the accent as text), drawn 2px inside the row's edge
    // outside Terminal: !important, or the unlayered house rule's 2px out wins.
    expect(cls(NAV_ROW_PLACE)).toEqual(expect.arrayContaining(['k2-focus', 'focus-visible:outline-offset-[-2px]!']))
    // Outside Terminal: 8px left, 2px right + the 6px lane; padding 8 (20 in a
    // group), so labels sit 16px in (28px) and 6px inside the ring.
    expect(cls(NAV_ROW_PLACE)).toEqual(expect.arrayContaining(['ml-2', 'mr-0.5', 'w-[calc(100%-10px)]']))
    expect(cls(NAV_ROW_PAD)).toEqual(['px-2', `${T}px-1.5`])
    expect(cls(NAV_ROW_PAD_NESTED)).toEqual(['pl-5', 'pr-2', `${T}pl-[18px]`, `${T}pr-1.5`])
    // Terminal: its cut ring reaches 1px out, so 10px left, 4px right + the
    // lane; padding 6 (18 in a group): the same label lines.
    expect(cls(NAV_ROW_PLACE)).toEqual(expect.arrayContaining([`${T}ml-2.5`, `${T}mr-1`, `${T}w-[calc(100%-14px)]`]))
    expect(NAV_LIST).toBe('settings-nav-scroll flex-1 py-1 overflow-y-scroll overflow-x-hidden')
  })

  it('guard: the column keeps its 6px bar lane, which the margins count on', () => {
    const css = read('../../globals.css')
    expect(css).toMatch(/\.settings-nav-scroll::-webkit-scrollbar\s*\{\s*width:\s*6px;/)
  })
})
