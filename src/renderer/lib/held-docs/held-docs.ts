// Docs agents hold in a workspace, for the tab bar's held-docs button and its
// list (`components/TabBar/HeldDocsButton.tsx`).
//
// An agent can work in a doc without a tab for it: `k5 doc open` keeps it in
// the doc until it leaves. The daemon lists those docs per workspace
// (`GET /cli/docs/held?workspace=`), already filtered by what the asker may
// read, and says for each one whether the workspace has a tab for it
// (`hasTab`). The renderer only shows that answer: which docs are held, and
// which are hidden, come from the daemon and nothing else.
//
// Pure: the parse, the count, the grouping by agent and the words.

import { isWindowsPath } from '@/lib/drop-payload'

/** An agent in a held doc. */
export interface HeldDocAgent {
  id: string
  name: string
  /** The agent's own workspace, when the daemon names it. */
  workspaceName: string | null
  /** The sidecar session it works from; null for its main session. */
  sidecar: string | null
  role: 'editor' | 'viewer'
  /** Its last edit (epoch ms), or null when it hasn't edited. */
  lastEditMs: number | null
  /** When it joined the doc (epoch ms). */
  openedAt: number
  /** Live claims it has on the doc. */
  claims: number
  /** The daemon's own word: an edit in the last 60 s, on its clock. */
  editing: boolean
}

export interface HeldDoc {
  /** Workspace-relative. */
  path: string
  /** The workspace's shared layout has a tab for it. */
  hasTab: boolean
  agents: HeldDocAgent[]
}

export interface HeldDocsSnapshot {
  revision: number
  docs: HeldDoc[]
}

function obj(v: unknown, what: string): Record<string, unknown> {
  if (!v || typeof v !== 'object' || Array.isArray(v)) throw new Error(`held docs: ${what} is not an object`)
  return v as Record<string, unknown>
}

function list(v: unknown, what: string): unknown[] {
  if (!Array.isArray(v)) throw new Error(`held docs: ${what} is not a list`)
  return v
}

function str(v: unknown, what: string): string {
  if (typeof v !== 'string' || v === '') throw new Error(`held docs: ${what} is not text`)
  return v
}

const optStr = (v: unknown): string | null => (typeof v === 'string' && v !== '' ? v : null)
const optNum = (v: unknown): number | null => (typeof v === 'number' && Number.isFinite(v) ? v : null)
const roleOf = (v: unknown): HeldDocAgent['role'] => (v === 'viewer' ? 'viewer' : 'editor')

/** The daemon's answer, read loudly: a shape this client doesn't know throws. */
export function parseHeldDocs(body: unknown): HeldDocsSnapshot {
  const b = obj(body, 'answer')
  if (typeof b.revision !== 'number') throw new Error('held docs: revision is not a number')
  return {
    revision: b.revision,
    docs: list(b.docs, 'docs').map((d): HeldDoc => {
      const o = obj(d, 'doc')
      return {
        path: str(o.path, 'doc.path'),
        hasTab: o.hasTab === true,
        agents: list(o.agents, 'doc.agents').map((a): HeldDocAgent => {
          const g = obj(a, 'agent')
          const id = str(g.id, 'agent.id')
          return {
            id,
            name: optStr(g.name) ?? id,
            workspaceName: optStr(g.workspaceName),
            sidecar: optStr(g.sidecar),
            role: roleOf(g.role),
            lastEditMs: optNum(g.lastEditMs),
            openedAt: optNum(g.openedAt) ?? 0,
            // A count; a list of claims counts its length.
            claims: Array.isArray(g.claims) ? g.claims.length : Math.max(0, optNum(g.claims) ?? 0),
            editing: g.editing === true,
          }
        }),
      }
    }),
  }
}

/** The badge: docs agents hold that have no tab. Only `hasTab === false`. */
export function hiddenCount(snap: HeldDocsSnapshot | null): number {
  if (!snap) return 0
  let n = 0
  for (const d of snap.docs) if (d.hasTab === false) n++
  return n
}

/** Editing: the daemon says so (an edit in the last 60 s, on its clock),
 *  or the agent holds a live claim (the daemon's `editing` doesn't count
 *  claims). Else Viewing. No client clock: when the 60 s run out the daemon
 *  sends `doc_presence_changed` and the feed reads the new answer. */
export function isEditing(agent: Pick<HeldDocAgent, 'editing' | 'claims'>): boolean {
  return agent.editing || agent.claims > 0
}

/** Is an agent editing a doc that has no tab? (The badge takes the accent.) */
export function hiddenEditing(snap: HeldDocsSnapshot | null): boolean {
  return !!snap && snap.docs.some((d) => d.hasTab === false && d.agents.some(isEditing))
}

export interface HeldDocRow {
  doc: HeldDoc
  /** This group's agent, as it is in this doc. */
  agent: HeldDocAgent
}

export interface HeldDocGroup {
  agentId: string
  name: string
  sidecar: string | null
  workspaceName: string | null
  rows: HeldDocRow[]
}

/** The list, grouped by agent: a doc held by two agents shows under each.
 *  Agents by name; in a group, docs with no tab first, then the newest. */
export function groupByAgent(snap: HeldDocsSnapshot | null): HeldDocGroup[] {
  if (!snap) return []
  const groups = new Map<string, HeldDocGroup>()
  for (const doc of snap.docs) {
    for (const agent of doc.agents) {
      let g = groups.get(agent.id)
      if (!g) {
        g = { agentId: agent.id, name: agent.name, sidecar: agent.sidecar, workspaceName: agent.workspaceName, rows: [] }
        groups.set(agent.id, g)
      }
      g.rows.push({ doc, agent })
    }
  }
  const out = [...groups.values()]
  for (const g of out) {
    g.rows.sort((a, b) => Number(a.doc.hasTab) - Number(b.doc.hasTab) || b.agent.openedAt - a.agent.openedAt || a.doc.path.localeCompare(b.doc.path))
  }
  return out.sort((a, b) => a.name.localeCompare(b.name) || a.agentId.localeCompare(b.agentId))
}

/** A clock time, as this computer writes one ("14:05", "2:05 PM"). */
export function clockTime(atMs: number): string {
  return new Date(atMs).toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' })
}

/** How long, from when it joined: "just now" under a minute, "for 12 min"
 *  under an hour, then "since 1:17 PM" (with the day when it wasn't today). */
export function sinceLabel(openedAt: number, nowMs: number, clock: (atMs: number) => string = clockTime): string {
  // No join time from the daemon: say nothing rather than 1970.
  if (!(openedAt > 0)) return ''
  const ago = Math.max(0, nowMs - openedAt)
  if (ago < 60_000) return 'just now'
  if (ago < 3_600_000) return `for ${Math.floor(ago / 60_000)} min`
  const then = new Date(openedAt)
  const today = new Date(nowMs)
  const sameDay = then.getFullYear() === today.getFullYear() && then.getMonth() === today.getMonth() && then.getDate() === today.getDate()
  if (sameDay) return `since ${clock(openedAt)}`
  return `since ${then.toLocaleDateString(undefined, { month: 'short', day: 'numeric' })}, ${clock(openedAt)}`
}

/** The file's name and its folder ("notes/setup.md" → "setup.md", "notes"). */
export function splitDocPath(path: string): { name: string; folder: string } {
  const parts = path.split('/').filter(Boolean)
  const name = parts.pop() ?? path
  return { name, folder: parts.join('/') }
}

/** A workspace-relative path under the workspace's folder: the path a file
 *  tab opens with. */
export function docAbsPath(root: string, rel: string): string {
  if (rel.startsWith('/') || isWindowsPath(rel)) return rel
  // A Windows workspace (`C:\…`, `\\server\share`): its file tabs hold
  // backslash paths, so join with a backslash.
  const sep = isWindowsPath(root) ? '\\' : '/'
  const parts = rel.replace(/^\.[\\/]/, '').split(/[\\/]+/).filter(Boolean)
  return [root.replace(/[\\/]+$/, ''), ...parts].join(sep)
}

/** One path the same however it is written: forward slashes, no trailing
 *  separator, and on a Windows path (case-blind there) lower case. */
export function pathKey(p: string): string {
  const k = p.replace(/\\/g, '/').replace(/\/+$/, '')
  return isWindowsPath(p) ? k.toLowerCase() : k
}

/** Do two paths name the same file? */
export const samePath = (a: string, b: string): boolean => pathKey(a) === pathKey(b)

/** The button's name and tip: "3 docs agents hold without a tab". */
export function heldDocsLabel(count: number): string {
  if (count === 0) return 'No docs open by agents without a tab'
  return `Docs agents have open without a tab (${count})`
}

/** What a workspace's tabs store holds, as far as file tabs go. */
export interface TabsLike {
  tabs: readonly { paneGroups: ReadonlyMap<string, { items: readonly { type: string; data?: unknown }[] }> }[]
  extraGroups: readonly { tabs: TabsLike['tabs'] }[]
}

/** Does the workspace's own layout hold a file tab for `abs`? */
export function tabsHoldFile(state: TabsLike, abs: string): boolean {
  const want = pathKey(abs)
  const inTab = (t: TabsLike['tabs'][number]): boolean => {
    for (const pg of t.paneGroups.values()) {
      for (const it of pg.items) {
        const fp = (it.data as { filePath?: unknown } | undefined)?.filePath
        if (it.type === 'file-viewer' && typeof fp === 'string' && pathKey(fp) === want) return true
      }
    }
    return false
  }
  return state.tabs.some(inTab) || state.extraGroups.some((g) => g.tabs.some(inTab))
}

/** The snapshot with a doc marked as having a tab once the workspace's own
 *  layout store holds one for it. That store mirrors the shared layout the
 *  daemon saves, so a doc just opened leaves the count at once; the next
 *  snapshot says the same. Never the other way: a tab the daemon counts
 *  stays counted. The same snapshot when nothing changes. */
export function withLocalTabs(snap: HeldDocsSnapshot | null, root: string, holds: (abs: string) => boolean): HeldDocsSnapshot | null {
  if (!snap || !snap.docs.some((d) => !d.hasTab && holds(docAbsPath(root, d.path)))) return snap
  return { ...snap, docs: snap.docs.map((d) => (!d.hasTab && holds(docAbsPath(root, d.path)) ? { ...d, hasTab: true } : d)) }
}

/** The button's two facts in one number, so the tabs store's selector
 *  returns a primitive: docs without a tab x 2, plus 1 while one of them is
 *  being edited. 0 straight away when nothing is held without a tab. */
export function hiddenSummary(snap: HeldDocsSnapshot | null, root: string, holds: (abs: string) => boolean): number {
  if (!snap || !snap.docs.some((d) => !d.hasTab)) return 0
  const eff = withLocalTabs(snap, root, holds)
  return hiddenCount(eff) * 2 + (hiddenEditing(eff) ? 1 : 0)
}

/** An agent's own colour: its workspace's (the sidebar avatar's), when the
 *  room lists it (`agent:<projectId>`), else null. */
export function agentColour(agentId: string, projects: readonly { id: string; color?: string | null }[]): string | null {
  const id = agentId.startsWith('agent:') ? agentId.slice('agent:'.length) : agentId
  const c = projects.find((p) => p.id === id)?.color
  return typeof c === 'string' && c !== '' ? c : null
}
