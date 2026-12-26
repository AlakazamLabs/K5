// Who joins the pinned agents in the slim rail, and when they go
// (joined-agents.ts). On real boxes: pictures-rail.chromium.wktest.ts.

import { describe, expect, it } from 'vitest'
import { NOBODY_JOINED, nextJoined, withoutLeaving, type Joined } from './joined-agents'

const LIST = ['a', 'b', 'c', 'd']
const step = (was: Joined, needs: string[], busy = false, may = LIST, open: string | null = null): Joined => nextJoined(was, { may, needs: new Set(needs), busy, open })

describe('agents that join while they need you', () => {
  it("guard: in the list's order, together or one after the other", () => {
    const two = step(NOBODY_JOINED, ['c', 'a'])
    expect(two).toEqual({ ids: ['a', 'c'], leaving: [] })
    expect(step(two, ['a', 'b', 'c']).ids).toEqual(['a', 'b', 'c'])
  })

  it('guard: under the pointer or the keyboard nobody leaves and nobody comes; after it, both', () => {
    const two = step(NOBODY_JOINED, ['b', 'd'])
    const held = step(two, ['d', 'a'], true)
    expect(held).toEqual({ ids: ['b', 'd'], leaving: [] })
    expect(step(held, ['d', 'a'])).toEqual({ ids: ['a', 'b', 'd'], leaving: ['b'] })
  })

  it('guard: answered, it fades and then goes; needing you again, or the pointer back, before that: it stays', () => {
    const one = step(NOBODY_JOINED, ['b'])
    const going = step(one, [])
    expect(going).toEqual({ ids: ['b'], leaving: ['b'] })
    expect(withoutLeaving(going)).toEqual(NOBODY_JOINED)
    for (const back of [step(going, ['b']), step(going, [], true)]) {
      expect(back).toEqual({ ids: ['b'], leaving: [] })
      expect(withoutLeaving(back)).toBe(back)
    }
  })

  it('guard: pinned, retired or removed: out at once, even under the pointer', () => {
    const two = step(NOBODY_JOINED, ['a', 'b'])
    expect(step(two, ['a', 'b'], true, ['b', 'c', 'd'])).toEqual({ ids: ['b'], leaving: [] })
  })

  it('guard: the open agent stays, answered, nobody using the sidebar; it goes once another is open', () => {
    const two = step(NOBODY_JOINED, ['b', 'd'])
    const answered = step(two, [], false, LIST, 'b')
    expect(answered).toEqual({ ids: ['b', 'd'], leaving: ['d'] })
    const alone = withoutLeaving(answered)
    expect(alone).toEqual({ ids: ['b'], leaving: [] })
    expect(step(alone, [], false, LIST, 'b')).toBe(alone)
    expect(step(alone, [], false, LIST, 'c')).toEqual({ ids: ['b'], leaving: ['b'] })
  })

  it('guard: being open brings nobody in: not one that never asked, nor, after a reload, one that no longer does', () => {
    expect(step(NOBODY_JOINED, [], false, LIST, 'b')).toEqual(NOBODY_JOINED)
    expect(step(NOBODY_JOINED, ['b'], false, LIST, 'b').ids).toEqual(['b'])
  })

  it('guard: the open one retired, removed or pinned meanwhile: gone at once', () => {
    expect(step(step(NOBODY_JOINED, ['b']), [], false, ['a', 'c', 'd'], 'b')).toEqual(NOBODY_JOINED)
  })

  it('guard: nothing changed is the same answer (nothing is drawn again)', () => {
    const one = step(NOBODY_JOINED, ['b'])
    expect(step(one, ['b'])).toBe(one)
    expect(step(one, ['b'], true)).toBe(one)
  })
})
