// "Your 2026": the daemon's answer (`GET /cli/look-back`), read strictly.
//
// The daemon works out every number; this only checks the shape. A scene whose
// state isn't `ok`, or that misses a number, is left out: a gap is never
// drawn as a zero. Agents named by a scene but missing from the list are
// dropped from it.

import { figuresOf } from './blocks'

export interface LookBackAgent {
  id: string
  /** Its figure, the same in every scene: from its own id, so most keep theirs
   *  from one visit to the next, and no two look alike. */
  figure: number
  /** Null: an agent this person can't open any more. */
  name: string | null
  retired: boolean
}

export interface AgentLink {
  a: string
  b: string
  count: number
}

export interface YouScene {
  since: string
  messages: number
  /** Days on which they wrote; null from a server that doesn't say. */
  days: number | null
  /** Their messages by hour of the day; null from a server that doesn't say. */
  hours: number[] | null
  top: { id: string; messages: number } | null
}
export interface TalkScene {
  since: string
  total: number
  ring: string[]
  more: number
  links: AgentLink[]
  busiest: AgentLink | null
}
export interface AskedScene {
  since: string
  total: number
  approved: number
  declined: number
  answered: number
  medianSeconds: number | null
  /** Answers given at the server's own computer are not in it. */
  withoutComputer: boolean
  /** The agents that asked; null from a server that doesn't say. */
  from: string[] | null
}
export interface NightScene {
  since: string
  percent: number
  from: number
  to: number
  hours: number[]
  busiest: string | null
}
export interface ShippedScene {
  since: string
  /** Their Apps that are online. */
  apps: number
  releases: number
  /** What they published with `k5 publish` and is online; an App isn't among
   *  them. 0 also from a server that doesn't count them. */
  pages: number
}
export interface TogetherScene {
  since: string
  peak: number
  day: string
  time: string
  working: string[]
  resting: string[]
}

export interface LookBackScenes {
  you?: YouScene
  talk?: TalkScene
  asked?: AskedScene
  night?: NightScene
  shipped?: ShippedScene
  together?: TogetherScene
}

export interface LookBackDoc {
  year: number
  agentCount: number
  agents: LookBackAgent[]
  scenes: LookBackScenes
  /** Some of the messages were written at the server's own computer, and the
   *  server counts them for this person. */
  computer: boolean
  /** Counted by the clock of UTC: this computer had no zone with a name. */
  utc: boolean
  /** `who: "not_linked"`: this app is the server's own computer, and nobody
   *  said whose login it is: there may be a whole year to tell, but not whose. */
  loginUnknown: boolean
}

/** The scenes between the opening and the picture, in the order they play. */
export const STORY_SCENES = ['you', 'talk', 'asked', 'night', 'shipped', 'together'] as const
export type StorySceneId = (typeof STORY_SCENES)[number]
export type SceneId = 'begun' | 'whose' | 'open' | StorySceneId | 'picture'

/** The most agents drawn anywhere. */
export const MAX_CAST = 60
/** The most agents in the ring; the text says how many more there are. */
export const MAX_RING = 12
export const MAX_LINKS = 24
const MAX_NAME = 80

type Obj = Record<string, unknown>
const obj = (v: unknown): Obj | null => (v !== null && typeof v === 'object' && !Array.isArray(v) ? (v as Obj) : null)
const count = (v: unknown): number | null => (typeof v === 'number' && Number.isFinite(v) && v >= 0 ? v : null)
const day = (v: unknown): string | null => (typeof v === 'string' && /^\d{4}-\d{2}-\d{2}$/.test(v) ? v : null)
const list = (v: unknown): unknown[] => (Array.isArray(v) ? v : [])

/** A name to draw: no line breaks, no signs that turn the reading direction
 *  round or can't be seen, and no longer than anybody would read. */
function cleanName(v: unknown): string | null {
  if (typeof v !== 'string') return null
  // eslint-disable-next-line no-control-regex
  const clean = v.replace(/[\u0000-\u001f\u007f-\u009f]+/g, ' ').replace(/[\u200b\u200e\u200f\u202a-\u202e\u2060-\u2069\ufeff]/g, '').trim()
  return [...clean].slice(0, MAX_NAME).join('') || null
}

/** Read the answer; null when it isn't one this app knows. */
export function parseLookBack(raw: unknown): LookBackDoc | null {
  const o = obj(raw)
  const year = count(o?.year)
  if (!o || o.schema !== 1 || year === null || !Number.isInteger(year) || year < 2026 || year > 9999) return null
  const read: Array<Omit<LookBackAgent, 'figure'>> = []
  for (const v of list(o.agents)) {
    const a = obj(v)
    if (!a || typeof a.id !== 'string' || read.some((x) => x.id === a.id)) continue
    if (read.length < MAX_CAST) read.push({ id: a.id, name: cleanName(a.name), retired: a.retired === true })
  }
  const figures = figuresOf(read.map((a) => a.id))
  const agents: LookBackAgent[] = read.map((a, i) => ({ ...a, figure: figures[i] }))
  const known = new Set(agents.map((a) => a.id))
  const ids = (v: unknown): string[] => [...new Set(list(v).filter((x): x is string => typeof x === 'string' && known.has(x)))]
  const link = (v: unknown): AgentLink | null => {
    const l = obj(v)
    const n = count(l?.count)
    return l && n !== null && typeof l.a === 'string' && typeof l.b === 'string' && l.a !== l.b && known.has(l.a) && known.has(l.b)
      ? { a: l.a, b: l.b, count: n }
      : null
  }
  const from = obj(o.scenes) ?? {}
  const scene = (id: StorySceneId): (Obj & { since: string }) | null => {
    const s = obj(from[id])
    const since = day(s?.since)
    return s && s.state === 'ok' && since ? { ...s, since } : null
  }
  const scenes: LookBackScenes = {}

  const you = scene('you')
  if (you) {
    const messages = count(you.messages)
    const t = obj(you.top)
    const n = count(t?.messages)
    const hours = list(you.hours).flatMap((v) => count(v) ?? [])
    if (messages !== null) {
      scenes.you = { since: you.since, messages, days: count(you.days), hours: hours.length === 24 ? hours : null, top: t && n !== null && typeof t.id === 'string' && known.has(t.id) ? { id: t.id, messages: n } : null }
    }
  }

  const talk = scene('talk')
  if (talk) {
    const total = count(talk.total)
    const ring = ids(talk.ring).slice(0, MAX_RING)
    const links = list(talk.links)
      .map(link)
      .filter((l): l is AgentLink => l !== null && ring.includes(l.a) && ring.includes(l.b))
      .slice(0, MAX_LINKS)
    const busiest = link(talk.busiest)
    if (total !== null && ring.length >= 2) scenes.talk = { since: talk.since, total, ring, more: count(talk.more) ?? 0, links, busiest: busiest && ring.includes(busiest.a) && ring.includes(busiest.b) ? busiest : null }
  }

  const asked = scene('asked')
  if (asked) {
    const [total, approved, declined, answered] = [count(asked.total), count(asked.approved), count(asked.declined), count(asked.answered)]
    if (total !== null && approved !== null && declined !== null && answered !== null) {
      scenes.asked = { since: asked.since, total, approved, declined, answered, medianSeconds: count(asked.medianSeconds), withoutComputer: asked.withoutComputer === true, from: Array.isArray(asked.agents) ? ids(asked.agents) : null }
    }
  }

  const night = scene('night')
  if (night) {
    const [percent, start, end] = [count(night.percent), count(night.from), count(night.to)]
    const hours = list(night.hours).flatMap((v) => count(v) ?? [])
    if (percent !== null && start !== null && end !== null && hours.length === 24) {
      scenes.night = { since: night.since, percent, from: start, to: end, hours, busiest: ids([night.busiest])[0] ?? null }
    }
  }

  const shipped = scene('shipped')
  if (shipped) {
    const [apps, releases] = [count(shipped.apps), count(shipped.releases)]
    const pages = count(shipped.pages) ?? 0
    if (apps !== null && apps + pages > 0 && releases !== null) scenes.shipped = { since: shipped.since, apps, releases, pages }
  }

  const together = scene('together')
  if (together) {
    const peak = count(together.peak)
    const on = day(together.day)
    const time = typeof together.time === 'string' && /^\d{2}:\d{2}$/.test(together.time) ? together.time : null
    const working = ids(together.working)
    if (peak !== null && on && time && working.length > 0) {
      scenes.together = { since: together.since, peak, day: on, time, working, resting: ids(together.resting).filter((x) => !working.includes(x)) }
    }
  }

  const empty = o.empty === true || o.who === 'not_linked' || agents.length === 0 || Object.keys(scenes).length === 0
  return { year, agentCount: Math.max(count(o.agentCount) ?? 0, agents.length), agents, scenes: empty ? {} : scenes, computer: o.computer === true, utc: o.tz === 'UTC', loginUnknown: o.who === 'not_linked' }
}

/** The scenes this person's look back plays: the one for somebody new, the
 *  one that asks whose login this is, or the opening, every scene with enough to tell, and the picture. */
export function deckOf(doc: LookBackDoc): SceneId[] {
  if (doc.loginUnknown) return ['whose']
  const story = STORY_SCENES.filter((id) => doc.scenes[id] !== undefined)
  return story.length === 0 ? ['begun'] : ['open', ...story, 'picture']
}
