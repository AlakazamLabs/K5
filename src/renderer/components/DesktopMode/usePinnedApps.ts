// A pinned app that has no window: what a click opens, and whether it can
// here. The answers are the + menu's own: the same gates, the same words, the
// same maker for a new file.
//
//   - Not offered in the + menu here (no device on this server, no editor
//     for it): not shown until it has a window.
//   - Offered but off (a kind whose core is off, no changes to review): grey,
//     with the + menu's reason as its tip; a click asks again, and says it or
//     opens one.
//   - Otherwise a click opens a new one, where the + would.

import { useEffect, useRef, useState, useSyncExternalStore } from 'react'
import type { Room } from '@/stores/room'
import { cachedChangesMenuState, onChangesAt, probeChangesMenuState, type ChangesMenuState } from '@/stores/git-changes'
import { useToastStore } from '@/stores/toast'
import { useDocCoreSwitches } from '@/components/Settings/sections/useDocCoreSwitches'
import { plusGates, runPlusPick, type PlusTarget } from '@/components/PlusMenu/plus-menu-actions'
import { changesEntry } from '@/components/PlusMenu/plus-menu-model'
import { coreStateOf, kindAvailable, makeNewFile, roomWritesFiles } from '@/components/PlusMenu/useNewFiles'
import { coreOffLine, docKind, type DocKind } from '@/lib/doc-kinds'
import { onSignInMark, signInMark, takePress } from '@/lib/press'
import type { DesktopKind } from '@/lib/desktop-mode/dock-model'
import { DOCK_DRAWER_APPS } from '@/lib/desktop-mode/dock-kinds'

export interface PinnedApp {
  /** Why it is grey; null: it isn't. */
  grey: string | null
  open(): void
}

const docOf = (kind: DesktopKind): DocKind | undefined => (kind.startsWith('doc:') ? docKind(kind.slice('doc:'.length)) : undefined)

/** The + menu's id for a kind of window. */
const plusId = (kind: DesktopKind): string => (kind === 'remote-desktop' ? 'desktop' : (DOCK_DRAWER_APPS.find((a) => a.kind === kind)?.id ?? kind))

/** For each of `kinds` (pinned, without a window) what a click does; one that
 *  isn't offered here is missing. `shown`: the bar is on screen. */
export function usePinnedApps(room: Room, kinds: readonly DesktopKind[], shown: boolean, target: () => PlusTarget): ReadonlyMap<DesktopKind, PinnedApp> {
  const { scope } = room
  const docs = kinds.map(docOf).filter((k): k is DocKind => k !== undefined)
  const coresOn = docs.some((k) => k.needsCore) && roomWritesFiles(room) && scope.serverSupports('docs-cores-v1')
  const { data, loadError } = useDocCoreSwitches(scope, { enabled: coresOn })

  const cwd = room.cwd()
  const wantsChanges = kinds.includes('changes')
  const [changes, setChanges] = useState<ChangesMenuState>('checking')
  // The window's own scope is one object whose server and login change in place.
  const login = useSyncExternalStore(onSignInMark, () => signInMark(scope))
  const askedOn = useRef(login)
  useEffect(() => {
    if (!wantsChanges || !shown) return
    // Only the last question's answer counts; none once this is over.
    let last = 0
    const ask = (): void => {
      const mine = ++last
      probeChangesMenuState(scope, cwd).then(
        (s) => mine === last && setChanges(s),
        () => mine === last && setChanges('error'),
      )
    }
    // What was known is this server's only while the login is the same.
    setChanges((askedOn.current === login ? cachedChangesMenuState(scope, cwd) : undefined) ?? 'checking')
    askedOn.current = login
    ask()
    const stop = onChangesAt(scope, cwd, ask)
    return () => {
      last = -1
      stop()
    }
  }, [wantsChanges, shown, scope, cwd, login])

  /** One at a time of each kind in a workspace: a second press opens no
   *  second one. */
  const making = useRef(new Set<string>())
  const oneOf = (kind: string): string => `${scope.connectionKey}\n${room.roomId()}\n${kind}`
  const out = new Map<DesktopKind, PinnedApp>()
  const say = (words: string) => () => useToastStore.getState().addToast(words, 'info')
  const pick = (kind: DesktopKind) => () => {
    const to = target()
    void runPlusPick(room, plusId(kind), to, { sandbox: false, press: takePress(room, to) })
  }
  const make = (kind: DocKind) => () => {
    const one = oneOf(kind.id)
    if (making.current.has(one)) return
    making.current.add(one)
    void makeNewFile(room, kind, takePress(room, target())).finally(() => making.current.delete(one))
  }

  /** Grey when pressed: asked again, then opened or said why not. */
  const askThenOpen = (): void => {
    const one = oneOf('changes')
    if (making.current.has(one)) return
    making.current.add(one)
    const to = target()
    const press = takePress(room, to)
    void probeChangesMenuState(press.scope, to.cwd)
      .catch((): ChangesMenuState => 'error')
      .then((now) => {
        if (press.gone()) return
        setChanges(now)
        const row = changesEntry(now)
        if (row.enabled === false) say(row.tooltip ?? '')()
        else void runPlusPick(room, plusId('changes'), to, { sandbox: false, press })
      })
      .finally(() => making.current.delete(one))
  }

  for (const kind of kinds) {
    const doc = docOf(kind)
    if (doc) {
      if (!roomWritesFiles(room) || !kindAvailable({ scope }, doc) || (doc.needsCore && !coresOn)) continue
      const core = coreStateOf(doc, data, loadError !== null && loadError !== undefined, { typesGate: scope.serverSupports('docs-core-types-gate-v1') })
      if (core === 'missing') continue
      // Pressed all the same it is asked again, and says so or makes one.
      out.set(kind, { grey: core === 'off' ? coreOffLine(doc, data?.canChange === true, { elsewhere: room.isPrimary ? undefined : scope.label }) : null, open: make(doc) })
    } else if (kind === 'changes') {
      const row = changesEntry(changes)
      out.set(kind, { grey: row.tooltip ?? null, open: row.enabled === false ? askThenOpen : pick(kind) })
    } else if (kind === 'chat') {
      // Every workspace has its Chat; only while it loads is there none yet.
      out.set(kind, { grey: null, open: () => {} })
    } else if ((kind !== 'mobile' || plusGates(room).mobile) && (kind !== 'remote-desktop' || plusGates(room).desktop)) {
      out.set(kind, { grey: null, open: pick(kind) })
    }
  }
  return out
}
