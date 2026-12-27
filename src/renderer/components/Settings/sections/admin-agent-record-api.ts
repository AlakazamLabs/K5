// What the admin agent did, its rules and its limits, as the daemon tells
// them (`admin-agent-history-v1`). The daemon writes every sentence about a
// change or a rule (`words`, `from`, a refusal's reason); `why` and a rule's
// `text` are the agent's own and are only ever drawn as a quote.
//
//   GET  /cli/admin-agent/history?limit=&before=   newest first, every admin agent
//   GET  /cli/admin-agent/rules?workspace=
//   POST /cli/admin-agent/rules/edit {workspace, op, id}
//   GET  /cli/admin-agent/caps?workspace=
//   POST /cli/admin-agent/caps {workspace, caps}
//
// An answer that isn't in the daemon's form throws; nothing is guessed.

import { useCallback, useEffect, useRef } from 'react'
import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { scopeHostNow } from '@/lib/reread-features'
import type { ServerScope } from '@/kessel/server-scope'

export const ADMIN_AGENT_HISTORY_FEATURE = 'admin-agent-history-v1' as const
/** Rows shown first, and added by each "Show more". */
export const HISTORY_PAGE = 10
/** The most the daemon gives in one answer. */
const HISTORY_MAX = 100

export type AdminRef = { id: string; name: string }

export type AdminStep = {
  id: number
  /** Unix seconds. */
  at: number
  admin: AdminRef
  /** Who it was done to; no id once that agent is gone. */
  agent: AdminRef
  /** `applied`, `card`, `refused`, `note` or `already`. */
  outcome: string
  words: string
  /** The command a question it answered was about, secrets hidden by the
   *  server; the asking agent's text. Empty when there was none. */
  command: string
  /** The agent's own reason; empty when it gave none. */
  why: string
  from: string
  selfReported: boolean
  undone: { by: string; at: number } | null
  /** How the card it filed stands, in the server's words; empty when the
   *  server doesn't know. */
  card: string
  /** When it last came, for a step that changed nothing and came again. */
  lastAt: number | null
  /** How often it came, with the first; 1 for any other step. */
  times: number
}

export type AdminHistory = { steps: AdminStep[]; more: boolean }

export type AdminRule = {
  id: number
  words: string
  text: string
  /** `proposed`, `accepted`, `rejected` or `removed`. */
  state: string
  proposedAt: number
  decidedAt: number | null
}

export type AdminCap = { key: string; label: string; value: number; max: number; used: number }

type Raw = Record<string, unknown>
const obj = (v: unknown): Raw => (v && typeof v === 'object' ? (v as Raw) : {})
const str = (v: unknown): string => (typeof v === 'string' ? v : '')

function notKnown(route: string): Error {
  return new Error(`admin-agent/${route}: the answer is not in the form this app knows`)
}

function listOf(body: unknown, key: string, route: string): unknown[] {
  const list = obj(body)[key]
  if (!Array.isArray(list)) throw notKnown(route)
  return list
}

export function parseAdminHistory(body: unknown): AdminHistory {
  const steps = listOf(body, 'steps', 'history').map((raw): AdminStep => {
    const s = obj(raw)
    const admin = obj(s.admin)
    if (typeof s.id !== 'number' || typeof s.at !== 'number' || typeof s.words !== 'string' || typeof s.outcome !== 'string' || typeof admin.id !== 'string' || typeof admin.name !== 'string') {
      throw notKnown('history')
    }
    const agent = obj(s.agent)
    const undone = obj(s.undone)
    return {
      id: s.id,
      at: s.at,
      admin: { id: admin.id, name: admin.name },
      agent: { id: str(agent.id), name: str(agent.name) },
      outcome: s.outcome,
      words: s.words,
      command: str(s.command).trim(),
      why: str(s.why).trim(),
      from: str(s.from).trim(),
      selfReported: s.selfReported === true,
      undone: typeof undone.by === 'string' && typeof undone.at === 'number' ? { by: undone.by, at: undone.at } : null,
      card: str(s.card),
      lastAt: typeof s.lastAt === 'number' ? s.lastAt : null,
      times: typeof s.times === 'number' ? s.times : 1,
    }
  })
  return { steps, more: obj(body).more === true }
}

export function parseAdminRules(body: unknown): AdminRule[] {
  return listOf(body, 'rules', 'rules').map((raw): AdminRule => {
    const r = obj(raw)
    if (typeof r.id !== 'number' || typeof r.words !== 'string' || typeof r.text !== 'string' || typeof r.state !== 'string') throw notKnown('rules')
    return {
      id: r.id,
      words: r.words,
      text: r.text.trim(),
      state: r.state,
      proposedAt: typeof r.proposedAt === 'number' ? r.proposedAt : 0,
      decidedAt: typeof r.decidedAt === 'number' ? r.decidedAt : null,
    }
  })
}

export function parseAdminCaps(body: unknown): AdminCap[] {
  return listOf(body, 'caps', 'caps').map((raw): AdminCap => {
    const c = obj(raw)
    if (typeof c.key !== 'string' || typeof c.label !== 'string' || typeof c.value !== 'number' || typeof c.max !== 'number' || typeof c.used !== 'number') {
      throw notKnown('caps')
    }
    return { key: c.key, label: c.label, value: c.value, max: c.max, used: c.used }
  })
}

/** The newest `count` steps (at least a page, at most what one answer holds),
 *  of one admin agent where it is named. */
export async function fetchNewestSteps(scope: ServerScope, count: number, admin: string | null = null): Promise<AdminHistory> {
  const limit = String(Math.min(HISTORY_MAX, Math.max(HISTORY_PAGE, count)))
  return parseAdminHistory(await daemonCliGet<unknown>(scope, 'admin-agent/history', { limit, ...(admin ? { workspace: admin } : {}) }))
}

/** The page of steps older than `id`. */
export async function fetchStepsBefore(scope: ServerScope, id: number, limit = HISTORY_PAGE, admin: string | null = null): Promise<AdminHistory> {
  return parseAdminHistory(await daemonCliGet<unknown>(scope, 'admin-agent/history', { before: String(id), limit: String(limit), ...(admin ? { workspace: admin } : {}) }))
}

export async function fetchAdminRules(scope: ServerScope, workspace: string): Promise<AdminRule[]> {
  return parseAdminRules(await daemonCliGet<unknown>(scope, 'admin-agent/rules', { workspace }))
}

export type RuleOp = 'accept' | 'reject' | 'remove'

/** Decide one rule. False: it was decided before. */
export async function postAdminRule(scope: ServerScope, workspace: string, op: RuleOp, id: number): Promise<boolean> {
  return obj(await daemonCliPost<unknown>(scope, 'admin-agent/rules/edit', { workspace, op, id })).changed !== false
}

export async function fetchAdminCaps(scope: ServerScope, workspace: string): Promise<AdminCap[]> {
  return parseAdminCaps(await daemonCliGet<unknown>(scope, 'admin-agent/caps', { workspace }))
}

/** Set the caps named; the others stay as they are. */
export async function postAdminCaps(scope: ServerScope, workspace: string, caps: Record<string, number>): Promise<AdminCap[]> {
  return parseAdminCaps(await daemonCliPost<unknown>(scope, 'admin-agent/caps', { workspace, caps }))
}

/** A fresh read of the newest steps, with the older pages already on the
 *  page kept under it; alone where more came since than it holds, so no step
 *  between is left out unseen. */
export function mergeNewest(fresh: AdminHistory, shown: AdminHistory | null): AdminHistory {
  const last = fresh.steps.at(-1)
  if (!shown || !fresh.more || !last || !shown.steps.some((s) => s.id >= last.id)) return fresh
  const older = shown.steps.filter((s) => s.id < last.id)
  return older.length > 0 ? { steps: [...fresh.steps, ...older], more: shown.more } : fresh
}

/** An older page put under what is shown, no row twice. */
export function appendOlder(shown: AdminHistory, page: AdminHistory): AdminHistory {
  const have = new Set(shown.steps.map((s) => s.id))
  return { steps: [...shown.steps, ...page.steps.filter((s) => !have.has(s.id))], more: page.more }
}

/** True while the caller is still on the page and its page is still about
 *  the server it was drawn for. Draw the caller under a `key` of that server. */
export function useStillHere(scope: ServerScope): () => boolean {
  const at = useRef(scopeHostNow(scope))
  const live = useRef(true)
  useEffect(() => {
    live.current = true
    return () => {
      live.current = false
    }
  }, [])
  return useCallback(() => live.current && scopeHostNow(scope) === at.current, [scope])
}
