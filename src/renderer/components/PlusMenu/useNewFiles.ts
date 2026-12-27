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
//   - The server, the workspace and the folder are the ones at the press,
//     also for a pick that waits.
//   - A kind that can be shown only while its core is on (no other editor
//     here): no row on a server without the cores, or without that core.
//     Core off: the row is greyed but pickable and a pick makes nothing; it
//     says the core is off, with "Turn on in Settings" for an owner or admin.
//     Cores still loading: the pick waits for them (busy). Cores couldn't
//     be read: made, as any other kind.

import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import type { Room } from '@/stores/room'
import { reportedSupports, scopeMayWrite } from '@/kessel/server-scope'
import { isWebClient } from '@/lib/is-web'
import { DOC_KINDS, coreOffLine, docKind, opensMultiplayer, type DocKind } from '@/lib/doc-kinds'
import { fetchDocCores, type DocCores } from '@/components/Settings/sections/multiplayer-cores-api'
import { makeBlankFile, pinPress, type BlankFileTarget, type Press } from '@/lib/blank-file'
import { untitledNamesInUse } from '@/lib/untitled-file'
import { useToastStore } from '@/stores/toast'
import { useDocCoreSwitches } from '@/components/Settings/sections/useDocCoreSwitches'
import type { PlusEntry, PlusMenuInput } from './plus-menu-model'
import type { PlusTarget } from './plus-menu-actions'

/** Can a blank file of `kind` be made in this room? */
export function kindAvailable(room: Room, kind: DocKind): boolean {
  const make = kind.make
  if (!make || !room.scope.serverSupports('untitled-files')) return false
  if ('board' in make) return !isWebClient() && reportedSupports(room.scope.hostKey, 'board-file-v1') && scopeMayWrite(room.scope, 'board/file/create')
  if (!scopeMayWrite(room.scope, 'fs/untitled-name')) return false
  if ('binaryTemplate' in make) return scopeMayWrite(room.scope, 'fs/upload-binary')
  return scopeMayWrite(room.scope, 'fs/create-untitled')
}

/** Does this room write files at all? */
export function roomWritesFiles(room: Room): boolean {
  return !room.readOnly && room.scope.serverSupports('untitled-files') && scopeMayWrite(room.scope, 'fs/create-untitled')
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
}

/** A kind's core on this server: on, off, not known yet, or couldn't be read.
 *  A kind that doesn't need its core is always `on`. */
export type CoreState = 'on' | 'off' | 'missing' | 'unknown' | 'unread'

export function coreStateOf(kind: DocKind, cores: DocCores | null, loadFailed: boolean): CoreState {
  if (!kind.needsCore) return 'on'
  if (!cores) return loadFailed ? 'unread' : 'unknown'
  const core = cores.cores.find((c) => c.id === kind.fileType.core)
  if (!core) return 'missing'
  return core.on ? 'on' : 'off'
}

/** A pick: its row, its kind, and where it goes, all as at the press. */
interface PlusPick {
  entry: PlusEntry
  kind: DocKind
  where: BlankFileTarget & { press: Press }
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
async function finishAfterClose(room: Room, pick: PlusPick): Promise<void> {
  let cores: DocCores | null = null
  let failed = false
  try {
    cores = await fetchDocCores(room.scope)
  } catch {
    failed = true
  }
  const state = pick.where.press.gone() ? 'on' : coreStateOf(pick.kind, cores, failed)
  if (state === 'off' || state === 'missing') {
    useToastStore.getState().addToast(coreOffLine(pick.kind, cores?.canChange === true), 'info')
    return
  }
  const { tabs, extraGroups } = room.tabs.getState()
  const taken = untitledNamesInUse([...tabs, ...extraGroups.flatMap((g) => g.tabs)])
  toastOutcome(await makeBlankFile(room, pick.kind, { ...pick.where, taken, extension: pick.entry.make?.extension }))
}

export function useNewFiles(room: Room, target: PlusTarget, onMade: () => void, kinds: readonly DocKind[] = DOC_KINDS): NewFiles {
  const coresOn = room.scope.serverSupports('docs-cores-v1')
  const typesFeature = room.scope.serverSupports('docs-core-types-v1')
  const { data, loadError } = useDocCoreSwitches(room.scope, { enabled: coresOn })
  const loadFailed = loadError !== null && loadError !== undefined
  const writes = roomWritesFiles(room)
  const available = useMemo(
    () =>
      writes
        ? kinds.filter((k) => kindAvailable(room, k) && (!k.needsCore || (coresOn && coreStateOf(k, data, loadFailed) !== 'missing')))
        : [],
    [writes, kinds, room, coresOn, data, loadFailed],
  )
  const canChange = data?.canChange === true
  // Settings opens the window's own server: offer it only for that one.
  const settingsOffered = canChange && room.isPrimary === true
  const newFiles = useMemo<PlusMenuInput['newFiles']>(
    () =>
      writes
        ? {
            kinds: available,
            multiplayer: (k: DocKind) => opensMultiplayer(k, coresOn ? data : null, typesFeature),
            coreOff: (k: DocKind) => (coreStateOf(k, data, loadFailed) === 'off' ? coreOffLine(k, canChange) : null),
          }
        : null,
    [writes, available, coresOn, data, typesFeature, loadFailed, canChange],
  )
  const [busy, setBusy] = useState<string | null>(null)
  const busyRef = useRef(false)
  const [failure, setFailure] = useState<{ id: string; message: string } | null>(null)
  const [notice, setNotice] = useState<NewFiles['notice']>(null)
  /** A pick waiting for the cores, made (or told) once they're known. */
  const waiting = useRef<PlusPick | null>(null)
  const latest = useRef({ data, loadFailed, canChange, settingsOffered })
  latest.current = { data, loadFailed, canChange, settingsOffered }
  const shown = useRef(true)
  useEffect(() => {
    shown.current = true
    return () => {
      shown.current = false
      // Closed while a pick waited for the cores: it goes on without the panel.
      const pick = waiting.current
      waiting.current = null
      if (pick) void finishAfterClose(room, pick)
    }
  }, [room])

  /** Make it, or say its core is off; wait for the cores while they're unknown. */
  const go = useCallback(
    async (pick: PlusPick) => {
      const { entry, kind, where } = pick
      const { data: cores, loadFailed: failed, canChange: may, settingsOffered: offered } = latest.current
      // Elsewhere by now: these cores aren't that server's, and the maker stops.
      const state = where.press.gone() ? 'on' : coreStateOf(kind, cores, failed)
      if (state === 'unknown') {
        waiting.current = pick
        return
      }
      waiting.current = null
      if (state === 'off' || state === 'missing') {
        busyRef.current = false
        setBusy(null)
        setNotice({ id: entry.id, message: coreOffLine(kind, may), canTurnOn: offered })
        return
      }
      try {
        const { tabs, extraGroups } = room.tabs.getState()
        const taken = untitledNamesInUse([...tabs, ...extraGroups.flatMap((g) => g.tabs)])
        const out = await makeBlankFile(room, kind, { ...where, taken, extension: entry.make?.extension })
        if (out.ok) {
          if (out.told) useToastStore.getState().addToast(out.told, 'info')
          if (shown.current) onMade()
        } else if (shown.current) setFailure({ id: entry.id, message: out.message })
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
      await go({ entry, kind, where: { dir: target.cwd, group: target.group, press: pinPress(room) } })
    },
    [kinds, go, room, target],
  )

  // The cores came in (or couldn't be read): a pick that waited goes on.
  useEffect(() => {
    if (waiting.current && (data || loadFailed)) void go(waiting.current)
  }, [data, loadFailed, go])

  return { newFiles, busy, failure, notice, settingsOffered, make }
}
