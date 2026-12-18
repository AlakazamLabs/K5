// Desktop mode's Overview: every desktop on this server (each workspace with
// the mode on) as a thumbnail, from its shared layout: schematic boxes with
// each window's kind and title, never a live picture. A click (or Enter) on
// one switches to that workspace; Esc or a press outside closes it. Opened
// by the bottom bar's button and by ⇧⌘O (Ctrl+Shift+O elsewhere).

import { useEffect, useMemo, useRef } from 'react'
import { createPortal } from 'react-dom'
import { create, useStore } from 'zustand'
import { primaryRoom, type Room } from '@/stores/room'
import { useProjectsStore } from '@/stores/projects'
import { desktopKey, useDesktopModeStore } from '@/stores/desktop-mode'
import { DialogFrame, DialogScrim } from '@/components/ui/Dialog'
import { allDesktopTabs } from '@/lib/desktop-mode/dock-model'
import { DOCK_KIND_ICONS, DOCK_KIND_LABELS } from '@/lib/desktop-mode/dock-kinds'
import {
  overviewDesktops,
  overviewTabOfLive,
  overviewTabOfSaved,
  overviewWindows,
  type OverviewDesktop,
  type OverviewTab,
} from '@/lib/desktop-mode/overview-model'
import { emptyDesktopState } from '@/lib/desktop-mode/types'
import { effectiveKeybinding, formatKeyCombo, keyEventMatchesCombo, type KeyComboEventLike } from '@shared/hotkeys'
import { useSettingsStore } from '@/stores/settings'
import { isMacPlatform } from '@/lib/desktop-chrome'
import { useTip } from '@/lib/tip'
import { AppsIcon } from '@/components/icons/K2Icons'
import './desktop-overview.css'

interface OverviewStore {
  open: boolean
  toggle(): void
  close(): void
}

/** Whether Overview is open (this window only). */
export const useDesktopOverviewStore = create<OverviewStore>((set) => ({
  open: false,
  toggle: () => set((s) => ({ open: !s.open })),
  close: () => set({ open: false }),
}))

/** The tabs a desktop's windows show: live for the shown workspace, else the
 *  room's kept copy (running in the background, or as last saved). */
function tabsFor(room: Room, layoutKey: string): OverviewTab[] {
  const s = room.tabs.getState()
  if (s.activeWorkspaceKey === layoutKey) return allDesktopTabs(s.tabs, s.extraGroups).map(overviewTabOfLive)
  const live = s.backgroundWorkspaces[layoutKey]
  if (live) return allDesktopTabs(live.tabs, live.extraGroups).map(overviewTabOfLive)
  const saved = s.workspaceLayouts[layoutKey]
  if (saved) return allDesktopTabs(saved.tabs, saved.extraGroups ?? []).map(overviewTabOfSaved)
  return []
}

function Thumbnail({ room, desktop, current, onPick }: { room: Room; desktop: OverviewDesktop; current: boolean; onPick(): void }): React.JSX.Element {
  const key = desktopKey(room.scope.id, desktop.layoutKey)
  const state = useDesktopModeStore((s) => s.desktops[key]?.state) ?? emptyDesktopState()
  // Re-read when the room's tabs change (a title, a closed tab).
  const tabsVersion = useStore(room.tabs, (s) => (s.activeWorkspaceKey === desktop.layoutKey ? s.tabs : s.workspaceLayouts[desktop.layoutKey]))
  const windows = useMemo(() => overviewWindows(state, tabsFor(room, desktop.layoutKey)), [state, room, desktop.layoutKey, tabsVersion])
  const label = desktop.workspace ? `${desktop.name} / ${desktop.workspace}` : desktop.name
  const count = windows.length
  return (
    <button
      type="button"
      className="k2-focus rounded-[var(--radius-box)]"
      data-overview-desktop={desktop.layoutKey}
      data-k2-chamfer="surface"
      aria-current={current ? 'true' : undefined}
      aria-label={`${label}, ${count === 1 ? '1 window' : `${count} windows`}${current ? ', shown now' : ''}`}
      onClick={onPick}
    >
      <span data-overview-thumb="" className="rounded-[var(--radius-control)]" aria-hidden="true">
        {windows.map((w) => {
          const Icon = DOCK_KIND_ICONS[w.kind]
          return (
            <span
              key={w.id}
              data-overview-window=""
              className="rounded-[var(--radius-cell)]"
              style={{ left: `${w.r[0] * 100}%`, top: `${w.r[1] * 100}%`, width: `${w.r[2] * 100}%`, height: `${w.r[3] * 100}%` }}
            >
              <span data-overview-window-title="">
                <Icon size={12} />
                <span className="truncate">{w.title || DOCK_KIND_LABELS[w.kind]}</span>
              </span>
            </span>
          )
        })}
        {count === 0 ? <span data-overview-empty="">No windows open</span> : null}
      </span>
      <span data-overview-label="" className="truncate">{label}</span>
    </button>
  )
}

/** The Overview sheet, while open. */
export function DesktopOverview({ room }: { room: Room }): React.JSX.Element | null {
  const open = useDesktopOverviewStore((s) => s.open)
  const close = useDesktopOverviewStore((s) => s.close)
  const projects = useProjectsStore((s) => s.projects)
  const desktops = useMemo(() => overviewDesktops(projects), [projects])
  const shown = useStore(room.tabs, (s) => s.activeWorkspaceKey)
  const gridRef = useRef<HTMLDivElement>(null)

  // Fetch every desktop's layout as it opens.
  useEffect(() => {
    if (!open) return
    const load = useDesktopModeStore.getState().load
    for (const d of desktops) void load(desktopKey(room.scope.id, d.layoutKey)).catch(() => {})
  }, [open, desktops, room])

  // Start on the shown desktop.
  useEffect(() => {
    if (!open) return
    const id = requestAnimationFrame(() => {
      const grid = gridRef.current
      ;(grid?.querySelector<HTMLElement>('[aria-current="true"]') ?? grid?.querySelector<HTMLElement>('button'))?.focus()
    })
    return () => cancelAnimationFrame(id)
  }, [open])

  if (!open) return null
  const pick = (d: OverviewDesktop): void => {
    close()
    if (d.layoutKey !== shown) useProjectsStore.getState().setActiveWorkspace(d.projectId, d.workspaceId)
  }
  // ← → ↑ ↓ move between thumbnails.
  const onKeyDown = (e: React.KeyboardEvent<HTMLDivElement>): void => {
    if (!['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'].includes(e.key)) return
    const items = Array.from(e.currentTarget.querySelectorAll<HTMLElement>('[data-overview-desktop]'))
    const at = items.indexOf(document.activeElement as HTMLElement)
    if (at < 0) return
    e.preventDefault()
    const step = e.key === 'ArrowLeft' || e.key === 'ArrowUp' ? -1 : 1
    items[(at + step + items.length) % items.length]?.focus()
  }

  return createPortal(
    <>
      <DialogScrim />
      <DialogFrame placement="top" className="p-5" onCancel={close} role="dialog" aria-modal="true" aria-labelledby="desktop-overview-title" data-desktop-overview="">
        <h2 id="desktop-overview-title" className="type-title pr-6">Desktops</h2>
        {desktops.length === 0 ? (
          <p className="type-hint text-[var(--color-text-muted)]">No workspace is shown as a desktop.</p>
        ) : (
          <div ref={gridRef} data-overview-grid="" onKeyDown={onKeyDown}>
            {desktops.map((d) => (
              <Thumbnail key={d.layoutKey} room={room} desktop={d} current={d.layoutKey === shown} onPick={() => pick(d)} />
            ))}
          </div>
        )}
      </DialogFrame>
    </>,
    document.body,
  )
}

/** The registry id of Overview's chord (`@shared/hotkeys`, rebindable). */
export const OVERVIEW_HOTKEY = 'desktopOverview'

/** Overview's chord as this person has it bound: ⇧⌘O on macOS, Ctrl+Shift+O
 *  elsewhere. AltGr never counts. */
export function isOverviewChord(e: KeyComboEventLike, keybindings: Record<string, string> | null | undefined, isMac: boolean): boolean {
  if (!isMac && e.ctrlKey && e.altKey && typeof e.getModifierState === 'function' && e.getModifierState('AltGraph')) return false
  return keyEventMatchesCombo(e, effectiveKeybinding(keybindings, OVERVIEW_HOTKEY, isMac))
}

/** The bottom bar's Overview button, the chord, and the sheet (the window's
 *  own room: the bar sits outside the room's provider). */
export function DesktopOverviewControl(): React.JSX.Element {
  const room = primaryRoom()
  const tip = useTip()
  const open = useDesktopOverviewStore((s) => s.open)
  const toggle = useDesktopOverviewStore((s) => s.toggle)
  const combo = useSettingsStore((s) => effectiveKeybinding(s.keybindings, OVERVIEW_HOTKEY, isMacPlatform()))
  useEffect(() => {
    const onKey = (e: KeyboardEvent): void => {
      if (e.repeat || !isOverviewChord(e, useSettingsStore.getState().keybindings, isMacPlatform())) return
      e.preventDefault()
      e.stopPropagation()
      useDesktopOverviewStore.getState().toggle()
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [])
  // Leaving the mode (or this bar) closes it.
  useEffect(() => () => useDesktopOverviewStore.getState().close(), [])
  return (
    <>
      <button
        type="button"
        data-desktop-overview-button=""
        className="k2-focus no-drag flex h-6 w-6 items-center justify-center rounded-[var(--radius-pill)] text-[var(--color-text-secondary)] hover:bg-[var(--color-bg-elevated)] hover:text-[var(--color-text-primary)]"
        aria-label="Overview"
        aria-keyshortcuts={combo || undefined}
        aria-expanded={open}
        title={tip(combo ? `Overview (${formatKeyCombo(combo, isMacPlatform())})` : 'Overview')}
        onMouseDown={(e) => e.stopPropagation()}
        onClick={toggle}
      >
        <AppsIcon size={16} />
      </button>
      <DesktopOverview room={room} />
    </>
  )
}
