// Made-up answers of `GET /cli/look-back`, in the daemon's own form. Agents
// have role names, never a person's.

const ROLES = ['Front Desk', 'Books', 'Scout', 'Quotes', 'Care', 'Press', 'Stock', 'Web', 'Night Watch', 'Planner', 'Follow-up', 'Archive']
const HOURS = [310, 262, 230, 221, 240, 281, 330, 372, 540, 672, 750, 700, 590, 655, 730, 690, 600, 520, 450, 420, 432, 410, 372, 350]

export interface SampleOptions {
  agents?: number
  /** Someone who may not see the scenes made from usage. */
  member?: boolean
  /** No question asked and no App made. */
  quiet?: boolean
  /** What they published with `k5 publish`; undefined: a server that doesn't say. */
  pages?: number
  /** Names as long as people make them. */
  longNames?: boolean
}

/** A year with `agents` agents. */
export function lookBackSample({ agents = 12, member = false, quiet = false, longNames = false, pages }: SampleOptions = {}): Record<string, unknown> {
  const list = Array.from({ length: agents }, (_, i) => ({
    id: `p${i + 1}`,
    name: longNames ? `Kundenanfragen und Terminvereinbarung ${i + 1}` : i === 24 ? 'The agent with a name far longer than anybody has room for' : `${ROLES[i % 12]}${i >= 12 ? ` ${Math.floor(i / 12) + 1}` : ''}`,
    retired: false,
  }))
  const ids = list.map((a) => a.id)
  const ring = ids.slice(0, 12)
  const pairs: Array<[number, number, number]> = [[0, 1, 2210], [0, 3, 1500], [3, 1, 900], [2, 5, 610], [4, 0, 1100], [6, 3, 420], [7, 5, 560], [8, 7, 510], [9, 0, 640], [10, 4, 980], [11, 1, 220], [2, 9, 240], [6, 1, 260], [10, 3, 330]]
  const links = pairs.filter(([a, b]) => a < ring.length && b < ring.length).map(([a, b, count]) => ({ a: ids[a], b: ids[b], count }))
  const peak = Math.max(1, agents - 1)
  const withheld = { state: 'withheld' }
  return {
    schema: 1,
    year: 2026,
    tz: 'America/Los_Angeles',
    asOf: 1798520400000,
    empty: false,
    who: 'you',
    agentCount: agents,
    agents: list,
    scenes: {
      you: { state: 'ok', since: '2026-10-12', messages: 3110, first: '2026-10-12', days: 64, hours: HOURS, top: { id: 'p1', messages: 940 } },
      // Sent by the daemon; this app has no scene for it.
      growth: { state: 'ok', since: '2026-10-12', added: agents, before: 0, partial: true, months: [] },
      talk: member ? withheld : agents < 2 ? { state: 'none' } : { state: 'ok', since: '2026-10-12', total: 18420, ring, more: Math.max(0, agents - 12), links, busiest: links[0] ?? null },
      asked: quiet ? { state: 'none' } : { state: 'ok', agents: ids.slice(0, 10), since: '2026-10-12', total: 312, approved: 180, declined: 41, answered: 91, medianSeconds: 540 },
      night: member ? withheld : { state: 'ok', since: '2026-09-16', percent: 42, from: 18, to: 8, hours: HOURS, busiest: ids[Math.min(8, agents - 1)] },
      shipped: quiet ? { state: 'none' } : { state: 'ok', since: '2026-10-11', apps: 9, releases: 214, ...(pages === undefined ? {} : { pages }) },
      together: member ? withheld : agents < 3 ? { state: 'thin' } : { state: 'ok', since: '2026-09-16', peak, day: '2026-11-18', time: '14:40', working: ids.slice(0, peak), resting: ids.slice(peak) },
    },
  }
}

/** The server's own computer, with several logins and none of them linked. */
export const LOGIN_UNKNOWN_SAMPLE = { schema: 1, year: 2026, tz: 'UTC', asOf: 1798520400000, empty: true, who: 'not_linked', agentCount: 0, agents: [], scenes: {} }

/** A login that has only just begun. */
export const EMPTY_SAMPLE = { schema: 1, year: 2026, tz: 'UTC', asOf: 1798520400000, empty: true, who: 'you', agentCount: 0, agents: [], scenes: { you: { state: 'none' }, asked: { state: 'thin' } } }
