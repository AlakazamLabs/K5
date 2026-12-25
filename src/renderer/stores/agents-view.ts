// Agents as tiles or as a list: the person's own choice (lib/agents-view.ts
// holds the rules). Its truth is their home server's `view`
// (`/cli/me/homes`, homes-view-v1); this computer keeps the last known
// value (`k2.agentsView.v1`), so the sidebar draws at once on start and
// offline, and never waits for the server. The last press wins.
//
// A home server without homes-view-v1: the choice stays on this computer
// (`localOnly`; Settings says so). Once that server keeps it and holds
// nothing yet, this computer's choice goes to it once.

import { create } from 'zustand'
import { AGENTS_VIEW_UNSET, agentsViewFor, parseAgentsView, type AgentsView } from '@/lib/agents-view'

export const AGENTS_VIEW_STORAGE_KEY = 'k2.agentsView.v1'

/** How the choice reaches the home server (lib/homes-sync wires it). */
export interface AgentsViewLink {
  /** Does the home server keep the choice? */
  supported(): boolean
  send(view: AgentsView): Promise<unknown>
}

interface Saved {
  view: AgentsView
  /** Chosen here and not yet on the home server. */
  unsent: boolean
}

function storage(): Storage | null {
  try {
    return globalThis.localStorage ?? null
  } catch {
    return null
  }
}

function readSaved(): Saved {
  try {
    const raw = storage()?.getItem(AGENTS_VIEW_STORAGE_KEY)
    if (!raw) return { view: AGENTS_VIEW_UNSET, unsent: false }
    const o = JSON.parse(raw) as { view?: unknown; unsent?: unknown }
    return { view: parseAgentsView(o.view), unsent: o.unsent === true }
  } catch {
    return { view: AGENTS_VIEW_UNSET, unsent: false }
  }
}

function writeSaved(s: Saved): void {
  try {
    storage()?.setItem(AGENTS_VIEW_STORAGE_KEY, JSON.stringify(s))
  } catch {
    /* kept in memory */
  }
}

let link: AgentsViewLink | null = null

interface AgentsViewState extends Saved {
  /** The home server can't keep it: on this computer only. */
  localOnly: boolean
  /** The switch: tiles or a list, both views. */
  setTiles(tiles: boolean): void
  /** The home server's `view` from a Homes read (`raw` is the answer). */
  noteServer(raw: unknown): void
}

const initial = readSaved()

export const useAgentsViewStore = create<AgentsViewState>((set, get) => ({
  ...initial,
  localOnly: false,
  setTiles: (tiles) => {
    const view = agentsViewFor(tiles)
    const next = { view, unsent: true }
    writeSaved(next)
    set({ ...next, localOnly: !(link?.supported() ?? false) })
    void sendNow()
  },
  noteServer: (raw) => {
    const supported = link?.supported() ?? false
    if (!supported) {
      set({ localOnly: true })
      return
    }
    const answer = raw && typeof raw === 'object' ? (raw as { view?: unknown }).view : undefined
    if (answer === undefined) return
    const server = parseAgentsView(answer)
    const { view, unsent } = get()
    if (unsent) {
      // Chosen here first: the server holding nothing takes it once; a
      // server that already holds a newer choice from another device wins
      // only when nothing here waits (the last press wins).
      void sendNow()
      return
    }
    writeSaved({ view: server, unsent: false })
    if (server.home !== view.home || server.server !== view.server) set({ view: server, localOnly: false })
    else set({ localOnly: false })
  },
}))

async function sendNow(): Promise<void> {
  if (!link || !link.supported()) return
  const { view } = useAgentsViewStore.getState()
  try {
    await link.send(view)
    const now = useAgentsViewStore.getState()
    // Only if nothing newer was pressed meanwhile.
    if (now.view === view) {
      writeSaved({ view, unsent: false })
      useAgentsViewStore.setState({ unsent: false, localOnly: false })
    }
  } catch {
    /* stays unsent: the next Homes read sends it again */
  }
}

/** lib/homes-sync wires the home server in at start. */
export function linkAgentsView(l: AgentsViewLink | null): void {
  link = l
  if (l && useAgentsViewStore.getState().unsent) void sendNow()
}

/** Another window changed the choice. */
if (typeof window !== 'undefined') {
  window.addEventListener('storage', (e) => {
    if (e.key !== AGENTS_VIEW_STORAGE_KEY) return
    const s = readSaved()
    useAgentsViewStore.setState({ view: s.view, unsent: s.unsent })
  })
}
