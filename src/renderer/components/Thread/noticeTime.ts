// When a K2 notice happened, as its row says it without hovering: the clock
// time in the person's own time zone and language ("2:10 PM", the same
// clock a waiting message uses, threadDelivery), with the date when it
// isn't today ("Dec 17, 2:10 PM") and the year when it isn't this one. A
// folded group says its span ("2:10 – 3:45 PM"), or one time when its
// notices fall in the same minute. Hover says the full date and second.
// `locale` is for tests; the app leaves it out (the person's own).

const CLOCK: Intl.DateTimeFormatOptions = { hour: 'numeric', minute: '2-digit' }

const sameDay = (a: Date, b: Date): boolean =>
  a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate()

/** What the label needs beside the clock for `days` read at `now`. */
function optionsFor(days: readonly Date[], now: Date): Intl.DateTimeFormatOptions {
  if (days.every((d) => sameDay(d, now))) return CLOCK
  const day: Intl.DateTimeFormatOptions = { month: 'short', day: 'numeric', ...CLOCK }
  return days.every((d) => d.getFullYear() === now.getFullYear()) ? day : { year: 'numeric', ...day }
}

/** Seconds end here (year 5138): anything above is milliseconds or nonsense,
 *  and past 8.64e12 Intl throws on the Date, which would take the whole
 *  Thread down. */
const MAX_SEC = 1e11

/** A time that can be said: whole or not, in seconds, with a Date behind it. */
const valid = (sec: number | null | undefined): sec is number =>
  typeof sec === 'number' && sec > 0 && sec < MAX_SEC && !Number.isNaN(new Date(sec * 1000).getTime())

/** "2:10 PM", or "Dec 17, 2:10 PM" when it isn't today. '' with no time.
 *  Unix seconds, as `created_at` is. */
export function noticeTime(sec: number | null | undefined, nowSec: number, locale?: string): string {
  if (!valid(sec)) return ''
  const at = new Date(sec * 1000)
  return new Intl.DateTimeFormat(locale, optionsFor([at], new Date(nowSec * 1000))).format(at)
}

/** The earliest and the latest of a group's times (a clock that went back
 *  can post them out of order); none when no member has one. */
export function noticeRange(times: readonly (number | null | undefined)[]): { first?: number; last?: number } {
  const known = times.filter(valid)
  return known.length ? { first: Math.min(...known), last: Math.max(...known) } : {}
}

/** A group's span, first notice to last: "2:10 – 3:45 PM", "2:10 PM" when
 *  both fall in one minute, "Dec 17, 11:50 PM – Dec 18, 1:05 AM" over days. */
export function noticeSpan(firstSec: number | null | undefined, lastSec: number | null | undefined, nowSec: number, locale?: string): string {
  if (!valid(firstSec) || !valid(lastSec)) return noticeTime(valid(firstSec) ? firstSec : lastSec, nowSec, locale)
  const [a, b] = firstSec <= lastSec ? [firstSec, lastSec] : [lastSec, firstSec]
  if (Math.floor(a / 60) === Math.floor(b / 60)) return noticeTime(b, nowSec, locale)
  const from = new Date(a * 1000)
  const to = new Date(b * 1000)
  return new Intl.DateTimeFormat(locale, optionsFor([from, to], new Date(nowSec * 1000))).formatRange(from, to)
}

/** The hover text: the full date, to the second. '' with no time. */
export function noticeTimeFull(sec: number | null | undefined, locale?: string): string {
  if (!valid(sec)) return ''
  return new Date(sec * 1000).toLocaleString(locale, {
    weekday: 'short',
    year: 'numeric',
    month: 'short',
    day: 'numeric',
    hour: 'numeric',
    minute: '2-digit',
    second: '2-digit',
  })
}

/** `<time dateTime>`: the instant, for tools that read it. */
export function noticeInstant(sec: number | null | undefined): string | undefined {
  return valid(sec) ? new Date(sec * 1000).toISOString() : undefined
}
