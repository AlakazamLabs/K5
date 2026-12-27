// The +'s earlier menu, one plain list, kept behind a switch until the panel
// (PlusMenuPanel) has proven itself: Settings → General → Troubleshooting →
// "New + menu", on by default, on this computer only. Read once per click, in
// `usePlusMenu`, so both +'s (the tab bar's and the Desktop dock's) follow.
//
// To remove it: delete this file with its test and NewPlusMenuRow.tsx, the
// lines in `usePlusMenu` that use it (`oldList`), and the row and search entry in
// GeneralSection (whose order test then hides Troubleshooting on the web again).

import { useCallback, useEffect, useMemo, useRef, type ReactNode } from 'react'
import AgentIcon from '@/components/AgentIcon/AgentIcon'
import { FEATURE_ICONS } from '@/components/icons/feature-icons'
import { MonitorIcon } from '@/components/icons/K2Icons'
import { makeBlankFile } from '@/lib/blank-file'
import { docKind } from '@/lib/doc-kinds'
import { readLocalFlag, useLocalFlag } from '@/lib/editor/local-flag'
import { takePress } from '@/lib/press'
import { appZoom, boxScale } from '@/lib/app-zoom'
import { useContextMenuStore, type ContextMenuItemDef } from '@/stores/context-menu'
import { kindAvailable } from './kind-available'
import { cachedChangesMenuState, probeChangesMenuState, type ChangesMenuState } from '@/stores/git-changes'
import { usePresetsStore, type AgentPreset } from '@/stores/presets'
import type { Room } from '@/stores/room'
import { useToastStore } from '@/stores/toast'
import { defaultPresetIdForCwd, plusChords, plusGates, runPlusPick, type PlusTarget } from './plus-menu-actions'
import type { PlusMenuInput } from './plus-menu-model'
import { notePlusMenuOpen } from './plus-menu-open'

export const NEW_PLUS_MENU_KEY = 'k2.plusMenu.panel'

/** Does the + open the panel? Read at the click. */
export const newPlusMenuOn = (): boolean => readLocalFlag(NEW_PLUS_MENU_KEY, true)
export const useNewPlusMenuSwitch = (): [boolean, (on: boolean) => void] => useLocalFlag(NEW_PLUS_MENU_KEY, true)

const CHANGES_TIP: Record<Exclude<ChangesMenuState, 'changes'>, string> = {
  checking: 'Checking…',
  clean: 'No changes to review',
  'not-repo': 'Not a git repository. Click to open Changes and initialize one.',
  'not-repo-legacy': 'Not a git repository',
  'no-git': 'Git is not available on this server',
  error: 'Could not check for changes',
}

/** Always listed, so the list never shifts: greyed until there is something
 *  to review. Not a repo yet: greyed, but a click still opens the tab, which
 *  offers to initialize one. */
function changesItem(state: ChangesMenuState): ContextMenuItemDef {
  const item: ContextMenuItemDef = { id: 'changes', label: 'Changes', icon: <FEATURE_ICONS.changes /> }
  if (state === 'changes') return item
  return { ...item, tooltip: CHANGES_TIP[state], ...(state === 'not-repo' ? { muted: true } : { enabled: false }) }
}

const presetIcon = (p: AgentPreset): ReactNode => (p.icon ? <span style={{ fontSize: 14, lineHeight: 1 }}>{p.icon}</span> : <AgentIcon agent={p.label} size={14} />)

interface ListFacts {
  defaultPresetId: string | null
  /** Option is down where a sandbox can open. */
  sandbox: boolean
  changes: ChangesMenuState
  mobile: boolean
  board: boolean
  desktop: boolean
}

function listItems(presets: AgentPreset[], f: ListFacts, extraApps: PlusMenuInput['extraApps']): ContextMenuItemDef[] {
  const chords = plusChords()
  const items: ContextMenuItemDef[] = [
    { id: 'terminal', label: 'Terminal', shortcut: chords.terminal ?? undefined },
    { id: 'new-file', label: 'New File', shortcut: chords.newFile ?? undefined },
    { id: 'browser', label: 'Browser', icon: <FEATURE_ICONS.browser className="w-3.5 h-3.5" /> },
    { id: 'design', label: 'Design', icon: <FEATURE_ICONS.design size={14} /> },
  ]
  if (f.board) items.push({ id: 'board', label: 'Board', badge: 'Beta', icon: <FEATURE_ICONS.board size={14} /> })
  if (f.mobile) items.push({ id: 'mobile', label: 'Mobile', icon: <FEATURE_ICONS.mobile size={14} />, shortcut: chords.mobile ?? undefined })
  if (f.desktop) items.push({ id: 'desktop', label: 'Desktop', badge: 'Beta', icon: <MonitorIcon size={14} /> })
  items.push(changesItem(f.changes))
  const enabled = presets.filter((p) => p.enabled !== 0)
  if (enabled.length) items.push({ id: 'plus-presets-sep', label: '', type: 'separator' })
  for (const p of enabled) {
    items.push({
      id: `preset:${p.id}`,
      label: p.label,
      icon: presetIcon(p),
      ...(f.sandbox ? { hint: 'open in sandbox', badge: 'Beta' } : { shortcut: (p.id === f.defaultPresetId && chords.defaultAgent) || undefined }),
    })
  }
  if (extraApps?.length) items.push({ id: 'apps-sep', label: '', type: 'separator' }, ...extraApps.map((a) => ({ id: a.id, label: a.label, icon: a.icon as ReactNode })))
  return items
}

/** Follow Option while the list is open: the click or Enter that picks has it
 *  noted before the pick is known. */
function followOption(now: boolean, changed: (held: boolean) => void): { held: () => boolean; stop: () => void } {
  let held = now
  const set = (next: boolean, paint = true): void => {
    held = next
    if (paint) changed(next)
  }
  const down = (e: KeyboardEvent): void => set(e.key === 'Alt' || e.altKey, e.key !== 'Enter')
  const up = (e: KeyboardEvent): void => void (e.key === 'Alt' && set(false))
  const click = (e: MouseEvent): void => set(e.altKey, false)
  const blur = (): void => set(false)
  window.addEventListener('keydown', down, true)
  window.addEventListener('keyup', up, true)
  window.addEventListener('click', click, true)
  window.addEventListener('blur', blur)
  return {
    held: () => held,
    stop: () => {
      window.removeEventListener('keydown', down, true)
      window.removeEventListener('keyup', up, true)
      window.removeEventListener('click', click, true)
      window.removeEventListener('blur', blur)
    },
  }
}

interface OldPlusListOptions {
  room: Room
  target: () => PlusTarget
  prefer?: 'down' | 'up'
  extraApps?: PlusMenuInput['extraApps']
  onOpenChange?: (open: boolean) => void
}

/** The list for one +: a new click, `close` or the + going away ends the one
 *  before, open or still loading. */
export function useOldPlusList(): { open(e: React.MouseEvent<HTMLElement>, opts: OldPlusListOptions): Promise<void>; close(): void } {
  const now = useRef<AbortController | null>(null)
  const close = useCallback(() => {
    now.current?.abort()
    now.current = null
  }, [])
  useEffect(() => close, [close])
  return useMemo(
    () => ({
      close,
      open: (e, opts) => {
        close()
        const life = new AbortController()
        now.current = life
        return openOldPlusList(e, opts, life.signal)
      },
    }),
    [close],
  )
}

/** Open the list from a +, and run what is picked. From the dock (`prefer`
 *  up) it is what it was there: above the button, no Board, no sandbox, the
 *  drawer apps at the end. One press for all of it, taken at the click: the
 *  list goes, or never opens, once that press is gone or `over` is aborted. */
export async function openOldPlusList(e: React.MouseEvent<HTMLElement>, opts: OldPlusListOptions, over?: AbortSignal): Promise<void> {
  const { room, extraApps } = opts
  const dock = opts.prefer === 'up'
  const el = e.currentTarget
  const alt = e.altKey
  // The button's box in CSS px, read with this engine's box scale in the same
  // moment (the presets may load before the list shows).
  const rect = el.getBoundingClientRect()
  const scale = boxScale()
  const at = { left: rect.left / scale, top: rect.top / scale, bottom: rect.bottom / scale }
  const target = opts.target()
  const press = takePress(room, target)
  const menu = useContextMenuStore.getState
  if (!usePresetsStore.getState().presetsLoaded) await usePresetsStore.getState().fetchPresets().catch(() => {})
  // Moved on, or "New + menu" was turned on meanwhile: nothing to open.
  if (over?.aborted || press.gone() || newPlusMenuOn()) return
  const presets = usePresetsStore.getState().presets
  const gates = plusGates(room)
  const canSandbox = gates.canSandbox && !dock
  // Changes is only shown: asked on the room's own scope, whose answers the
  // tab bar and the panel keep too, so it first shows the last answer.
  let changes: ChangesMenuState = cachedChangesMenuState(room.scope, press.cwd) ?? 'checking'
  /** This list's own place in the shared menu: another menu may take it. */
  let mine: unknown = null
  const isMine = (): boolean => mine !== null && menu().onSelect === mine
  const items = (): ContextMenuItemDef[] =>
    listItems(
      presets,
      {
        defaultPresetId: dock ? null : defaultPresetIdForCwd(room, press.cwd, presets),
        sandbox: option.held() && canSandbox,
        changes,
        mobile: gates.mobile,
        // A server that lists the feature, where this login may create, and not the web client (no frame there).
        // As the panel's New file column decides it (its routes, the free name first).
        board: !dock && kindAvailable({ scope: press.scope }, docKind('board')!),
        desktop: gates.desktop,
      },
      extraApps,
    )
  const paint = (): void => {
    if (isMine()) menu().replaceItems(items())
  }
  const option = followOption(alt, () => canSandbox && paint())
  probeChangesMenuState(room.scope, press.cwd).then(
    (state) => {
      if (state === changes) return
      changes = state
      paint()
    },
    (err: unknown) => {
      console.warn('[tab-bar] git/info for the + menu failed', err)
      if (changes !== 'checking') return
      changes = 'error'
      paint()
    },
  )
  opts.onOpenChange?.(true)
  const shut = (): void => void (isMine() && menu().close())
  const stops: Array<() => void> = [option.stop]
  let picked: string | null = null
  try {
    const list = items()
    // `show` takes window px: the button's box is in this engine's px, the rows in CSS px.
    const zoom = appZoom()
    const height = list.reduce((h, i) => h + (i.type === 'separator' ? 9 : 30), 12) + 6
    const shown = menu().show(at.left * zoom, (dock ? Math.max(4, at.top - height) : at.bottom) * zoom, list)
    mine = menu().onSelect
    // What closes it: a guided tour moving on, the + going, the press gone.
    over?.addEventListener('abort', shut)
    stops.push(notePlusMenuOpen(shut), press.onGone(shut), () => over?.removeEventListener('abort', shut))
    picked = await shown
  } finally {
    mine = null
    for (const stop of stops) stop()
    opts.onOpenChange?.(false)
  }
  if (!picked || press.gone()) return
  if (picked === 'new-file') return void room.tabs.getState().openUntitledDocument(press.cwd, press.group)
  if (picked === 'board') {
    const made = await makeBlankFile(room, docKind('board')!, { press })
    if (!made.ok) useToastStore.getState().addToast(made.message, 'error')
    // Made, but the window is elsewhere by now: say where it is.
    else if (made.told) useToastStore.getState().addToast(made.told, 'info')
    return
  }
  await runPlusPick(room, picked, target, { sandbox: option.held() && canSandbox, press })
}
