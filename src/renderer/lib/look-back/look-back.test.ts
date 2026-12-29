// "Your 2026", the parts without a window: which scenes play, what they say,
// and who fits into the picture.

import { describe, expect, it } from 'vitest'
import { EMPTY_SAMPLE, LOGIN_UNKNOWN_SAMPLE, lookBackSample } from '@/test-utils/look-back-sample'
import { deeper, toneOfPixels } from './brand-tone'
import { MAX_RING, STORY_SCENES, deckOf, parseLookBack, type LookBackDoc } from './doc'
import { cardsOf, legendOf, pileOf, tiers } from './scenes'
import { countedSince, inWords, spanWords, wordsOf } from './words'

const read = (raw: unknown): LookBackDoc => {
  const doc = parseLookBack(raw)
  if (!doc) throw new Error('the sample was not read')
  return doc
}
const withScene = (id: string, scene: unknown): Record<string, unknown> => {
  const raw = lookBackSample()
  return { ...raw, scenes: { ...(raw.scenes as object), [id]: scene } }
}

describe('which scenes play', () => {
  it('plays every scene of a full year, between the opening and the picture', () => {
    expect(deckOf(read(lookBackSample()))).toEqual(['open', ...STORY_SCENES, 'picture'])
  })

  for (const id of STORY_SCENES) {
    for (const state of ['thin', 'none', 'withheld']) {
      it(`leaves out ${id} when it is ${state}, and only that`, () => {
        expect(deckOf(read(withScene(id, { state })))).toEqual(['open', ...STORY_SCENES.filter((s) => s !== id), 'picture'])
      })
    }
    it(`leaves out ${id} when a number is missing, never drawing a zero`, () => {
      expect(deckOf(read(withScene(id, { state: 'ok', since: '2026-10-12' })))).not.toContain(id)
    })
  }

  it('leaves out what a Member may not see', () => {
    const deck = deckOf(read(lookBackSample({ member: true })))
    expect(deck).not.toContain('night')
    expect(deck).not.toContain('together')
    expect(deck).not.toContain('talk')
    expect(deck).toContain('you')
  })

  it('shows one friendly scene to somebody who has only just begun', () => {
    const doc = read(EMPTY_SAMPLE)
    expect(deckOf(doc)).toEqual(['begun'])
    expect(wordsOf(doc, 'begun', 'Acme').title).toBe('Your story with Acme has only just begun.')
  })

  it('asks whose login this is instead of calling a year of work a beginning', () => {
    const doc = read(LOGIN_UNKNOWN_SAMPLE)
    expect(deckOf(doc)).toEqual(['whose'])
    expect(wordsOf(doc, 'whose', 'Acme').title).toBe('Acme can’t tell yet which login is yours.')
  })

  it('names a busiest pair only from the ring, so nothing is drawn that has no place', () => {
    const raw = lookBackSample({ agents: 30 })
    const scenes = raw.scenes as Record<string, Record<string, unknown>>
    const doc = read({ ...raw, scenes: { ...scenes, talk: { ...scenes.talk, busiest: { a: 'p1', b: 'p25', count: 9 } } } })
    expect(doc.scenes.talk?.ring).not.toContain('p25')
    expect(doc.scenes.talk?.busiest).toBeNull()
  })

  it('draws a name without signs that hide or turn it, and never an endless one', () => {
    const raw = lookBackSample({ agents: 3 })
    const agents = [{ id: 'p1', name: 'Front\u202e Desk\n\u0007x' }, { id: 'p2', name: 'y'.repeat(5000) }, { id: 'p3', name: '\u200b' }]
    const names = read({ ...raw, agents }).agents.map((a) => a.name)
    expect(names[0]).toBe('Front Desk x')
    expect(names[1]).toHaveLength(80)
    expect(names[2]).toBeNull()
  })

  it('does not read an answer it does not know', () => {
    expect(parseLookBack({ ...lookBackSample(), schema: 2 })).toBeNull()
    expect(parseLookBack(null)).toBeNull()
  })
})

describe('what it says', () => {
  const doc = read(lookBackSample())
  const say = (id: Parameters<typeof wordsOf>[1], d = doc): string => {
    const w = wordsOf(d, id, 'Acme')
    return `${w.number ? `${w.number.value}${w.number.suffix} ` : ''}${w.title} ${w.text}`
  }

  it('talks about you and your agents, in one sentence per number', () => {
    expect(say('you')).toBe('3110 messages you wrote to your agents. You wrote or answered on 64 different days. You wrote to Front Desk the most: 940 times.')
    expect(say('asked')).toBe('312 questions, answered by you. You approved at least 180 and declined at least 41. Half of your answers came within 9 minutes.')
    expect(say('night')).toBe('42% of your agents’ work happened after hours. Between 6 PM and 8 AM. Night Watch did the most of it.')
    expect(wordsOf(doc, 'night', 'Acme').how).toBe('Counted by how often your agents were at work, in your time zone.')
    expect(say('together')).toBe('11 of your agents at work at once. Wednesday, November 18, 2:40 PM. Archive seems to have slept through it.')
    // A server that counts no sites: as it always was.
    expect(say('shipped')).toBe('9 Apps went online. They belong to your agents. 214 releases went live. Not bad at all.')
  })

  it('says how many more there are than the ring shows', () => {
    const many = read(lookBackSample({ agents: 60 }))
    expect(many.scenes.talk?.ring).toHaveLength(MAX_RING)
    expect(say('talk', many)).toContain('You see twelve of your sixty agents.')
    expect(say('talk')).not.toContain('busiest of your')
  })

  it('tells Apps and sites apart, each with its number, and leaves out the one that is none', () => {
    const shipped = (apps: number, pages: number, releases = 214): ReturnType<typeof wordsOf> => wordsOf(read(withScene('shipped', { state: 'ok', since: '2026-10-11', apps, releases, pages })), 'shipped', 'Acme')
    expect(shipped(3, 5)).toMatchObject({ number: null, pair: [{ value: 3, word: 'Apps' }, { value: 5, word: 'sites' }], title: 'went online.', text: 'They belong to your agents. 214 App releases went live. Not bad at all.' })
    expect(shipped(1, 1, 1)).toMatchObject({ pair: [{ value: 1, word: 'App' }, { value: 1, word: 'site' }], text: 'They belong to your agents. 1 App release went live. Not bad at all.' })
    expect(shipped(9, 0)).toEqual(wordsOf(read(lookBackSample()), 'shipped', 'Acme'))
    expect(shipped(9, 0).pair).toBeUndefined()
    // Only sites: no word of releases, which are an App's.
    expect(shipped(0, 5)).toMatchObject({ number: { value: 5 }, title: 'sites went online.', text: 'They belong to your agents. Not bad at all.' })
    expect(shipped(0, 1)).toMatchObject({ number: { value: 1 }, title: 'site went online.', text: 'It belongs to one of your agents. Not bad at all.' })
    expect(read(withScene('shipped', { state: 'ok', since: '2026-10-11', apps: 0, releases: 4, pages: 0 })).scenes.shipped).toBeUndefined()
  })
  it('names an agent out of reach without its name', () => {
    const raw = lookBackSample()
    const agents = (raw.agents as Array<Record<string, unknown>>).map((a, i) => (i === 0 ? { ...a, name: null, retired: true } : a))
    expect(say('talk', read({ ...raw, agents }))).toContain('A former agent and Books')
  })

  it('says what the count of your messages leaves out', () => {
    expect(wordsOf(doc, 'you', 'Acme').without).toBe('project chats, tickets and what you typed straight into a terminal')
    expect(wordsOf(doc, 'you', 'Acme').how).toBeUndefined()
    expect(wordsOf(read({ ...lookBackSample(), computer: true }), 'you', 'Acme').how).toBe('Including what you wrote at the server’s own computer.')
  })

  it('says how long answers took, always rounded up', () => {
    const said = [0, 60, 61, 9 * 60 + 20, 59 * 60 + 1, 3600, 3601, 90 * 60, 90 * 60 + 1, 23 * 3600 + 60, 36 * 3600, 36 * 3600 + 1, 48 * 3600 + 1]
    expect(said.map(spanWords)).toEqual(['a minute', 'a minute', '2 minutes', '10 minutes', 'an hour', 'an hour', '61 minutes', '90 minutes', '2 hours', '24 hours', '36 hours', '2 days', '3 days'])
  })

  it('splits the answers only when a permission is among them', () => {
    expect(legendOf({ approved: 180, declined: 41, answered: 91 }, false).map(([, w]) => w)).toEqual(['180 approved', '41 declined', '91 other answers'])
    expect(legendOf({ approved: 0, declined: 2, answered: 1 }, false).map(([, w]) => w)).toEqual(['2 declined', '1 other answer'])
    expect(legendOf({ approved: 3, declined: 0, answered: 1200 }, true).map(([, w]) => w)).toEqual(['3 approved', '1,200 other'])
    expect(legendOf({ approved: 0, declined: 0, answered: 8 }, false)).toEqual([])
    const tapped = read(withScene('asked', { state: 'ok', since: '2026-12-29', total: 8, approved: 0, declined: 0, answered: 8, medianSeconds: 0, agents: [] }))
    expect(wordsOf(tapped, 'asked', 'Acme').text).toBe('Half of your answers came within a minute.')
  })

  it('says nothing where no one agent or pair is on top', () => {
    const raw = lookBackSample()
    const scenes = raw.scenes as Record<string, Record<string, unknown>>
    const tie = (id: string, field: string): LookBackDoc => read(withScene(id, { ...scenes[id], [field]: null }))
    expect(wordsOf(tie('you', 'top'), 'you', 'Acme').text).toBe('You wrote or answered on 64 different days.')
    expect(wordsOf(tie('talk', 'busiest'), 'talk', 'Acme').text).toBe('Good thing they get along.')
  })

  it('says "at least" only while approvals from before they were told apart may be missing', () => {
    const asked = (since: string): string => wordsOf(read(withScene('asked', { state: 'ok', since, total: 9, approved: 6, declined: 1, answered: 2, medianSeconds: 61, agents: [] })), 'asked', 'Acme').text
    expect(asked('2026-11-24')).toBe('You approved at least 6 and declined at least 1. Half of your answers came within 2 minutes.')
    expect(asked('2026-11-25')).toBe('You approved 6 and declined 1. Half of your answers came within 2 minutes.')
  })

  it('names the clock it was counted by', () => {
    expect(wordsOf(read({ ...lookBackSample(), tz: 'UTC' }), 'night', 'Acme').how).toBe('Counted by how often your agents were at work, in UTC.')
  })

  it('counts agents in words', () => {
    expect(say('open', read(lookBackSample({ agents: 60 })))).toContain('Meet the sixty agents')
    expect(say('open', read(lookBackSample({ agents: 1 })))).toContain('Meet the agent who worked with you.')
    // More than are drawn: the true number is said.
    expect(say('open', read({ ...lookBackSample({ agents: 60 }), agentCount: 73 }))).toContain('Meet the seventy-three agents')
    expect([13, 20, 59, 99, 100].map(inWords)).toEqual(['thirteen', 'twenty', 'fifty-nine', 'ninety-nine', '100'])
  })
})

describe('room for everybody', () => {
  for (const n of [1, 3, 12, 30, 60]) {
    it(`piles up ${n} without a gap`, () => {
      const pile = pileOf(n)
      expect(pile.spots).toHaveLength(n)
      expect(pile.spots.filter(([, row]) => row === 0).length).toBe(pile.wide > n ? n : pile.wide)
      for (const [x, row] of pile.spots) {
        if (row === 0) continue
        const below = pile.spots.filter(([bx, br]) => br === row - 1 && Math.abs(bx - x) === 0.5)
        expect(below, `${x} in row ${row} stands on two`).toHaveLength(2)
      }
    })
  }
  it('stands a crowd in rows, and one card for several questions when there are many', () => {
    expect(tiers(15, 6, 5.3).per).toBeLessThan(15)
    expect(cardsOf(312)).toEqual({ cards: 312, each: 1 })
    expect(cardsOf(4200)).toEqual({ cards: 420, each: 10 })
  })
})

describe('the brand’s colours', () => {
  it('reads top and bottom from the logo and leaves paper and ink out', () => {
    const width = 20
    const px: number[] = []
    for (let y = 0; y < 20; y++) for (let x = 0; x < width; x++) px.push(...(x < 5 ? [250, 247, 240, 255] : y < 10 ? [200, 20, 40, 255] : [20, 60, 200, 255]))
    expect(toneOfPixels(px, width)).toEqual({ top: '#c81428', bottom: '#143cc8' })
    expect(deeper('#c81428', 0.5)).toBe('#640a14')
  })
  it('falls back to plain colours for a logo without any', () => {
    expect(toneOfPixels(new Array(400).fill(255), 10).top).toMatch(/^#/)
  })
})
