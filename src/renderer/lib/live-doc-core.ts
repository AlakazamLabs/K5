// Live docs: whether a file opens in the Live editor, from the daemon.
//
// A file opens live when its multiplayer core is on (Settings → Cores →
// Multiplayer) and that core has a live editor for people (Markdown, Text
// and code). Any other file gets the any-file panel instead, beside its usual
// view (`AnyFileDocPanel`). The daemon decides both by the file's name:
// `GET /cli/docs/cores?path=P` answers `file: {core, on, liveView}`, so no
// file-name rule lives here. It follows `doc_cores_changed` on the same
// server, so a switch flipped anywhere (another window, the CLI, an Admin)
// takes effect in an open tab.
//
// A server that can turn off single kinds of file also answers
// `opensMultiplayer`: whether this file is in multiplayer. Where off is off
// for agents too (`docs-core-types-gate-v1`) that is the one decision: a kind
// turned off closes its sessions as a core does, and an open file leaves with
// it. On a server before that, a file open live stays so for as long as its
// core is on, also across a lost connection; the next opening reads the new
// answer.

import { useCallback, useEffect, useRef, useState } from 'react'
import { daemonCliGet } from '@/lib/daemon-cli'
import type { ServerScope } from '@/kessel/server-scope'
import { onDocCoresChanged } from '@/stores/session-events'

/** The daemon's answer for one file. */
export interface LiveDocCore {
  /** `markdown`, `text` or `any-file`. */
  core: string
  /** The core is on for this server. */
  on: boolean
  /** The core has a live editor for people (Markdown, Text and code). */
  liveView: boolean
  /** Its kind opens in multiplayer. Missing: the server only knows cores. */
  opensMultiplayer?: boolean
}

/** Parse `file` from `GET /cli/docs/cores?path=`; loud on a shape we don't know. */
export function parseLiveDocCore(body: unknown): LiveDocCore {
  const file = body && typeof body === 'object' ? (body as Record<string, unknown>).file : undefined
  if (!file || typeof file !== 'object') throw new Error('docs/cores: no `file` for the path')
  const f = file as Record<string, unknown>
  if (typeof f.core !== 'string' || typeof f.on !== 'boolean' || typeof f.liveView !== 'boolean') {
    throw new Error('docs/cores: `file` is not {core, on, liveView}')
  }
  if (f.opensMultiplayer !== undefined && typeof f.opensMultiplayer !== 'boolean') throw new Error('docs/cores: `opensMultiplayer` is not a yes or no')
  return { core: f.core, on: f.on, liveView: f.liveView, ...(f.opensMultiplayer === undefined ? {} : { opensMultiplayer: f.opensMultiplayer }) }
}

/** Does the server close a file's session when its kind is turned off? */
export function typesGate(scope: Pick<ServerScope, 'serverSupports'>): boolean {
  return scope.serverSupports('docs-core-types-gate-v1')
}

/** Does the file open in multiplayer for a person? `open`: it is open so now,
 *  in this view, on a server whose kinds don't close their sessions. */
export function inMultiplayer(c: LiveDocCore, open = false): boolean {
  return c.on && (open || (c.opensMultiplayer ?? true))
}

/** Whether `path` opens in the Live editor on `scope`'s server. */
export async function fetchLiveDocCore(scope: ServerScope, path: string): Promise<LiveDocCore> {
  return parseLiveDocCore(await daemonCliGet<unknown>(scope, 'docs/cores', { path }))
}

/** Whether a server has the multiplayer switches (and with them the Live
 *  socket, 0.46.7). An older daemon: never live. `docs-live-v1` isn't
 *  asked: it is listed only while a core is on, and the window's feature
 *  list can predate the switch; `cores?path=` says whether the core is on
 *  now, and turning one on starts the docs runtime. */
export function liveDocsAvailable(scope: ServerScope): boolean {
  return scope.serverSupports('docs-cores-v1')
}

export type LiveDocCoreState =
  | { status: 'off' } // today's view: the core is off, has no live editor, or the server can't
  | { status: 'checking' }
  | { status: 'live'; core: string }
  | { status: 'any-file' } // today's view, with the any-file panel beside it
  | { status: 'deck' } // a live deck (the Slides core): its slide previews
  | { status: 'timeline' } // a live timeline (the timeline pack's core): the timeline view watches the file itself
  | { status: 'scene' } // a live 3D scene (the BLEND pack's core): the scene view watches the file itself

/** The timeline pack's core (k2_core docs_cores: .otio live, .fcpxml and .prproj indexed). Its `liveView` is false: that names a live text editor, not the socket. */
export const TIMELINE_CORE = 'timeline'

/** The BLEND pack's core id (`docs/cores` answers `{core: 'blend', on, liveView: false}`; off by default). `liveView` only says a core has a live text editor, so it's not read for a scene. */
export const SCENE_CORE = 'blend'

export function stateFor(c: LiveDocCore, open = false): LiveDocCoreState {
  if (!inMultiplayer(c, open)) return { status: 'off' }
  // A timeline or a 3D scene is watched, not edited, here: its own view, whatever liveView says.
  if (c.core === TIMELINE_CORE) return { status: 'timeline' }
  if (c.core === SCENE_CORE) return { status: 'scene' }
  if (c.liveView) return { status: 'live', core: c.core }
  // Any other file has no live editor but does have the panel. A deck
  // (the Slides core) shows its slide previews. The Board (also no live
  // editor) opens as its own thing.
  if (c.core === 'slides') return { status: 'deck' }
  return c.core === 'any-file' ? { status: 'any-file' } : { status: 'off' }
}

/**
 * The Live view's switch for one open file: `live` while its core is on,
 * `any-file` while the "Any other file" core is on for a file with no live
 * editor, `off` otherwise (and on an error while opening: as today). Re-asks
 * on `doc_cores_changed` and when `epoch` changes (the tab asks again after
 * the socket said the core went off).
 */
export function useLiveDocCore(scope: ServerScope, path: string, epoch = 0): LiveDocCoreState {
  const available = liveDocsAvailable(scope)
  const [state, setState] = useState<LiveDocCoreState>(available ? { status: 'checking' } : { status: 'off' })
  // The file this view has open in multiplayer.
  const open = useRef<{ scope: ServerScope; connection: string; path: string; epoch: number } | null>(null)
  // Each question's number: an answer to an older one, coming after a newer one, is dropped.
  const asked = useRef(0)
  const check = useCallback(
    async (isCurrent: () => boolean) => {
      const mine = ++asked.current
      const latest = (): boolean => isCurrent() && mine === asked.current
      const openHere = (connection: string): boolean => {
        const o = open.current
        return o !== null && o.scope === scope && o.connection === connection && o.path === path
      }
      if (!available || !path) {
        setState({ status: 'off' })
        return
      }
      try {
        const connection = scope.connectionKey
        const c = await fetchLiveDocCore(scope, path)
        if (!latest()) return
        const next = stateFor(c, openHere(connection) && !typesGate(scope))
        open.current = next.status === 'off' ? null : { scope, connection, path, epoch }
        setState(next)
      } catch {
        // No answer is no reason to take an open file away, unless its session
        // just ended (`epoch`): then the usual way, as when it is opened.
        if (latest() && !(openHere(scope.connectionKey) && open.current?.epoch === epoch)) setState({ status: 'off' })
      }
    },
    [scope, path, available, epoch],
  )
  useEffect(() => {
    let current = true
    const isCurrent = () => current
    void check(isCurrent)
    const off = available ? onDocCoresChanged(scope, () => void check(isCurrent)) : () => {}
    return () => {
      current = false
      off()
    }
  }, [scope, check, available, epoch])
  return state
}
