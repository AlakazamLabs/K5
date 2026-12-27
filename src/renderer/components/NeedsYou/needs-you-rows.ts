// The "Needs you" window's list, and what it keeps while it is open.
//
//   - The order is the list's when the window opens (longest wait first);
//     it never changes while the window is open. Agents that start waiting
//     join at the end.
//   - An agent that stops waiting while it is the one selected stays, saying
//     "Answered", until the person picks another; then it goes. Only an agent
//     its server still lists for this login may say so: one it no longer
//     lists (access taken away, the login gone) goes at once, selected or not.
//     When it can't be told, it goes.
//   - Its server out of reach: the row goes like any other that leaves the
//     list (the window shows the next one).
//
// The number in the window's title counts the rows that still wait. The bar's
// number is the list's length: the same array, so the two never disagree.

import type { StalledAgent } from '@/lib/needs-you/stalled-agents'
import { REASON_COPY } from '@/lib/activity-copy'

export interface NeedsYouRow {
  agent: StalledAgent
  answered: boolean
  /** How many times it came back to waiting after "Answered" while listed:
   *  a new question, even from a server that sends no time. */
  asked?: number
}

/** The rows when the window opens. */
export function firstRows(live: readonly StalledAgent[]): NeedsYouRow[] {
  return live.map((agent) => ({ agent, answered: false }))
}

/** The rows after the list changed. `listed`: its server still lists the
 *  agent for this login (so a row that left the list can say "Answered"). */
export function nextRows(
  prev: readonly NeedsYouRow[],
  live: readonly StalledAgent[],
  selected: string | null,
  listed: (agent: StalledAgent) => boolean,
): NeedsYouRow[] {
  const byKey = new Map(live.map((a) => [a.key, a]))
  const out: NeedsYouRow[] = []
  const seen = new Set<string>()
  for (const row of prev) {
    const now = byKey.get(row.agent.key)
    seen.add(row.agent.key)
    if (now) out.push(row.answered || now !== row.agent ? { agent: now, answered: false, asked: (row.asked ?? 0) + (row.answered ? 1 : 0) } : row)
    else if (row.agent.key === selected && listed(row.agent)) out.push(row.answered ? row : { agent: row.agent, answered: true, asked: row.asked })
  }
  for (const a of live) if (!seen.has(a.key)) out.push({ agent: a, answered: false })
  return sameRows(prev, out) ? (prev as NeedsYouRow[]) : out
}

/** Another row picked: the answered ones that aren't it go. */
export function afterPick(rows: readonly NeedsYouRow[], picked: string): NeedsYouRow[] {
  const out = rows.filter((r) => !r.answered || r.agent.key === picked)
  return out.length === rows.length ? (rows as NeedsYouRow[]) : out
}

/** How many of the rows still wait. */
export function waitingCount(rows: readonly NeedsYouRow[]): number {
  return rows.reduce((n, r) => n + (r.answered ? 0 : 1), 0)
}

function sameRows(a: readonly NeedsYouRow[], b: readonly NeedsYouRow[]): boolean {
  return a.length === b.length && a.every((r, i) => r.agent === b[i].agent && r.answered === b[i].answered && r.asked === b[i].asked)
}

/** "42m", "3h", "2d": how long it has waited (the Sessions menu's short form). */
export function waitedShort(ms: number): string {
  const m = Math.floor(Math.max(0, ms) / 60_000)
  if (m < 1) return '<1m'
  if (m < 60) return `${m}m`
  const h = Math.floor(m / 60)
  if (h < 24) return `${h}h`
  return `${Math.floor(h / 24)}d`
}

/** "Waiting for 42 minutes": the same, in words. */
export function waitedWords(ms: number): string {
  const m = Math.floor(Math.max(0, ms) / 60_000)
  if (m < 1) return 'Waiting for less than a minute'
  if (m < 60) return `Waiting for ${m} ${m === 1 ? 'minute' : 'minutes'}`
  const h = Math.floor(m / 60)
  if (h < 24) return `Waiting for ${h} ${h === 1 ? 'hour' : 'hours'}`
  const d = Math.floor(h / 24)
  return `Waiting for ${d} ${d === 1 ? 'day' : 'days'}`
}

/** What it waits for, in the app's own words (the activity tips'); only
 *  when its server doesn't say, "Waiting for you". */
export function waitWords(on: StalledAgent['on']): string {
  return on === 'permission' ? REASON_COPY.waiting_permission : on === 'question' ? REASON_COPY.waiting_question : 'Waiting for you'
}

/** The triangle's name and tip: how many, and who. */
export function triangleLabel(agents: readonly StalledAgent[]): string {
  const n = agents.length
  return `${n} ${n === 1 ? 'agent needs' : 'agents need'} you: ${agents.map((a) => a.name).join(', ')}`
}
