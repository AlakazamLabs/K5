// When a notice happened, as its row says it: always a clock time, the date
// when it isn't today, the span of a folded group, in the person's own zone.
import { afterEach, describe, expect, it } from 'vitest'
import { noticeInstant, noticeRange, noticeSpan, noticeTime, noticeTimeFull } from './noticeTime'

const US = 'en-US'
const at = (y: number, mo: number, d: number, h: number, mi: number, s = 0): number => new Date(y, mo - 1, d, h, mi, s).getTime() / 1000
/** Intl's thin and no-break spaces as plain ones. */
const plain = (s: string): string => s.replace(/[\u2009\u202f\u00a0]/g, ' ')
const NOW = at(2026, 12, 18, 16, 0)

describe('one notice', () => {
  it('today: the clock, never "… ago"', () => {
    expect(plain(noticeTime(at(2026, 12, 18, 14, 10), NOW, US))).toBe('2:10 PM')
    expect(plain(noticeTime(NOW - 5, NOW, US))).toBe('3:59 PM')
  })
  it('not today: the date too, also a few minutes past midnight', () => {
    expect(plain(noticeTime(at(2026, 12, 17, 14, 10), NOW, US))).toBe('Dec 17, 2:10 PM')
    expect(plain(noticeTime(at(2026, 12, 17, 23, 58), at(2026, 12, 18, 0, 3), US))).toBe('Dec 17, 11:58 PM')
  })
  it('another year: the year too', () => {
    expect(plain(noticeTime(at(2025, 12, 18, 14, 10), NOW, US))).toBe('Dec 18, 2025, 2:10 PM')
  })
  it('the person’s own clock: 24 hours where that is the custom', () => {
    expect(plain(noticeTime(at(2026, 12, 18, 14, 10), NOW, 'en-GB'))).toBe('14:10')
  })
  it('no time known: nothing, never "Invalid Date"', () => {
    for (const bad of [undefined, null, 0, NaN]) {
      expect(noticeTime(bad, NOW, US)).toBe('')
      expect(noticeTimeFull(bad, US)).toBe('')
      expect(noticeInstant(bad)).toBeUndefined()
    }
  })
  it('milliseconds or nonsense: nothing, and never a throw', () => {
    for (const bad of [1e13, Number.MAX_SAFE_INTEGER, NOW * 1000, 8.64e12 + 1, 1e11, Infinity, -5]) {
      expect(noticeTime(bad, NOW, US), String(bad)).toBe('')
      expect(noticeTimeFull(bad, US), String(bad)).toBe('')
      expect(noticeInstant(bad), String(bad)).toBeUndefined()
      expect(noticeSpan(bad, bad, NOW, US), String(bad)).toBe('')
      expect(noticeRange([bad]), String(bad)).toEqual({})
    }
  })
  it('hover: the full date and the second', () => {
    expect(plain(noticeTimeFull(at(2026, 12, 18, 14, 10, 7), US))).toBe('Fri, Dec 18, 2026, 2:10:07 PM')
  })
})

describe('a folded group', () => {
  const span = (a: number | undefined, b: number | undefined): string => plain(noticeSpan(a, b, NOW, US))
  it('its span, AM and PM said once when they are the same', () => {
    expect(span(at(2026, 12, 18, 14, 10), at(2026, 12, 18, 15, 45))).toBe('2:10 – 3:45 PM')
    expect(span(at(2026, 12, 18, 11, 10), at(2026, 12, 18, 15, 45))).toBe('11:10 AM – 3:45 PM')
  })
  it('one time when they fall in the same minute', () => {
    expect(span(at(2026, 12, 18, 14, 10, 2), at(2026, 12, 18, 14, 10, 58))).toBe('2:10 PM')
  })
  it('the date when it isn’t today, both dates over midnight', () => {
    expect(span(at(2026, 12, 17, 14, 10), at(2026, 12, 17, 15, 45))).toBe('Dec 17, 2:10 – 3:45 PM')
    expect(span(at(2026, 12, 17, 23, 50), at(2026, 12, 18, 1, 5))).toBe('Dec 17, 11:50 PM – Dec 18, 1:05 AM')
  })
  it('runs earliest to latest whatever order they came in; members with no time are left out', () => {
    const r = noticeRange([at(2026, 12, 18, 15, 45), undefined, at(2026, 12, 18, 14, 10), at(2026, 12, 18, 15, 0)])
    expect(span(r.first, r.last)).toBe('2:10 – 3:45 PM')
    expect(noticeRange([undefined, null])).toEqual({})
    expect(span(undefined, undefined)).toBe('')
  })
})

describe('the person’s own time zone', () => {
  const was = process.env.TZ
  afterEach(() => {
    if (was === undefined) delete process.env.TZ
    else process.env.TZ = was
  })
  it('one instant reads in each person’s clock, and "today" is theirs', () => {
    const sec = Date.UTC(2026, 11, 18, 3, 30) / 1000
    const now = Date.UTC(2026, 11, 18, 12, 0) / 1000
    process.env.TZ = 'Europe/Berlin'
    expect(plain(noticeTime(sec, now, US))).toBe('4:30 AM')
    process.env.TZ = 'America/Denver'
    expect(plain(noticeTime(sec, now, US))).toBe('Dec 17, 8:30 PM')
  })
})
