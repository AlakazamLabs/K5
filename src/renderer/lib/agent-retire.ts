// Retiring an agent (prd-retire-agent-v1): it no longer works here, but its
// folder, Thread and history stay, and anyone who messages it is told when,
// the note and who to ask instead. The daemon owns the state and does all of
// it; this is the app's door to it. `retired` on a row of the agent list
// (`GET /cli/projects/list`) says an agent is retired.

import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { PRODUCT_NAME } from '@/lib/brand'
import type { ServerScope } from '@/kessel/server-scope'
import type { ContextMenuItemDef } from '@/stores/context-menu'

/** `retired` on an agent's row. */
export interface RetiredInfo {
  /** Unix ms. */
  at: number
  note: string
  /** `""`, a local agent's handle, or `agent::host`. */
  successor: string
}

/** The longest note, as the daemon counts it. */
export const NOTE_MAX = 200

export const RETIRE_AGENT_MENU_ID = 'retire-agent'
/** A working agent's row, and a retired one's. */
export const RETIRE_AGENT_LABEL = 'Retire Agent…'
export const RETIRED_AGENT_LABEL = 'Bring Back…'

/** The agents that work here: what every list and picker of agents shows.
 *  Retired ones have their own list. */
export function workingAgents<P extends { retired?: RetiredInfo | null }>(projects: readonly P[]): P[] {
  return projects.filter((p) => !p.retired)
}

/** The retired ones, the latest first. */
export function retiredAgents<P extends { retired?: RetiredInfo | null }>(projects: readonly P[]): P[] {
  return projects.filter((p) => p.retired).sort((a, b) => (b.retired?.at ?? 0) - (a.retired?.at ?? 0))
}

/** The agent menu's row, beside Remove Workspace. Nothing on a server from
 *  before 0.47.7, which has no such state. */
export function retireAgentMenuItems(supported: boolean, retired: boolean): ContextMenuItemDef[] {
  if (!supported) return []
  return [{ id: RETIRE_AGENT_MENU_ID, label: retired ? RETIRED_AGENT_LABEL : RETIRE_AGENT_LABEL }]
}

/** "Dec 18, 2026". */
export function retiredOn(at: number): string {
  return new Date(at).toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' })
}

/** What retiring would stop (the daemon's dry run). */
export interface RetirePlan {
  sessions: unknown[]
  legacyTerminals: unknown[]
  heartbeats: { name: string; kind: string }[]
  jobs: { id: string; name: string }[]
  computeGrants: string[]
  appsServing: string[]
}

export interface RetirePreview {
  plan: RetirePlan
  warnings: string[]
}

/** Who still tries to reach a retired agent. */
export interface Refusal {
  sender: string
  path: string
  count: number
  lastAt: number
}

export interface RetireInput {
  note: string
  successor: string
}

export async function retirePreview(scope: ServerScope, path: string): Promise<RetirePreview> {
  return daemonCliPost<RetirePreview>(scope, 'agent/retirement/set', { q: path, dryRun: true })
}

export async function retireAgent(scope: ServerScope, path: string, input: RetireInput): Promise<void> {
  await daemonCliPost(scope, 'agent/retirement/set', { q: path, note: input.note, successor: input.successor })
}

/** What of the agent's is off after it is back, by name. Which permissions it
 *  had isn't kept. */
export interface StillOff {
  heartbeats: string[]
  reminders: string[]
  jobs: string[]
}

export async function unretireAgent(scope: ServerScope, path: string): Promise<StillOff> {
  const r = await daemonCliPost<{ off?: Partial<StillOff> }>(scope, 'agent/retirement/clear', { q: path })
  return { heartbeats: r.off?.heartbeats ?? [], reminders: r.off?.reminders ?? [], jobs: r.off?.jobs ?? [] }
}

/** What is off and where to turn it on, one row each. */
export function offRows(off: StillOff, name: string): { what: string; names: string[]; where: string }[] {
  const page = `Settings → Workspaces / Agents → ${name}`
  return [
    { what: 'Heartbeats', names: off.heartbeats, where: `${page} → Heartbeats` },
    { what: 'Reminders', names: off.reminders, where: `${page} → Heartbeats: cancel it and set a new one` },
    { what: 'Jobs', names: off.jobs, where: 'Settings → Jobs' },
    { what: 'Permissions', names: [], where: `${page} → Permissions` },
  ].filter((r) => r.names.length > 0 || r.what === 'Permissions')
}

/** Who still messages it. `null`: this login may not see that. */
export async function retiredRefusals(scope: ServerScope, path: string): Promise<Refusal[] | null> {
  const r = await daemonCliGet<{ refusals?: Refusal[] }>(scope, 'agent/retirement/status', { q: path })
  return r.refusals ?? null
}

function count(n: number, one: string, many: string): string | null {
  if (n === 0) return null
  return n === 1 ? `1 ${one}` : `${n} ${many}`
}

function list(parts: (string | null)[]): string {
  const have = parts.filter((p): p is string => p !== null)
  if (have.length < 2) return have.join('')
  return `${have.slice(0, -1).join(', ')} and ${have[have.length - 1]}`
}

/** What stops and what is turned off, one sentence each. */
export function planSentences(plan: RetirePlan): string[] {
  const out: string[] = []
  const open = count(plan.sessions.length + plan.legacyTerminals.length, 'open session closes', 'open sessions close')
  if (open) out.push(`Its ${open} now.`)
  const reminders = plan.heartbeats.filter((h) => h.kind === 'reminder').length
  const off = list([
    count(plan.heartbeats.length - reminders, 'heartbeat', 'heartbeats'),
    count(reminders, 'reminder', 'reminders'),
    count(plan.jobs.length, 'job', 'jobs'),
    'its permissions',
  ])
  out.push(`Turned off: ${off}. They stay off if you bring it back, until you turn them on.`)
  if (plan.appsServing.length > 0) {
    out.push(`Its Apps keep running: ${plan.appsServing.join(', ')}. To give them to another agent, use Settings → Apps.`)
  }
  return out
}

/** How one sender still tries, e.g. "sales: 3 messages, last Dec 18, 2026". */
export function refusalLine(r: Refusal): string {
  const what: Record<string, [string, string]> = {
    msg: ['message', 'messages'],
    thread: ['Thread message', 'Thread messages'],
    tray: ['package', 'packages'],
    project: ['project message', 'project messages'],
    federated: ['message', 'messages'],
    postal: ['Postal message', 'Postal messages'],
    connect: ['connection request', 'connection requests'],
  }
  const [one, many] = what[r.path] ?? ['try', 'tries']
  return `${r.sender}: ${r.count} ${r.count === 1 ? one : many}, last ${retiredOn(r.lastAt)}`
}

/** A refusal's own words (the daemon's hint), else the error's. */
export function errorWords(e: unknown): string {
  const body = (e as { body?: { error?: { hint?: unknown } | string } } | null)?.body
  const hint = typeof body?.error === 'object' ? body.error?.hint : undefined
  if (typeof hint === 'string' && hint !== '') return hint
  return e instanceof Error ? e.message : String(e)
}

export const RETIRE_KEEPS = `It stops working here. ${PRODUCT_NAME} keeps its folder, Thread and history, and you can bring it back.`
