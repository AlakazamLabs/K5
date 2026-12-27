// The third-party names the app searches by stand in NOTICE.md's
// Trademarks section: each product word a file kind on the menu carries,
// and each agent maker. One way only: a kind that leaves the list drops
// its word from this demand, and the paragraph may keep naming it.

import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'
import { AGENT_MAKERS } from '@/components/PlusMenu/plus-menu-model'
import { productNamesOf } from './doc-kinds'

const NOTICE = readFileSync(resolve(__dirname, '../../../NOTICE.md'), 'utf8')

/** The "## Trademarks" section, up to the next heading. */
function trademarksSection(text: string): string {
  const start = text.indexOf('\n## Trademarks\n')
  if (start < 0) return ''
  const rest = text.slice(start + '\n## Trademarks\n'.length)
  const end = rest.search(/\n## /)
  return end < 0 ? rest : rest.slice(0, end)
}

/** Lower case, letters and digits only: "Power Point" and "PowerPoint" are one word. */
const squash = (s: string): string => s.toLowerCase().replace(/[^a-z0-9]/g, '')

describe('NOTICE.md names the third-party names the app searches by', () => {
  const section = squash(trademarksSection(NOTICE))

  it('guard: the Trademarks section is there', () => {
    expect(section.length).toBeGreaterThan(0)
  })

  it('guard: every product word of a file kind on the menu', () => {
    const words = productNamesOf()
    expect(words.length).toBeGreaterThan(0)
    for (const word of words) expect(section, word).toContain(squash(word))
  })

  it('guard: every agent maker', () => {
    const makers = [...new Set(Object.values(AGENT_MAKERS))]
    expect(makers.length).toBeGreaterThan(0)
    for (const maker of makers) expect(section, maker).toContain(squash(maker))
  })
})
