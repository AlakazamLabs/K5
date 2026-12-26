// @vitest-environment jsdom
//
// One count tag: every quiet count drawn as a tag is <CountTag>, so its look
// changes in one place.
//   - No other component draws a number in its own filled or edged box, but
//     the few listed here, each with why.
//   - The tag: theme tokens only, one height, one line. (Its contrast:
//     Home/groups/group-name-header-look.test.ts.)

import { afterEach, describe, expect, it } from 'vitest'
import { readFileSync, readdirSync } from 'node:fs'
import { dirname, join, relative } from 'node:path'
import { fileURLToPath } from 'node:url'
import { cleanup, render } from '@testing-library/react'
import { CountTag, COUNT_TAG_CLASS } from './CountTag'

const components = join(dirname(fileURLToPath(import.meta.url)), '..')
const styles = join(components, '..', '..', '..', 'styles')

/** Numbers in a box of their own that are not a quiet count. */
const ALLOWED: Record<string, string> = {
  'common/UnreadBadge.tsx': 'unread: its colour is the message',
  'Projects/ProjectBar.tsx': 'unread: its colour is the message',
  'Projects/AddedProjectView.tsx': 'unread: its colour is the message',
  'SetupChecklist/SetupChecklist.tsx': 'steps left, in the accent on its button',
  'DesktopMode/DesktopDock.tsx': 'the dock icon\'s badge',
  'K5First/K5FirstScreen.tsx': 'a step\'s number, not a count',
  'LiveView/scene/FollowChrome.tsx': 'the rest of a row of people',
  'LiveView/shell/AvatarStack.tsx': 'the rest of a row of people',
  'Presence/PresenceChip.tsx': 'the rest of a row of people',
  'Sidebar/NavProjectTags.tsx': 'the rest of a row of tags, drawn as a tag',
}

const COUNTED = /(count|length|total|\bn\b|more|unread)/i
const BOX = /\bbg-(?!transparent)|\brounded|\bborder(?=[\s"\'`]|$)/
const NUMBER = /<(span|div|b|em|small|sup)\b((?:[^<>]|=>|\{[^{}]*\})*?)>\s*((?:\+)?\{[^{}<>]{1,90}\})\s*<\/\1>/g

/** Each number a source draws in a box of its own. */
function handDrawn(source: string): string[] {
  return Array.from(source.matchAll(NUMBER))
    .filter(([, , attrs, kid]) => COUNTED.test(kid) && BOX.test(attrs) && /\bpx-|\btabular-nums|\bw-|min-w-|chamfer/.test(attrs))
    .map((m) => m[0].replace(/\s+/g, ' ').slice(0, 160))
}

const sources = (readdirSync(components, { recursive: true }) as string[])
  .filter((f) => f.endsWith('.tsx') && !f.includes('.test.') && !f.startsWith('Zen/'))
  .map((f) => [relative(components, join(components, f)), readFileSync(join(components, f), 'utf8')] as const)

afterEach(cleanup)

describe('one count tag', () => {
  it('guard: no component draws a count tag of its own', () => {
    expect(sources.length).toBeGreaterThan(200)
    const own = sources.filter(([f]) => !(f in ALLOWED)).flatMap(([f, s]) => handDrawn(s).map((h) => `${f}: ${h}`))
    expect(own, 'draw it with <CountTag> (components/ui/CountTag.tsx)').toEqual([])
  })

  it('guard: it finds the ones that were drawn by hand', () => {
    for (const was of [
      '<span className="text-[9px] tabular-nums font-medium px-1 py-0.5 bg-[var(--color-wash-1)]">\n  {list.length}\n</span>',
      '<span\n  className="text-[10px] px-1.5 bg-white/[0.06] font-mono"\n  data-x=""\n>\n  {count}\n</span>',
      '<span className="type-badge px-1.5 rounded-[var(--radius-pill)]">{counts[s.value]}</span>',
    ]) expect(handDrawn(was), was).toHaveLength(1)
    // A plain number is not a tag.
    expect(handDrawn('<span className="type-badge tabular-nums">{rows.length}</span>')).toEqual([])
  })

  it('guard: on a picked segment (the accent) it takes the segment\'s own ink, with no wash', () => {
    const css = readFileSync(join(components, '..', 'globals.css'), 'utf8')
    expect(css).toMatch(/\.k2-segment\[aria-checked="true"\] \[data-count-tag\][^{]*\{ color: inherit; background: transparent; \}/)
  })

  it('guard: its look is the theme\'s: tokens only, one height, one line, cut in Terminal', () => {
    const c = COUNT_TAG_CLASS.split(/\s+/)
    for (const want of ['h-[18px]', 'whitespace-nowrap', 'flex-shrink-0', 'tabular-nums', 'rounded-[var(--radius-pill)]', 'bg-[var(--color-wash-2)]', 'text-[var(--color-text-secondary)]']) expect(c).toContain(want)
    expect(COUNT_TAG_CLASS).not.toMatch(/#[0-9a-f]{3,8}\b|white\/|black\/|rgb/i)
    const tag = render(<CountTag count={3} label="3 agents" data-testid="t" />).getByTestId('t')
    expect([tag.textContent, tag.getAttribute('aria-label'), tag.getAttribute('data-k2-chamfer'), tag.hasAttribute('data-count-tag')]).toEqual(['3', '3 agents', 'chip', true])
    // No style sheet gives one place's tag a look of its own.
    for (const f of ['glass', 'terminal']) expect(readFileSync(join(styles, f, 'overrides.css'), 'utf8')).not.toMatch(/data-(count-tag|picker-count|nav-count-tag)/)
  })
})
