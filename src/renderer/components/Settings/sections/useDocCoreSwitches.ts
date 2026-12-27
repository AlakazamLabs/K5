// The multiplayer switches' logic, shared by Settings → Multiplayer and the
// tab bar's + panel: read the cores for a server (with a retry, and again on
// every `doc_cores_changed`), flip one core or several behind one switch,
// ask before turning off while files are open live, and say what a flip did.
// The caller passes the scope: Settings the window's server, the + panel its
// room's. The window's scope is one object whose server changes in place, so
// everything here belongs to one login on one server: after a switch, or once
// someone else signs in there, nothing of the last one is kept, a late answer
// is dropped, and a question asked before writes nothing after.

import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react'
import type { ServerScope } from '@/kessel/server-scope'
import { onDocCoresChanged } from '@/stores/session-events'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { isHostSwitchedError } from '@/lib/daemon-cli'
import { onSignInMark, signInMark } from '@/lib/press'
import {
  fetchDocCores,
  plainCore,
  setDocCores,
  setMultiplayer,
  sumOpen,
  turnOffGroupTitle,
  turnOffMessage,
  turnOffTitle,
  type DocCore,
  type DocCoreOpen,
  type DocCores,
  type DocCoresReport,
  type MultiplayerWrite,
} from './multiplayer-cores-api'
import { useActionNote } from './ActionNote'
import { writeFor, type AppPart, type MultiplayerApp } from './multiplayer-apps'

/** A switch's flip: done (the write landed, with what it did when the
 *  answer said), cancelled (nothing to do, or the person said no in the
 *  dialog), or the error the write threw. */
export type FlipResult =
  | { ok: true; report?: DocCoresReport | null }
  | { ok: false; cancelled: true }
  | { ok: false; cancelled: false; err: unknown }

/** Several cores behind one switch: on only when every one of them is on. */
export function groupOn(cores: readonly DocCore[]): boolean {
  return cores.length > 0 && cores.every((c) => c.on)
}

/** The cores of `ids` this server has, in the order given. */
export function coresOf(data: DocCores | null, ids: readonly string[]): DocCore[] {
  if (!data) return []
  return ids.map((id) => data.cores.find((c) => c.id === id)).filter((c): c is DocCore => c !== undefined)
}

/** The busy key of a group flip. */
export function groupKey(ids: readonly string[]): string {
  return ids.join('+')
}

/** The busy key of an app's switch, or of one of its parts. */
export function partKey(appId: string, part?: AppPart): string {
  return part ? `${appId}/${part.core}/${part.type ?? (part.boardFiles ? 'files' : '')}` : appId
}

/** What a write closes, open now: each core it turns off, and each type it
 *  turns off that is on now under a core that stays on. */
export function closingOpen(cores: readonly DocCore[], w: MultiplayerWrite): DocCoreOpen[] {
  return cores.flatMap((c) => {
    if (w.cores?.[c.id] === false) return c.on ? [c.open] : []
    const off = w.typesOff?.[c.id]
    if (!off || !c.on || !c.types) return []
    return c.types.filter((t) => t.on && off.includes(t.id) && t.open).map((t) => t.open!)
  })
}

export interface DocCoreSwitches {
  data: DocCores | null
  loadError: unknown
  /** The key of the write in flight: a core id, a group key, or a caller's own. */
  busy: string | null
  retrying: boolean
  load: () => Promise<void>
  retry: () => void
  /** Run one write under `key` (the caller's own switches): busy while it
   *  runs, a fresh read after. */
  write: (key: string, run: () => Promise<DocCoresReport | null | void>) => Promise<FlipResult>
  /** Flip one core. */
  flip: (core: DocCore) => Promise<FlipResult>
  /** Flip several cores behind one switch in one write. `sentence` names
   *  them inside the question ("CAD and 3D files"). */
  flipGroup: (ids: readonly string[], sentence: string) => Promise<FlipResult>
  /** Turn parts of an app on or off, in one write (multiplayer-apps.ts `writeFor`). */
  setParts: (app: MultiplayerApp, parts: readonly AppPart[], on: boolean, key: string) => Promise<FlipResult>
}

/** Which server, and where its sign-ins stand (`signInMark`, the one place
 *  that knows them, pinned servers too): another server, a sign-out, or a
 *  person's own new sign-in, even the same person's (their role may be
 *  another now), each read again. A token refreshed for the same person
 *  changes nothing. */
const shownFor = (scope: ServerScope): string => signInMark(scope)

/** `listenOn`: the scope whose events say a switch changed, when it isn't
 *  `scope` itself (a scope pinned to the window's own server reads there,
 *  but that server's events come to the window's own scope).
 *  `enabled: false` (a server without the cores) reads nothing and listens
 *  to nothing. */
export function useDocCoreSwitches(scope: ServerScope, opts: { enabled?: boolean; listenOn?: ServerScope } = {}): DocCoreSwitches {
  const enabled = opts.enabled !== false
  const listenOn = opts.listenOn ?? scope
  const login = useSyncExternalStore(onSignInMark, () => shownFor(scope))
  /** The last read, and the login it was for. */
  const [read, setRead] = useState<{ of: string; data: DocCores | null; error: unknown } | null>(null)
  const [writing, setWriting] = useState<{ of: string; key: string } | null>(null)
  const [retrying, setRetrying] = useState(false)
  const shown = enabled && read?.of === login ? read : null
  const data = shown?.data ?? null
  const loadError = shown?.error ?? null
  const busy = writing && writing.of === login ? writing.key : null
  const request = useRef(0)

  const load = useCallback(async () => {
    const mine = ++request.current
    const of = shownFor(scope)
    try {
      const data = await fetchDocCores(scope)
      if (mine === request.current) setRead({ of, data, error: null })
    } catch (err) {
      // The window switched servers mid-read: the next server's read lands.
      if (mine !== request.current || isHostSwitchedError(err)) return
      setRead((was) => ({ of, data: was?.of === of ? was.data : null, error: err ?? new Error('unknown') }))
    }
  }, [scope])

  const retry = useCallback(() => {
    setRetrying(true)
    void load().finally(() => setRetrying(false))
  }, [load])

  useEffect(() => {
    if (!enabled) return
    void load()
    return () => {
      request.current++
      setRead(null)
    }
  }, [enabled, login, load])

  // Another person (or `k5 doc cores`) flipped a core or a type on this server.
  useEffect(() => (enabled ? onDocCoresChanged(listenOn, () => void load()) : undefined), [enabled, listenOn, load])

  const write = useCallback(
    async (key: string, run: () => Promise<DocCoresReport | null | void>): Promise<FlipResult> => {
      const mine = { of: shownFor(scope), key }
      setWriting(mine)
      let out: FlipResult = { ok: true }
      try {
        out = { ok: true, report: (await run()) ?? null }
      } catch (err) {
        out = { ok: false, cancelled: false, err }
      } finally {
        setWriting((now) => (now === mine ? null : now))
      }
      // Another server or login by now: its own read is on its way.
      if (shownFor(scope) === mine.of) await load()
      return out
    },
    [load, scope],
  )

  const flipCores = useCallback(
    async (cores: DocCore[], key: string, title: string): Promise<FlipResult> => {
      if (!data?.canChange || busy || cores.length === 0) return { ok: false, cancelled: true }
      const next = !groupOn(cores)
      const asked = shownFor(scope)
      const open = sumOpen(cores.map((c) => c.open))
      if (!next && open.files > 0) {
        const yes = await useConfirmDialogStore.getState().confirm({
          title,
          message: turnOffMessage(open),
          confirmLabel: 'Turn off',
          destructive: true,
        })
        if (!yes || shownFor(scope) !== asked) return { ok: false, cancelled: true }
      }
      return write(key, () =>
        setDocCores(
          cores.map((c) => c.id),
          next,
          scope,
        ),
      )
    },
    [busy, data, scope, write],
  )

  const flip = useCallback((core: DocCore) => flipCores([core], core.id, turnOffTitle(core)), [flipCores])

  const flipGroup = useCallback(
    (ids: readonly string[], sentence: string) => flipCores(coresOf(data, ids), groupKey(ids), turnOffGroupTitle(sentence)),
    [data, flipCores],
  )

  const setParts = useCallback(
    async (app: MultiplayerApp, parts: readonly AppPart[], on: boolean, key: string): Promise<FlipResult> => {
      if (!data?.canChange || busy || parts.length === 0) return { ok: false, cancelled: true }
      const w = writeFor(app, parts, on)
      // Asked for this login on this server: a yes given after either changed writes nothing.
      const asked = shownFor(scope)
      // Off closes the files: of a whole core turned off, and of each type
      // turned off now (a type closes its sessions as a core does). Only
      // those are asked about.
      const open = sumOpen(closingOpen(app.cores, w))
      if (open.files > 0) {
        // Named as the switch that was clicked: one kind of several, or the app.
        const title = turnOffGroupTitle(parts.length === 1 && app.parts.length > 1 ? parts[0].name : app.name)
        const yes = await useConfirmDialogStore.getState().confirm({ title, message: turnOffMessage(open), confirmLabel: 'Turn off', destructive: true })
        if (!yes || shownFor(scope) !== asked) return { ok: false, cancelled: true }
      }
      return write(key, () => setMultiplayer(w, scope))
    },
    [busy, data, scope, write],
  )

  return { data, loadError, busy, retrying, load, retry, write, flip, flipGroup, setParts }
}

/** Run a flip and say what it did: `note` holds the line to show near the
 *  switch until the next flip (an ok line fades). */
export function useFlipNote(): {
  note: ReturnType<typeof useActionNote>['note']
  run: (flip: () => Promise<FlipResult>, ok: string, fail: string) => Promise<FlipResult>
} {
  const { note, clear, done, failed } = useActionNote()
  const run = useCallback(
    async (flip: () => Promise<FlipResult>, ok: string, fail: string) => {
      clear()
      const r = await flip()
      if (r.ok) done(ok)
      else if (!r.cancelled) failed(fail, r.err)
      return r
    },
    [clear, done, failed],
  )
  return { note, run }
}

/** What a core's flip says it did, or that it failed, by the core's state
 *  before the click. */
export function coreFlipLines(core: DocCore): { ok: string; fail: string } {
  if (core.view === 'garden') {
    return core.on
      ? { ok: 'Boards are off. Your boards are kept.', fail: 'Couldn’t turn off boards. They’re still on.' }
      : { ok: 'Boards are on for everyone on this server.', fail: 'Couldn’t turn on boards. They’re still off.' }
  }
  return kindFlipLines(plainCore(core).sentence, core.on)
}

/** The same words for a kind of file in a sentence ("text and code files"),
 *  on or off before the click. */
export function kindFlipLines(kind: string, wasOn: boolean): { ok: string; fail: string } {
  return wasOn
    ? { ok: `Multiplayer is off for ${kind}. They open the usual way.`, fail: `Couldn’t turn off multiplayer for ${kind}. It’s still on.` }
    : { ok: `Multiplayer is on for ${kind}, for everyone on this server.`, fail: `Couldn’t turn on multiplayer for ${kind}. It’s still off.` }
}
