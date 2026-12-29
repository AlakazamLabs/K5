// What "Your 2026" says: one sentence per scene, made from the daemon's
// numbers. No sums here: a number that isn't in the answer isn't said.

import { MAX_RING, type LookBackAgent, type LookBackDoc, type SceneId } from './doc'

export interface SceneWords {
  /** The large block number the title reads on from; null: none. */
  number: { value: number; suffix: string } | null
  /** Two numbers of one rank instead, each with its word; then the title. */
  pair?: Array<{ value: number; word: string }>
  title: string
  text: string
  /** Since when it was counted; null where nothing was. */
  since: string | null
  /** What that count leaves out. */
  without?: string
  /** How it was counted, in one sentence, where that isn't plain. */
  how?: string
}

/** At the foot of the first scene and the last, and on the invitation. True
 *  from another computer or a phone too: the server tells nobody else. */
export const LOOK_BACK_PROMISE = 'Only you see this. It stays on your server.'

const SMALL = ['zero', 'one', 'two', 'three', 'four', 'five', 'six', 'seven', 'eight', 'nine', 'ten', 'eleven', 'twelve']
export const formatCount = (n: number): string => Math.round(n).toLocaleString('en-US')
const TEENS = ['thirteen', 'fourteen', 'fifteen', 'sixteen', 'seventeen', 'eighteen', 'nineteen']
const TENS = ['twenty', 'thirty', 'forty', 'fifty', 'sixty', 'seventy', 'eighty', 'ninety']
/** Numbers below a hundred as words, inside a sentence. */
export function inWords(n: number): string {
  if (!Number.isInteger(n) || n < 0 || n > 99) return formatCount(n)
  if (n <= 12) return SMALL[n]
  if (n < 20) return TEENS[n - 13]
  const ten = TENS[Math.floor(n / 10) - 2]
  return n % 10 === 0 ? ten : `${ten}-${SMALL[n % 10]}`
}
const capital = (s: string): string => s.charAt(0).toUpperCase() + s.slice(1)
const plural = (n: number, one: string, many: string): string => (n === 1 ? one : many)
const times = (n: number): string => `${formatCount(n)} ${plural(n, 'time', 'times')}`

/** A day as the daemon gave it, in words; never moved by this computer's
 *  time zone. */
export function dayWords(day: string, weekday = false): string {
  const [y, m, d] = day.split('-').map(Number)
  return new Date(Date.UTC(y, m - 1, d)).toLocaleDateString('en-US', { timeZone: 'UTC', month: 'long', day: 'numeric', ...(weekday ? { weekday: 'long' } : {}) })
}
export function hourWords(hour: number): string {
  if (hour === 0 || hour === 24) return 'midnight'
  if (hour === 12) return 'noon'
  return `${hour % 12} ${hour < 12 ? 'AM' : 'PM'}`
}
function clockWords(time: string): string {
  const [h, m] = time.split(':').map(Number)
  return `${h % 12 === 0 ? 12 : h % 12}:${String(m).padStart(2, '0')} ${h < 12 ? 'AM' : 'PM'}`
}
/** A length of time that `seconds` is within: always rounded up, and never
 *  shorter than a minute. */
export function spanWords(seconds: number): string {
  const up = (unit: number): number => Math.max(1, Math.ceil(seconds / unit))
  const [n, unit] = up(60) !== 60 && up(60) <= 90 ? [up(60), 'minute'] : up(3600) <= 36 ? [up(3600), 'hour'] : [up(86_400), 'day']
  return `${n === 1 ? (unit === 'hour' ? 'an' : 'a') : formatCount(n)} ${plural(n, unit, `${unit}s`)}`
}
const listNames = (names: string[]): string => (names.length < 2 ? (names[0] ?? '') : `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`)

/** An agent's name under its figure. */
export const shownName = (a: LookBackAgent | undefined): string => a?.name ?? 'Former agent'

/** Since when the board's numbers count: the earliest day, and the latest
 *  too when it is more than two weeks after it. */
export function countedSince(days: string[]): string {
  const sorted = [...days].sort()
  const [first, last] = [sorted[0], sorted[sorted.length - 1]]
  if (!first) return ''
  const apart = (Date.parse(last) - Date.parse(first)) / 86_400_000
  return `Counted since ${dayWords(first)}${apart > 14 ? `, some of it only since ${dayWords(last)}` : ''}`
}

// ── The board at the end ────────────────────────────────────────────

/** One number of the year, in the person's own words. */
export interface Fact {
  key: 'you' | 'days' | 'hour' | 'talk' | 'asked' | 'night' | 'shipped' | 'together'
  value: string
  label: string
  since: string
  /** A second number of the same rank on the same tile. */
  also?: { value: string; label: string }
}
/** Every number the board can show; only what the server sent. */
export function yearFacts(doc: LookBackDoc): Fact[] {
  const { you, talk, asked, night, shipped, together } = doc.scenes
  const out: Fact[] = []
  if (together) out.push({ key: 'together', value: formatCount(together.peak), label: plural(together.peak, 'agent at work at once', 'agents at work at once'), since: together.since })
  if (night) out.push({ key: 'night', value: `${night.percent}%`, label: 'of my agents’ work after hours', since: night.since })
  if (you) out.push({ key: 'you', value: formatCount(you.messages), label: plural(you.messages, 'message I wrote', 'messages I wrote'), since: you.since })
  if (asked) out.push({ key: 'asked', value: formatCount(asked.total), label: plural(asked.total, 'question I answered', 'questions I answered'), since: asked.since })
  if (talk) out.push({ key: 'talk', value: formatCount(talk.total), label: plural(talk.total, 'message between my agents', 'messages between my agents'), since: talk.since })
  if (shipped) {
    const { apps, pages, since } = shipped
    const page = { value: formatCount(pages), label: plural(pages, 'site online', 'sites online') }
    if (apps > 0 && pages > 0) out.push({ key: 'shipped', value: formatCount(apps), label: plural(apps, 'App', 'Apps'), since, also: page })
    else out.push({ key: 'shipped', since, ...(apps > 0 ? { value: formatCount(apps), label: plural(apps, 'App online', 'Apps online') } : page) })
  }
  // Days with an answer count, too.
  if (you && you.days !== null && you.days > 1) out.push({ key: 'days', value: formatCount(you.days), label: 'days I wrote or answered', since: you.since })
  return out
}
/** Fewer messages than this have no busiest hour worth telling. */
const HOUR_NEEDS = 20
/** The hour they wrote the most; none when two are equal. */
export function hourOfMost(doc: LookBackDoc): Fact | null {
  const you = doc.scenes.you
  if (!you?.hours || you.messages < HOUR_NEEDS) return null
  const most = Math.max(...you.hours)
  const hour = you.hours.indexOf(most)
  if (most === 0 || you.hours.lastIndexOf(most) !== hour) return null
  return { key: 'hour', value: hourWords(hour).toUpperCase(), label: 'when I write the most', since: you.since }
}

/** A name for the year: the first of these that is true. `by`: the number it
 *  is for, said on the line under it. */
export function yearTitle(doc: LookBackDoc): { title: string; say: string; by: Fact['key'] | null } {
  const { you, talk, asked, night, shipped, together } = doc.scenes
  const by = ((): [string, Fact['key']] | null => {
    if (night && night.percent >= 50) return ['UP LATE', 'night']
    if (together && together.peak >= 5 && together.peak >= doc.agentCount * 0.75) return ['FULL CREW', 'together']
    if (talk && you && talk.total >= 1000 && talk.total >= you.messages * 3) return ['THEY TALK', 'talk']
    if (shipped && shipped.apps >= 5) return ['OPEN DOORS', 'shipped']
    if (asked && asked.total >= 100) return ['ASK ME FIRST', 'asked']
    if (you && you.days !== null && you.days >= 40) return ['HERE AGAIN', 'days']
    return null
  })()
  const fact = by && yearFacts(doc).find((f) => f.key === by[1])
  if (!by || !fact) return { title: 'GOOD COMPANY', say: `${capital(inWords(doc.agentCount))} ${plural(doc.agentCount, 'agent', 'agents')} and me`, by: null }
  return { title: by[0], say: fact.key === 'together' ? `${fact.value} of my agents at work at once` : `${fact.value} ${fact.label}${fact.also ? ` and ${fact.also.value} ${fact.also.label}` : ''}`, by: by[1] }
}
/** Under the picture: are its agents' names on it? Said only where they could be. */
export const namesLine = (on: boolean): string => (on ? 'Names of your agents are on it.' : 'Your agents’ names stay out unless you add them.')

/** The board, for somebody who can't see it. */
export function boardAloud(doc: LookBackDoc, product: string, title: string, say: string): string {
  return `Your ${doc.year} with ${product}, the picture. What your year was: ${title.toLowerCase()}. ${say}.`
}

/** No server kept what a card's answer decided before this day: an approval
 *  from before it is one of the other answers. */
const DECISIONS_KNOWN_SINCE = '2026-11-25'

export function wordsOf(doc: LookBackDoc, id: SceneId, product: string): SceneWords {
  const name = (agent: string): string => doc.agents.find((a) => a.id === agent)?.name ?? 'a former agent'
  const n = (value: number, suffix = ''): SceneWords['number'] => ({ value, suffix })
  const s = doc.scenes
  switch (id) {
    case 'you':
      if (s.you) {
        const top = s.you.top
        return {
          number: n(s.you.messages),
          title: `${plural(s.you.messages, 'message', 'messages')} you wrote to your agents.`,
          // The days with an answer count, too. No one agent on top: nothing is said.
          text: [s.you.days !== null && s.you.days > 1 ? `You wrote or answered on ${formatCount(s.you.days)} different days.` : '', top ? `You wrote to ${name(top.id)} the most: ${times(top.messages)}.` : ''].filter(Boolean).join(' '),
          since: s.you.since,
          without: 'project chats, tickets and what you typed straight into a terminal',
          ...(doc.computer ? { how: 'Including what you wrote at the server’s own computer.' } : {}),
        }
      }
      break
    case 'talk':
      if (s.talk) {
        const b = s.talk.busiest
        // Only where it is true for sure: a full ring, and more agents than it. The
        // ring always has the busiest pair, so it isn't simply the twelve busiest.
        const more = s.talk.ring.length === MAX_RING && doc.agentCount > MAX_RING ? ` You see ${inWords(MAX_RING)} of your ${inWords(doc.agentCount)} agents.` : ''
        return {
          number: n(s.talk.total),
          title: `${plural(s.talk.total, 'message', 'messages')} between your agents.`,
          text: `${b ? `${capital(name(b.a))} and ${name(b.b)} had the most to say to each other.` : 'Good thing they get along.'}${more}`,
          since: s.talk.since,
        }
      }
      break
    case 'asked':
      if (s.asked) {
        const { approved, declined, medianSeconds } = s.asked
        const least = s.asked.since < DECISIONS_KNOWN_SINCE ? 'at least ' : ''
        // Permissions only: a tapped option "Yes" is one of the other answers.
        const said = [approved > 0 ? `approved ${least}${formatCount(approved)}` : '', declined > 0 ? `declined ${least}${formatCount(declined)}` : ''].filter(Boolean).join(' and ')
        return {
          number: n(s.asked.total),
          title: `${plural(s.asked.total, 'question', 'questions')}, answered by you.`,
          text: [said ? `You ${said}.` : '', medianSeconds !== null ? `Half of your answers came within ${spanWords(medianSeconds)}.` : ''].filter(Boolean).join(' '),
          since: s.asked.since,
          ...(s.asked.withoutComputer ? { how: 'Answers given at the server’s own computer aren’t counted.' } : {}),
        }
      }
      break
    case 'night':
      if (s.night) {
        return {
          number: n(s.night.percent, '%'),
          title: 'of your agents’ work happened after hours.',
          text: `Between ${hourWords(s.night.from)} and ${hourWords(s.night.to)}.${s.night.busiest ? ` ${capital(name(s.night.busiest))} did the most of it.` : ''}`,
          since: s.night.since,
          how: `Counted by how often your agents were at work, in ${doc.utc ? 'UTC' : 'your time zone'}.`,
        }
      }
      break
    case 'shipped':
      if (s.shipped) {
        const { apps, pages, releases } = s.shipped
        const both = apps > 0 && pages > 0
        return {
          number: both ? null : n(apps || pages),
          ...(both ? { pair: [{ value: apps, word: plural(apps, 'App', 'Apps') }, { value: pages, word: plural(pages, 'site', 'sites') }] } : {}),
          title: both ? 'went online.' : `${apps > 0 ? plural(apps, 'App', 'Apps') : plural(pages, 'site', 'sites')} went online.`,
          // An App may come from the catalog, and a release belong to an older App.
          text: [
            apps + pages === 1 ? 'It belongs to one of your agents.' : 'They belong to your agents.',
            // Only Apps have releases.
            apps > 0 && releases > 0 ? `${formatCount(releases)} ${both ? 'App ' : ''}${plural(releases, 'release', 'releases')} went live.` : '',
            'Not bad at all.',
          ].filter(Boolean).join(' '),
          since: s.shipped.since,
        }
      }
      break
    case 'together':
      if (s.together) {
        const t = s.together
        // Only when the answer names everybody: then who isn't at work is known.
        const everybody = t.working.length === t.peak && t.working.length + t.resting.length === doc.agentCount
        // "Seems": some tools don't report their work, so nobody can tell.
        const slept = everybody && t.resting.length > 0 && t.resting.length <= 2 ? ` ${capital(listNames(t.resting.map(name)))} ${plural(t.resting.length, 'seems', 'seem')} to have slept through it.` : ''
        return {
          number: n(t.peak),
          title: 'of your agents at work at once.',
          text: `${dayWords(t.day, true)}, ${clockWords(t.time)}.${slept}`,
          since: t.since,
          how: 'At once means within the same five minutes.',
        }
      }
      break
    case 'picture':
      return {
        number: null,
        title: doc.agentCount === 1 ? 'Same again next year?' : 'Same team next year?',
        text: 'This picture is yours. It’s made right here, and it only goes where you save it.',
        since: null,
      }
    case 'open':
      return {
        number: null,
        title: 'This year, you didn’t work alone.',
        text: doc.agentCount === 1 ? 'Meet the agent who worked with you.' : `Meet the ${inWords(doc.agentCount)} agents who worked with you.`,
        since: null,
      }
    case 'whose':
      return {
        number: null,
        title: `${product} can’t tell yet which login is yours.`,
        text: 'This app is signed in as the computer itself, not as you. Say once which login is yours. Then come back to Home and tap Show me.',
        since: null,
      }
    case 'begun':
      break
  }
  return {
    number: null,
    title: `Your story with ${product} has only just begun.`,
    text: 'Work with an agent for a few days, and there will be something to look back on.',
    since: null,
  }
}
