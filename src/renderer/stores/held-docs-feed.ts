// The held-docs feed: per workspace, the daemon's list of docs agents hold
// (`lib/held-docs/held-docs.ts`), for the tab bar's held-docs button.
//
// One entry and one set of listeners per workspace shown, however many
// components read it: `subscribeHeldDocs` counts its subscribers and only
// the first one fetches and listens. It refetches the snapshot when
//   - the daemon says the workspace's held docs changed
//     (`doc_presence_changed` for its `projectId`, with a revision the
//     snapshot doesn't have);
//   - the event socket (re)connects (`hello`), or the daemon asks for a
//     resync: frames may have been missed while it was down;
//   - the list opens without an answer yet (`readHeldDocsNow`).
// Fetches never overlap: one asked for while another is in flight runs once
// that one lands. The first read waits a moment (HELD_DOCS_FIRST_READ_MS), so
// it never queues in front of what a workspace switch needs to draw (a remote
// server takes four requests at a time); an event or a reconnect before then
// reads at once.
//
// Nobody reading, nothing sent: when the last subscriber goes the first read
// is cancelled and events are only noted; the listeners stay a few seconds,
// so a tab bar that remounts (a column added or removed) picks up where it
// was, then go with the entry.
//
// The window's server changing (the primary scope follows the switcher)
// drops every primary entry and cancels its timers: nothing of server A's,
// neither its workspace ids nor its answers, reaches server B. A read cut
// off by the switch is ignored. Only a missing route (an older daemon: 404
// with no code) hides the button; `workspace_not_found` is an error here.

import { create } from 'zustand'
import type { ServerScope } from '@/kessel/server-scope'
import { httpStatusOf } from '@/lib/daemon-http-error'
import { samePath, type HeldDocsSnapshot } from '@/lib/held-docs/held-docs'
import { fetchHeldDocs } from '@/lib/held-docs/held-docs-source'
import { onAppHello, onAppResync, onDocPresenceChanged } from '@/stores/session-events'
import { onActiveHostChange } from '@/stores/connect-host'

export interface HeldDocsEntry {
  /** `loading`: no answer yet. `unsupported`: the server has no held-docs
   *  route (an older daemon). `error`: the read failed and there is no
   *  earlier answer to keep. */
  status: 'loading' | 'ready' | 'unsupported' | 'error'
  snap: HeldDocsSnapshot | null
}

interface HeldDocsFeedState {
  entries: Record<string, HeldDocsEntry>
}

export const useHeldDocsFeed = create<HeldDocsFeedState>(() => ({ entries: {} }))

/** How long the listeners outlive their last subscriber. */
export const HELD_DOCS_LINGER_MS = 5_000

/** How long the first read waits after a workspace shows. */
export const HELD_DOCS_FIRST_READ_MS = 1_500
let firstReadMs = HELD_DOCS_FIRST_READ_MS

export function heldDocsKey(scope: ServerScope, workspace: string): string {
  return `${scope.id}|${workspace}`
}

interface Live {
  key: string
  scope: ServerScope
  workspace: string
  /** The workspace's folder, as its latest subscriber gave it. */
  root: string | null
  refs: number
  /** Bumped by a host switch: a read started before it is dropped. */
  gen: number
  inflight: boolean
  again: boolean
  /** An event came while nobody was reading. */
  missed: boolean
  linger: ReturnType<typeof setTimeout> | null
  first: ReturnType<typeof setTimeout> | null
  stop: Array<() => void>
}

const live = new Map<string, Live>()

function write(key: string, entry: HeldDocsEntry): void {
  useHeldDocsFeed.setState((s) => ({ entries: { ...s.entries, [key]: entry } }))
}

function drop(keys: (key: string) => boolean): void {
  useHeldDocsFeed.setState((s) => ({ entries: Object.fromEntries(Object.entries(s.entries).filter(([k]) => !keys(k))) }))
}

function cancelFirst(l: Live): void {
  if (l.first) {
    clearTimeout(l.first)
    l.first = null
  }
}

/** Read soon (the first read's wait), or at once with a wait of 0. */
function arm(l: Live): void {
  cancelFirst(l)
  if (firstReadMs <= 0) void load(l)
  else l.first = setTimeout(() => void load(l), firstReadMs)
}

const isHostSwitched = (err: unknown): boolean => err instanceof Error && err.name === 'HostSwitchedError'
const codeOf = (err: unknown): string | null => {
  const c = err && typeof err === 'object' ? (err as { code?: unknown }).code : null
  return typeof c === 'string' ? c : null
}

async function load(l: Live): Promise<void> {
  cancelFirst(l)
  if (live.get(l.key) !== l || l.refs === 0) return
  if (l.inflight) {
    l.again = true
    return
  }
  const gen = l.gen
  const current = (): boolean => live.get(l.key) === l && l.gen === gen
  l.inflight = true
  try {
    const snap = await fetchHeldDocs(l.scope, l.workspace)
    if (current()) write(l.key, { status: 'ready', snap })
  } catch (err) {
    if (current() && !isHostSwitched(err)) {
      const prev = useHeldDocsFeed.getState().entries[l.key]
      // A route this daemon doesn't have answers 404 with no code; any
      // other refusal (`workspace_not_found` …) or failure keeps what we had.
      const missingRoute = httpStatusOf(err) === 404 && codeOf(err) === null
      write(l.key, missingRoute ? { status: 'unsupported', snap: null } : { status: prev?.snap ? 'ready' : 'error', snap: prev?.snap ?? null })
    }
  } finally {
    if (l.gen === gen) {
      l.inflight = false
      if (l.again && current()) {
        l.again = false
        void load(l)
      }
    }
  }
}

/** Refetch now (an event, a reconnect, the list opening without an answer). */
export function readHeldDocsNow(scope: ServerScope, workspace: string): void {
  const l = live.get(heldDocsKey(scope, workspace))
  if (l) void load(l)
}

/** Does a `doc_presence_changed` frame name this workspace? By `projectId`
 *  (the id the route takes), else by its folder (`workspace`), however its
 *  separators are written. */
export function presenceEventIsFor(e: { projectId?: string; workspace?: string }, workspace: string, root: string | null): boolean {
  if (e.projectId) return e.projectId === workspace
  if (!e.workspace) return true
  return e.workspace === workspace || (root !== null && samePath(e.workspace, root))
}

function teardown(l: Live): void {
  cancelFirst(l)
  if (l.linger) clearTimeout(l.linger)
  l.linger = null
  for (const stop of l.stop) stop()
  l.stop = []
  if (live.get(l.key) === l) live.delete(l.key)
}

/** The window's server changed: forget the primary scope's answers and cut
 *  off its reads; a workspace still shown reads again, from the new server. */
function onHostSwitch(): void {
  for (const l of [...live.values()]) {
    if (!l.scope.isPrimary) continue
    l.gen++
    l.inflight = false
    l.again = false
    l.missed = false
    if (l.refs === 0) teardown(l)
    else cancelFirst(l)
  }
  drop((k) => k.startsWith('primary|'))
  for (const l of live.values()) {
    if (!l.scope.isPrimary || l.refs === 0) continue
    write(l.key, { status: 'loading', snap: null })
    arm(l)
  }
}

let hostHook: (() => void) | null = null
function hookHostSwitch(): void {
  if (hostHook) return
  try {
    hostHook = onActiveHostChange(onHostSwitch)
  } catch (err) {
    // A test stand-in for the host store may leave it out.
    console.debug('[held-docs] no host switch hook here:', err)
    hostHook = () => {}
  }
}

/** Read one workspace's held docs while subscribed. Returns the unsubscribe. */
export function subscribeHeldDocs(scope: ServerScope, workspace: string, root: string | null): () => void {
  hookHostSwitch()
  const key = heldDocsKey(scope, workspace)
  let l = live.get(key)
  if (l) {
    l.refs++
    l.root = root
    if (l.linger) {
      clearTimeout(l.linger)
      l.linger = null
    }
    const entry = useHeldDocsFeed.getState().entries[key]
    // Back from nobody reading: read if there was never an answer, or the
    // daemon said something changed meanwhile.
    if (l.refs === 1 && (l.missed || !entry || entry.status === 'loading' || entry.status === 'error')) {
      l.missed = false
      if (!entry) write(key, { status: 'loading', snap: null })
      arm(l)
    }
  } else {
    const fresh: Live = { key, scope, workspace, root, refs: 1, gen: 0, inflight: false, again: false, missed: false, linger: null, first: null, stop: [] }
    l = fresh
    live.set(key, fresh)
    write(key, { status: 'loading', snap: null })
    const changed = (): void => {
      if (fresh.refs === 0) {
        fresh.missed = true
        return
      }
      void load(fresh)
    }
    // A test stand-in for the event bus may leave these out: the feed still
    // reads its snapshot once.
    try {
      fresh.stop.push(
        onDocPresenceChanged(scope, (e) => {
          if (!presenceEventIsFor(e, workspace, fresh.root)) return
          const have = useHeldDocsFeed.getState().entries[key]?.snap?.revision
          if (have !== undefined && typeof e.revision === 'number' && e.revision === have) return
          changed()
        }),
      )
      fresh.stop.push(onAppHello(scope, changed))
      fresh.stop.push(onAppResync(scope, changed))
    } catch (err) {
      console.debug('[held-docs] no event bus here:', err)
    }
    arm(fresh)
  }
  const mine = l
  let done = false
  return () => {
    if (done) return
    done = true
    mine.refs--
    if (mine.refs > 0) return
    // Nobody reads it now: no read goes out for it.
    cancelFirst(mine)
    mine.linger = setTimeout(() => {
      mine.linger = null
      if (mine.refs > 0 || live.get(key) !== mine) return
      teardown(mine)
      drop((k) => k === key)
    }, HELD_DOCS_LINGER_MS)
  }
}

/** Test seam: forget every feed and its listeners. */
export function resetHeldDocsFeedForTests(): void {
  for (const l of [...live.values()]) teardown(l)
  live.clear()
  useHeldDocsFeed.setState({ entries: {} })
  firstReadMs = HELD_DOCS_FIRST_READ_MS
}

/** Test seam: the first read's wait (0: at once). Reset by the reset above. */
export function setHeldDocsFirstReadMsForTests(ms: number): void {
  firstReadMs = ms
}
