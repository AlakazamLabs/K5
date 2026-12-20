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
//     resync: frames may have been missed while it was down.
// Fetches never overlap: one asked for while another is in flight runs once
// that one lands. The first read waits a moment (HELD_DOCS_FIRST_READ_MS), so
// it never queues in front of what a workspace switch needs to draw (a remote
// server takes four requests at a time); an event or a reconnect before then
// reads at once. When the last subscriber goes, the listeners stay a few
// seconds, so a tab bar that remounts (a column added or removed) doesn't
// fetch again.

import { create } from 'zustand'
import type { ServerScope } from '@/kessel/server-scope'
import { httpStatusOf } from '@/lib/daemon-http-error'
import type { HeldDocsSnapshot } from '@/lib/held-docs/held-docs'
import { fetchHeldDocs } from '@/lib/held-docs/held-docs-source'
import { onAppHello, onAppResync, onDocPresenceChanged } from '@/stores/session-events'

export interface HeldDocsEntry {
  /** `unsupported`: the server has no held-docs route (an older daemon). */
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
  refs: number
  inflight: boolean
  again: boolean
  linger: ReturnType<typeof setTimeout> | null
  first: ReturnType<typeof setTimeout> | null
  stop: Array<() => void>
}

const live = new Map<string, Live>()

function write(key: string, entry: HeldDocsEntry): void {
  useHeldDocsFeed.setState((s) => ({ entries: { ...s.entries, [key]: entry } }))
}

async function load(key: string, scope: ServerScope, workspace: string): Promise<void> {
  const l = live.get(key)
  if (!l) return
  if (l.inflight) {
    l.again = true
    return
  }
  l.inflight = true
  try {
    const snap = await fetchHeldDocs(scope, workspace)
    if (live.get(key) === l) write(key, { status: 'ready', snap })
  } catch (err) {
    if (live.get(key) === l) {
      const prev = useHeldDocsFeed.getState().entries[key]
      // A 404 is a server without the route; anything else keeps what we had.
      write(key, httpStatusOf(err) === 404 ? { status: 'unsupported', snap: null } : { status: prev?.snap ? 'ready' : 'error', snap: prev?.snap ?? null })
    }
  } finally {
    l.inflight = false
    if (l.again && live.get(key) === l) {
      l.again = false
      void load(key, scope, workspace)
    }
  }
}

/** Refetch now (an event, a reconnect). */
export function refreshHeldDocs(scope: ServerScope, workspace: string): void {
  void load(heldDocsKey(scope, workspace), scope, workspace)
}

/** Does a `doc_presence_changed` frame name this workspace? By `projectId`
 *  (the id the route takes), else by its folder (`workspace`). */
export function presenceEventIsFor(e: { projectId?: string; workspace?: string }, workspace: string, root: string | null): boolean {
  if (e.projectId) return e.projectId === workspace
  if (!e.workspace) return true
  const trim = (p: string): string => p.replace(/\/+$/, '')
  return e.workspace === workspace || (root !== null && trim(e.workspace) === trim(root))
}

/** Read one workspace's held docs while subscribed. Returns the unsubscribe. */
export function subscribeHeldDocs(scope: ServerScope, workspace: string, root: string | null): () => void {
  const key = heldDocsKey(scope, workspace)
  let l = live.get(key)
  if (l) {
    l.refs++
    if (l.linger) {
      clearTimeout(l.linger)
      l.linger = null
    }
  } else {
    const fresh: Live = { refs: 1, inflight: false, again: false, linger: null, first: null, stop: [] }
    l = fresh
    live.set(key, fresh)
    if (!useHeldDocsFeed.getState().entries[key]) write(key, { status: 'loading', snap: null })
    const refetch = (): void => {
      if (fresh.first) {
        clearTimeout(fresh.first)
        fresh.first = null
      }
      void load(key, scope, workspace)
    }
    // A test stand-in for the event bus may leave these out: the feed still
    // reads its snapshot once.
    try {
      fresh.stop.push(
        onDocPresenceChanged(scope, (e) => {
          if (!presenceEventIsFor(e, workspace, root)) return
          const have = useHeldDocsFeed.getState().entries[key]?.snap?.revision
          if (have !== undefined && typeof e.revision === 'number' && e.revision === have) return
          refetch()
        }),
      )
      fresh.stop.push(onAppHello(scope, refetch))
      fresh.stop.push(onAppResync(scope, refetch))
    } catch (err) {
      console.debug('[held-docs] no event bus here:', err)
    }
    if (firstReadMs <= 0) refetch()
    else fresh.first = setTimeout(refetch, firstReadMs)
  }
  const mine = l
  let done = false
  return () => {
    if (done) return
    done = true
    mine.refs--
    if (mine.refs > 0) return
    mine.linger = setTimeout(() => {
      if (mine.refs > 0 || live.get(key) !== mine) return
      if (mine.first) clearTimeout(mine.first)
      for (const stop of mine.stop) stop()
      live.delete(key)
    }, HELD_DOCS_LINGER_MS)
  }
}

/** Test seam: forget every feed and its listeners. */
export function resetHeldDocsFeedForTests(): void {
  for (const l of live.values()) {
    if (l.linger) clearTimeout(l.linger)
    if (l.first) clearTimeout(l.first)
    for (const stop of l.stop) stop()
  }
  live.clear()
  useHeldDocsFeed.setState({ entries: {} })
  firstReadMs = HELD_DOCS_FIRST_READ_MS
}

/** Test seam: the first read's wait (0: at once). Reset by the reset above. */
export function setHeldDocsFirstReadMsForTests(ms: number): void {
  firstReadMs = ms
}
