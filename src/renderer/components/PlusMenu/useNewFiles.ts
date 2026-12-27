// The + panel's New file column: which kinds can be made here, whether each
// opens in multiplayer, and making one.
//
//   - A room that can't write files here (view-only, or a login whose
//     writes the room refuses) has no column at all: never a row that does
//     nothing.
//   - A kind shows only where its routes are allowed for this room (the
//     same route checks every write goes through); Board also needs the
//     server to list board files, and the desktop app.
//   - The people mark: with the server's file-types feature, by the type's
//     own switch and its core's; without it, by the core's switch alone;
//     unknown (loading, failed, no cores on this server): no mark. The cores
//     come from the multiplayer switches' hook, read again on every change.
//   - A pick makes a blank file in the folder new tabs start in and opens it
//     in this window. While it's made the row is busy and can't be pressed
//     again; a failure says what went wrong beside the row and the panel
//     stays open; on success the panel closes. Closed meanwhile (Esc, a
//     click outside), the file is still made and opened, and a failure says
//     the same words as an error toast. If the window has gone to another
//     workspace or server by then, no tab opens and a toast says where the
//     file is.
//   - The server, the workspace and the folder are the ones at the press
//     (the one press of this opening, lib/press.ts), also for a pick that
//     waits: every read and write goes to the press's server, and once the
//     press says something changed (the window went to another server,
//     sign-in or workspace, or the room closed) nothing more is asked and
//     the maker stops with the sentence for it.
//   - A kind that can be shown only while its core is on (no other editor
//     here): no row on a server without the cores, or without that core.
//     Core off: the row is greyed but pickable and a pick makes nothing; it
//     says the core is off, with "Turn on in Settings" for an owner or admin
//     of the window's own server (another server's: where to turn it on).
//     Cores still loading: the pick waits for them (busy); they come back
//     without that core: the row stays while it says so. Cores couldn't be
//     read: made, as any other kind. A room that writes no files never asks
//     for the cores.

import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import type { Room } from '@/stores/room'
import { scopeMayWrite, type ServerScope } from '@/kessel/server-scope'
import { DOC_KINDS, coreMissingLine, coreOffLine, docKind, opensMultiplayer, type DocKind } from '@/lib/doc-kinds'
import { fetchDocCores, type DocCores } from '@/components/Settings/sections/multiplayer-cores-api'
import { makeBlankFile } from '@/lib/blank-file'
import type { Press } from '@/lib/press'
import { untitledNamesInUse } from '@/lib/untitled-file'
import { useToastStore } from '@/stores/toast'
import { useDocCoreSwitches } from '@/components/Settings/sections/useDocCoreSwitches'
import type { PlusEntry, PlusMenuInput } from './plus-menu-model'
import { kindAvailable } from './kind-available'

export { kindAvailable }

/** Does this room write files at all, on this server? */
export function roomWritesFiles(on: { scope: ServerScope; readOnly: boolean }): boolean {
  return !on.readOnly && on.scope.serverSupports('untitled-files') && scopeMayWrite(on.scope, 'fs/create-untitled')
}

export interface NewFiles {
  /** The column's input, or null: no column. */
  newFiles: PlusMenuInput['newFiles']
  /** The row whose file is being made. */
  busy: string | null
  /** What went wrong with the last pick, beside its row. */
  failure: { id: string; message: string } | null
  /** A pick on a kind whose core is off: what to say beside its row, and
   *  whether this person may turn the core on. */
  notice: { id: string; message: string; canTurnOn: boolean } | null
  /** Settings → Multiplayer may be offered: the window's own server (Settings
   *  opens that one) and a person who may change its switches. */
  settingsOffered: boolean
  make(entry: PlusEntry): Promise<void>
  /** The failed pick again, with the same press: made, or (something changed
   *  since) the sentence for what changed. Nothing without a failure. */
  retry(): Promise<void>
}

/** A kind's core on this server: on, off, not known yet, or couldn't be read.
 *  A kind that doesn't need its core is always `on`. */
export type CoreState = 'on' | 'off' | 'missing' | 'unknown' | 'unread'

export function coreStateOf(kind: DocKind, cores: DocCores | null, loadFailed: boolean, opts: { typesGate?: boolean } = {}): CoreState {
  if (!kind.needsCore) return 'on'
  if (!cores) return loadFailed ? 'unread' : 'unknown'
  const core = cores.cores.find((c) => c.id === kind.fileType.core)
  if (!core) return 'missing'
  if (!core.on) return 'off'
  // On a server where a type that's off is off for everyone: its own switch too.
  if (opts.typesGate) {
    const type = core.types?.find((t) => t.id === kind.fileType.type)
    if (type && !type.on) return 'off'
  }
  return 'on'
}

/** A pick: its row, its kind, and the opening's press (where it goes). */
interface PlusPick {
  entry: PlusEntry
  kind: DocKind
  press: Press
}

/** The same, also without a row: a kind's own first type. */
type MadeAt = Pick<PlusPick, 'kind' | 'press'> & { entry?: PlusEntry }

function takenIn(room: Room): string[] {
  const { tabs, extraGroups } = room.tabs.getState()
  return untitledNamesInUse([...tabs, ...extraGroups.flatMap((g) => g.tabs)])
}

/** Make it for the press (the maker checks the press before each request). */
function makeFor(room: Room, pick: MadeAt): ReturnType<typeof makeBlankFile> {
  return makeBlankFile(room, pick.kind, { press: pick.press, taken: takenIn(room), extension: pick.entry?.make?.extension })
}

/** Say what a finished pick did once the panel is gone: a made file's note,
 *  or what went wrong, as a toast. */
function toastOutcome(out: Awaited<ReturnType<typeof makeBlankFile>>): void {
  if (out.ok) {
    if (out.told) useToastStore.getState().addToast(out.told, 'info')
  } else useToastStore.getState().addToast(out.message, 'error')
}

/** A pick that was waiting for the cores when the panel closed: it goes on
 *  without the panel. It reads the cores itself; on, the file is made and
 *  opened as any; off, the off sentence comes as a toast and nothing is made. */
async function finishAfterClose(room: Room, pick: MadeAt, elsewhere: string | undefined): Promise<void> {
  // Something changed already: ask nothing; the maker says what stopped it.
  if (pick.press.gone()) return toastOutcome(await makeFor(room, pick))
  let cores: DocCores | null = null
  let failed = false
  try {
    cores = await fetchDocCores(pick.press.scope)
  } catch {
    failed = true
  }
  // Changed during the read (also there and back): these cores may not be
  // the press's server's as it is now; the maker stops.
  const state = pick.press.gone() ? 'on' : coreStateOf(pick.kind, cores, failed, { typesGate: pick.press.scope.serverSupports('docs-core-types-gate-v1') })
  if (state === 'missing') return void useToastStore.getState().addToast(coreMissingLine(pick.kind), 'info')
  if (state === 'off') {
    useToastStore.getState().addToast(coreOffLine(pick.kind, cores?.canChange === true, { elsewhere }), 'info')
    return
  }
  toastOutcome(await makeFor(room, pick))
}

/** A new file of `kind` without the panel (a pinned app in Desktop mode): made
 *  and opened as from its row, and what goes wrong, or is off, as a toast. */
export async function makeNewFile(room: Room, kind: DocKind, press: Press): Promise<void> {
  if (!kind.needsCore) return toastOutcome(await makeFor(room, { kind, press }))
  await finishAfterClose(room, { kind, press }, room.isPrimary ? undefined : press.label)
}

/** The New file column for the opening `press`: what it reads and makes is
 *  on the press's server; the room is only where its tabs are. */
export function useNewFiles(room: Room, press: Press, onMade: () => void, kinds: readonly DocKind[] = DOC_KINDS): NewFiles {
  const scope = press.scope
  const coresOn = scope.serverSupports('docs-cores-v1')
  const typesFeature = scope.serverSupports('docs-core-types-v1')
  const typesGate = scope.serverSupports('docs-core-types-gate-v1')
  const writes = roomWritesFiles({ scope, readOnly: room.readOnly })
  // Read on the press's server; hear its switches change where its events
  // come: the room's own scope (the window's server's come to the window's).
  const { data, loadError } = useDocCoreSwitches(scope, { enabled: coresOn && writes, listenOn: room.scope })
  const loadFailed = loadError !== null && loadError !== undefined
  const [notice, setNotice] = useState<NewFiles['notice']>(null)
  const available = useMemo(
    () =>
      writes
        ? kinds.filter(
            (k) =>
              kindAvailable({ scope }, k) &&
              // No editor for it here: no row, but one that just said so stays while it says it.
              (!k.needsCore || (coresOn && (coreStateOf(k, data, loadFailed, { typesGate }) !== 'missing' || notice?.id === `new:${k.id}`))),
          )
        : [],
    [writes, kinds, scope, coresOn, data, loadFailed, notice, typesGate],
  )
  const canChange = data?.canChange === true
  // Settings opens the window's own server: offer it only for that one.
  const settingsHere = room.isPrimary === true
  const settingsOffered = canChange && settingsHere
  /** The server's name for the off line, when Settings here doesn't open it. */
  const elsewhere = settingsHere ? undefined : press.label
  const newFiles = useMemo<PlusMenuInput['newFiles']>(
    () =>
      writes
        ? {
            kinds: available,
            multiplayer: (k: DocKind) => opensMultiplayer(k, coresOn ? data : null, typesFeature),
            coreOff: (k: DocKind) => (coreStateOf(k, data, loadFailed, { typesGate }) === 'off' ? coreOffLine(k, canChange, { elsewhere }) : null),
          }
        : null,
    [writes, available, coresOn, data, typesFeature, typesGate, loadFailed, canChange, elsewhere],
  )
  const [busy, setBusy] = useState<string | null>(null)
  const busyRef = useRef(false)
  const [failure, setFailure] = useState<{ id: string; message: string } | null>(null)
  /** The row whose file couldn't be made, for "Try again". */
  const failedPick = useRef<PlusEntry | null>(null)
  /** A pick waiting for the cores, made (or told) once they're known. */
  const waiting = useRef<PlusPick | null>(null)
  const latest = useRef({ data, loadFailed, canChange, settingsOffered, elsewhere, typesGate })
  latest.current = { data, loadFailed, canChange, settingsOffered, elsewhere, typesGate }
  const shown = useRef(true)
  useEffect(() => {
    shown.current = true
    return () => {
      shown.current = false
      // Closed while a pick waited for the cores: it goes on without the panel.
      const pick = waiting.current
      waiting.current = null
      if (pick) void finishAfterClose(room, pick, latest.current.elsewhere)
    }
  }, [room])

  /** Make it, or say its core is off; wait for the cores while they're unknown. */
  const go = useCallback(
    async (pick: PlusPick) => {
      const { entry, kind, press: at } = pick
      const { data: cores, loadFailed: failed, canChange: may, settingsOffered: offered, elsewhere: away, typesGate: gate } = latest.current
      // Elsewhere by now: these cores aren't that server's, and the maker stops.
      const state = at.gone() ? 'on' : coreStateOf(kind, cores, failed, { typesGate: gate })
      if (state === 'unknown') {
        waiting.current = pick
        return
      }
      waiting.current = null
      if (state === 'off' || state === 'missing') {
        busyRef.current = false
        setBusy(null)
        if (state === 'missing') setNotice({ id: entry.id, message: coreMissingLine(kind), canTurnOn: false })
        else setNotice({ id: entry.id, message: coreOffLine(kind, may, { elsewhere: away }), canTurnOn: offered })
        return
      }
      try {
        const out = await makeFor(room, pick)
        if (out.ok) {
          if (out.told) useToastStore.getState().addToast(out.told, 'info')
          if (shown.current) onMade()
        } else if (shown.current) {
          failedPick.current = entry
          setFailure({ id: entry.id, message: out.message })
        }
        // The panel is gone: nobody would see the line beside the row.
        else toastOutcome(out)
      } finally {
        busyRef.current = false
        setBusy(null)
      }
    },
    [room, onMade],
  )

  const make = useCallback(
    async (entry: PlusEntry) => {
      const kind = entry.make ? docKind(entry.make.kindId, kinds) : undefined
      if (!entry.make || !kind || busyRef.current) return
      busyRef.current = true
      setBusy(entry.id)
      setFailure(null)
      setNotice(null)
      await go({ entry, kind, press })
    },
    [kinds, go, press],
  )

  // The cores came in (or couldn't be read): a pick that waited goes on.
  useEffect(() => {
    if (waiting.current && (data || loadFailed)) void go(waiting.current)
  }, [data, loadFailed, go])

  const retry = useCallback(async () => {
    const entry = failedPick.current
    if (entry) await make(entry)
  }, [make])

  return { newFiles, busy, failure, notice, settingsOffered, make, retry }
}
