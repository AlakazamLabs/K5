// @vitest-environment jsdom
import { describe, expect, it } from 'vitest'
import { flightPlan, laneBeside, pictureOwner, shareToReach } from './picture-flight'

describe('the tiles folding into the rail', () => {
  const slow = { duration: 300, easing: 'linear' }

  it('guard: folding: the words are gone before a picture leaves, up and down before across', () => {
    const p = flightPlan({ folding: true, words: true, share: 1, slow, fast: 100 })
    expect(p.wordsOut).toEqual({ delay: 0, duration: 100 })
    expect(p.upDown.delay).toBe(100)
    expect(p.across.delay).toBeGreaterThan(p.upDown.delay)
    expect(p.across.delay + p.across.duration).toBeCloseTo(400)
    expect(p.upDown.delay + p.upDown.duration).toBeLessThan(400)
    expect(p.wordsIn.delay).toBeGreaterThan(390)
    expect(p.total).toBeCloseTo(p.wordsIn.delay + 100)
  })

  it('guard: growing back is the same way back: across first, then up and down, the words last; nothing waits', () => {
    const p = flightPlan({ folding: false, words: false, share: 1, slow, fast: 100 })
    expect(p.across.delay).toBe(0)
    expect(p.upDown.delay).toBeGreaterThan(0)
    expect(p.upDown.delay + p.upDown.duration).toBeCloseTo(300)
    expect(p.wordsIn.delay).toBeGreaterThan(290)
  })

  it('guard: turned round: no wait when no word is showing yet, and a shorter way takes less time', () => {
    const p = flightPlan({ folding: true, words: false, share: 0.6, slow, fast: 100 })
    expect(p.upDown.delay).toBe(0)
    expect(p.across.delay + p.across.duration).toBeCloseTo(180)
    expect(flightPlan({ folding: true, words: false, share: 0.01, slow, fast: 100 }).across.duration).toBeGreaterThan(90)
  })

  it('guard: one goes round: the others wait for it to step aside as they fold, and it steps back before the words as they grow back', () => {
    const fold = flightPlan({ folding: true, words: true, share: 1, slow, fast: 100, round: true })
    expect(fold.aside).toEqual({ delay: 100, duration: 100 })
    expect(fold.upDown.delay).toBe(200)
    const grow = flightPlan({ folding: false, words: false, share: 1, slow, fast: 100, round: true })
    expect(grow.aside.delay).toBeCloseTo(grow.upDown.delay + grow.upDown.duration)
    expect(grow.wordsIn.delay).toBeGreaterThan(grow.aside.delay + 90)
  })

  it('guard: the lane is beside the column of those it would go through; nobody in the way, or no room: none', () => {
    const box = (left: number, top: number, width = 32) => ({ left, top, width, height: width })
    const me = { from: box(14, 200), to: box(14, 300) }
    const up = { from: box(14, 250), to: box(16, 100, 46) }
    const beside = { from: box(14, 280), to: box(110, 100, 46) }
    expect(laneBeside(me, [up, beside], false)).toBe((62 + 110) / 2)
    expect(laneBeside(me, [beside], false)).toBeNull()
    expect(laneBeside(me, [up, { ...beside, to: box(80, 100, 46) }], false)).toBeNull()
    // Folding, they go up and down where they were.
    const back = (w: typeof me) => ({ from: w.to, to: w.from })
    expect(laneBeside(back(me), [back(up), back(beside)], true)).toBe((62 + 110) / 2)
  })

  it('guard: "nearly there" follows the easing: the whole time when linear, well before it with an ease out', () => {
    expect(shareToReach('linear', 0.98)).toBe(0.98)
    const out = shareToReach('cubic-bezier(0.22, 1, 0.36, 1)', 0.98)
    expect(out).toBeGreaterThan(0.5)
    expect(out).toBeLessThan(0.75)
  })

  it('guard: a picture is known by its agent in both forms (a Home row by its address, else the workspace)', () => {
    document.body.innerHTML = '<div data-home-row="a::h"><i id="x"></i></div><div data-project-id="p1"><i id="y"></i></div><i id="z"></i>'
    expect(pictureOwner(document.getElementById('x'))).toBe('a::h')
    expect(pictureOwner(document.getElementById('y'))).toBe('p1')
    expect(pictureOwner(document.getElementById('z'))).toBeNull()
    expect(pictureOwner(null)).toBeNull()
  })
})
