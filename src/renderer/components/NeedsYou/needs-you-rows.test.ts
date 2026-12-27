// The "Needs you" window's list: the order holds while it is open, new ones
// join at the end, "Answered" stays while selected and only while its server
// still lists the agent for this login, and goes once another is picked.

import { describe, expect, it } from 'vitest'
import type { StalledAgent } from '@/lib/needs-you/stalled-agents'
import { afterPick, firstRows, nextRows, triangleLabel, waitedShort, waitedWords, waitingCount, waitWords } from './needs-you-rows'

const agent = (id: string, rest: Partial<StalledAgent> = {}): StalledAgent => ({
  key: `studio|p-${id}`,
  hostKey: 'studio',
  projectId: `p-${id}`,
  name: id,
  path: `/home/alex/projects/${id}`,
  serverLabel: 'Studio',
  avatar: { color: '#3b82f6', iconUrl: null, address: null },
  homeGroup: null,
  since: null,
  on: null,
  session: null,
  ...rest,
})
const WEBSITE = agent('website'), SUPPORT = agent('support'), DOCS = agent('docs'), ATLAS = agent('atlas')
const yes = (): boolean => true
const no = (): boolean => false
const keys = (rows: { agent: StalledAgent; answered: boolean }[]): string[] => rows.map((r) => `${r.agent.name}${r.answered ? ' (answered)' : ''}`)

describe('the "Needs you" list', () => {
  it('guard: opens in the list\'s order; a new one joins at the end; the order never changes while open', () => {
    let rows = firstRows([WEBSITE, SUPPORT, DOCS])
    rows = nextRows(rows, [ATLAS, DOCS, SUPPORT, WEBSITE], 'studio|p-website', yes)
    expect(keys(rows)).toEqual(['website', 'support', 'docs', 'atlas'])
  })

  it('guard: answered while selected: it stays, "Answered", until another is picked; then it goes', () => {
    let rows = firstRows([WEBSITE, SUPPORT, DOCS])
    rows = nextRows(rows, [SUPPORT, DOCS], 'studio|p-website', yes)
    expect(keys(rows)).toEqual(['website (answered)', 'support', 'docs'])
    expect(waitingCount(rows)).toBe(2)
    rows = afterPick(rows, 'studio|p-support')
    expect(keys(rows)).toEqual(['support', 'docs'])
  })

  it('guard: one that stops waiting while not selected goes at once', () => {
    const rows = nextRows(firstRows([WEBSITE, SUPPORT, DOCS]), [WEBSITE, DOCS], 'studio|p-website', yes)
    expect(keys(rows)).toEqual(['website', 'docs'])
  })

  it('guard: access or login gone (no longer listed for this login): the row goes at once, even selected', () => {
    const rows = nextRows(firstRows([WEBSITE, SUPPORT]), [SUPPORT], 'studio|p-website', no)
    expect(keys(rows)).toEqual(['support'])
  })

  it('guard: waiting again after "Answered": it waits again, in its place', () => {
    let rows = nextRows(firstRows([WEBSITE, SUPPORT]), [SUPPORT], 'studio|p-website', yes)
    rows = nextRows(rows, [WEBSITE, SUPPORT], 'studio|p-website', yes)
    expect(keys(rows)).toEqual(['website', 'support'])
  })

  it('guard: nothing changed: the same array (no re-render)', () => {
    const rows = firstRows([WEBSITE, SUPPORT])
    expect(nextRows(rows, [WEBSITE, SUPPORT], null, yes)).toBe(rows)
  })

  it('guard: the triangle says how many and who, in the list\'s order', () => {
    expect(triangleLabel([WEBSITE, SUPPORT])).toBe('2 agents need you: website, support')
    expect(triangleLabel([WEBSITE])).toBe('1 agent needs you: website')
  })

  it('guard: since when, short and in words; what it waits for, in the app\'s words', () => {
    expect(waitedShort(42 * 60_000)).toBe('42m')
    expect(waitedShort(3 * 3_600_000)).toBe('3h')
    expect(waitedWords(42 * 60_000)).toBe('Waiting for 42 minutes')
    expect(waitedWords(60_000)).toBe('Waiting for 1 minute')
    expect(waitWords('permission')).toBe('Waiting for your permission')
    expect(waitWords('question')).toBe('Waiting for your answer')
    expect(waitWords(null)).toBe('Waiting for you')
  })
})

describe('the questions of a row, from a server that sends no time', () => {
  it('guard: answered, asked again, answered, asked again: the count only grows, never falls back', () => {
    const a = agent('website', { since: null })
    let rows = firstRows([a])
    const seen: number[] = [rows[0].asked ?? 0]
    for (let round = 0; round < 2; round++) {
      rows = nextRows(rows, [], a.key, yes) // answered (stays while selected)
      seen.push(rows[0].asked ?? 0)
      rows = nextRows(rows, [a], a.key, yes) // asked again
      seen.push(rows[0].asked ?? 0)
    }
    expect(seen).toEqual([0, 0, 1, 1, 2])
  })
})
