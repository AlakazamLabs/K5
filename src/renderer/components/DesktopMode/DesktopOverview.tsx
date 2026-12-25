// Desktop mode's Overview: every desktop on this server (each workspace with
// the mode on) as a thumbnail, from its shared layout: schematic boxes with
// each window's kind and title, never a live picture. It covers the desktop
// area only, like the system's own window overview, so the sidebar stays in
// sight and in use. A click (or Enter) on a thumbnail switches to that
// workspace; Esc or a press on the empty space closes it, and focus goes
// back to what had it. Opened by the bottom bar's button and by ⇧⌘O
// (Ctrl+Shift+O elsewhere), only while the desktop is on screen (not under
// Settings, Zen, another page or a dialog); it closes when the desktop
// leaves the screen or the window's server changes.

import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { create, useStore } from 'zustand'
import { primaryRoom, type Room } from '@/stores/room'
import { useProjectsStore } from '@/stores/projects'
import { desktopKey, desktopStateFromWire, noteWindowScope, useDesktopModeStore } from '@/stores/desktop-mode'
import { useDesktopStack } from '@/stores/desktop-stacking'
import { onActiveHostChange } from '@/stores/connect-host'
import { desktopKeyFree, useDesktopOnScreen } from '@/lib/desktop-mode/on-screen'
import { daemonCliGet } from '@/lib/daemon-cli'
import { useBrowserOverlay } from '@/lib/browser-overlay'
import { allDesktopTabs } from '@/lib/desktop-mode/dock-model'
import { DOCK_KIND_ICONS, DOCK_KIND_LABELS } from '@/lib/desktop-mode/dock-kinds'
import {
  overviewDesktops,
  overviewTabOfLive,
  overviewWindows,
  type OverviewDesktop,
} from '@/lib/desktop-mode/overview-model'
import { emptyDesktopState } from '@/lib/desktop-mode/types'
import { liveTabOfSaved, withoutHiddenTabs } from '@/lib/desktop-mode/desktop-sessions'
import type { Tab } from '@/stores/tabs-types'
import { useDesktopSessions } from './useDesktopSessions'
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

const NO_DESK_TABS: { main: Tab[]; extra: Array<{ tabs: Tab[] }> } = { main: [], extra: [] }

/** The tabs a desktop's windows show, its main strip and split columns:
 *  live for the shown workspace, else the room's kept copy (running in the
 *  background, or as last saved, read as live tabs). */
function tabsFor(room: Room, layoutKey: string): { main: Tab[]; extra: Array<{ tabs: Tab[] }> } {
  const s = room.tabs.getState()
  const live = s.activeWorkspaceKey === layoutKey ? s : s.backgroundWorkspaces[layoutKey]
  if (live) return { main: live.tabs, extra: live.extraGroups }
  const saved = s.workspaceLayouts[layoutKey]
  if (!saved) return NO_DESK_TABS
  return { main: saved.tabs.map(liveTabOfSaved), extra: (saved.extraGroups ?? []).map((g) => ({ tabs: g.tabs.map(liveTabOfSaved) })) }
}

/** Every desktop layout on the room's server (`desktop/load-all`), into the
 *  store, each kept only when newer than the copy there. */
export async function loadAllDesktops(room: Room): Promise<void> {
  const rows = await daemonCliGet<Array<{ projectId?: unknown; workspaceId?: unknown; state?: unknown; revision?: unknown }>>(room.scope, 'workspace-layouts/desktop/load-all')
  if (!Array.isArray(rows)) return
  // So a host switch drops these too, even with no desktop attached yet.
  noteWindowScope(room.scope)
  const receive = useDesktopModeStore.getState().receive
  for (const r of rows) {
    if (typeof r?.projectId !== 'string' || typeof r.workspaceId !== 'string') continue
    receive(desktopKey(room.scope.id, `${r.projectId}:${r.workspaceId}`), { state: desktopStateFromWire(r.state), revision: typeof r.revision === 'number' ? r.revision : 0 })
  }
}

/** How the grid sits in the desktop area: as many across as fit (up to 4;
 *  about 3 at 1440), each thumbnail the desktop's own shape, and the words
 *  in it scaled with it but never under a readable size. Pure. */
export function overviewGrid(areaW: number, areaH: number, count: number): { cols: number; thumbW: number; thumbH: number; fontPx: number; glyphPx: number } {
  const pad = 32
  const gap = 24
  const across = areaW >= 1500 ? 4 : areaW >= 900 ? 3 : areaW >= 560 ? 2 : 1
  const aspect = areaW > 0 && areaH > 0 ? areaW / areaH : 16 / 10
  const thumbW = Math.max(160, Math.floor((areaW - 2 * pad - gap * (across - 1)) / across))
  const fontPx = Math.round(Math.min(14, Math.max(11, thumbW * 0.032)))
  return { cols: Math.max(1, Math.min(across, count)), thumbW, thumbH: Math.round(thumbW / aspect), fontPx, glyphPx: Math.round(fontPx * 1.15) }
}

function Thumbnail({ room, desktop, current, size, onPick }: { room: Room; desktop: OverviewDesktop; current: boolean; size: ReturnType<typeof overviewGrid>; onPick(): void }): React.JSX.Element {
  const key = desktopKey(room.scope.id, desktop.layoutKey)
  const state = useDesktopModeStore((s) => s.desktops[key]?.state) ?? emptyDesktopState()
  // This client's stacking, so the thumbnail overlaps as the desktop does.
  const order = useDesktopStack(key).order
  // Re-read when the room's tabs change (a title, a closed tab, a split
  // column), for the shown desktop, one running in the background or a saved one.
  const tabsVersion = useStore(room.tabs, (s) =>
    s.activeWorkspaceKey === desktop.layoutKey ? s.tabs : (s.backgroundWorkspaces[desktop.layoutKey] ?? s.workspaceLayouts[desktop.layoutKey]),
  )
  const groupsVersion = useStore(room.tabs, (s) => (s.activeWorkspaceKey === desktop.layoutKey ? s.extraGroups : null))
  const desk = useMemo(
    () => tabsFor(room, desktop.layoutKey),
    // The versions say when the room's tabs changed; `tabsFor` reads them.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [room, desktop.layoutKey, tabsVersion, groupsVersion],
  )
  // Tabs in the Chat window (Sessions in the Thread on) are no windows, so
  // no boxes either: the window layer's own rule.
  const { hiddenIds } = useDesktopSessions(room, desktop.layoutKey, desk.main)
  const windows = useMemo(
    () => overviewWindows(state, withoutHiddenTabs(allDesktopTabs(desk.main, desk.extra), hiddenIds).map(overviewTabOfLive), order),
    [state, desk, hiddenIds, order],
  )
  const label = desktop.workspace ? `${desktop.name} / ${desktop.workspace}` : desktop.name
  const count = windows.length
  return (
    <button
      type="button"
      data-overview-desktop={desktop.layoutKey}
      aria-current={current ? 'true' : undefined}
      aria-label={`${label}, ${count === 1 ? '1 window' : `${count} windows`}${current ? ', shown now' : ''}`}
      style={{ width: size.thumbW, fontSize: size.fontPx }}
      onClick={onPick}
    >
      <span data-overview-thumb="" data-k2-chamfer="surface" className="rounded-[var(--radius-box)]" style={{ height: size.thumbH }} aria-hidden="true">
        {windows.map((w) => {
          const Icon = DOCK_KIND_ICONS[w.kind]
          return (
            <span
              key={w.id}
              data-overview-window=""
              className="rounded-[var(--radius-control)]"
              style={{ left: `${w.r[0] * 100}%`, top: `${w.r[1] * 100}%`, width: `${w.r[2] * 100}%`, height: `${w.r[3] * 100}%` }}
            >
              <span data-overview-window-title="">
                <Icon size={size.glyphPx} />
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

/** Overview, while open: over the desktop area only (from the sidebar's
 *  edge to the window's, down to the bar's strip), so the sidebar stays in
 *  sight and in use. Switching workspace from the sidebar closes it. */
export function DesktopOverview({ room }: { room: Room }): React.JSX.Element | null {
  const open = useDesktopOverviewStore((s) => s.open)
  const close = useDesktopOverviewStore((s) => s.close)
  const projects = useProjectsStore((s) => s.projects)
  const desktops = useMemo(() => overviewDesktops(projects), [projects])
  const shown = useStore(room.tabs, (s) => s.activeWorkspaceKey)
  const [host, setHost] = useState<HTMLElement | null>(null)
  const [area, setArea] = useState({ w: 0, h: 0 })
  const sheetRef = useRef<HTMLDivElement>(null)
  useBrowserOverlay({ active: open && host !== null, ref: sheetRef, kind: 'modal', watch: host })

  // The desktop area to cover, and its size.
  useLayoutEffect(() => {
    if (!open) return setHost(null)
    const el = document.querySelector<HTMLElement>('[data-desktop-canvas]')
    setHost(el)
    if (!el) return
    // CSS px (as the window layer measures), so App Zoom doesn't scale it twice.
    const measure = (): void => setArea({ w: el.clientWidth, h: el.clientHeight })
    measure()
    if (typeof ResizeObserver === 'undefined') return
    const ro = new ResizeObserver(measure)
    ro.observe(el)
    return () => ro.disconnect()
  }, [open, shown])

  // Fetch every desktop's layout as it opens: the server's whole list in one
  // read (the shown desktop is also kept live by its own events).
  useEffect(() => {
    if (!open) return
    void loadAllDesktops(room).catch(() => {})
  }, [open, room])

  // The desktop left the screen (Settings, Zen, another page), or the
  // window's server changed: Overview goes with it.
  const onScreen = useDesktopOnScreen()
  useEffect(() => {
    if (open && !onScreen) close()
  }, [open, onScreen, close])
  useEffect(() => (open ? onActiveHostChange(() => close()) : undefined), [open, close])

  // Another workspace from the sidebar: Overview has done its job.
  const openedOn = useRef(shown)
  useEffect(() => {
    if (!open) {
      openedOn.current = shown
      return
    }
    if (openedOn.current !== shown) close()
  }, [open, shown, close])

  // Start on the shown desktop (the sheet itself with none); Esc closes
  // while the desktop is on screen and no other dialog is over it. Closing
  // hands focus back to what had it at open, when focus was in the sheet
  // (gone with it by now) or nowhere.
  useEffect(() => {
    if (!open) return
    const back = document.activeElement as HTMLElement | null
    let sheetSeen: HTMLElement | null = null
    const id = requestAnimationFrame(() => {
      const sheet = sheetRef.current
      sheetSeen = sheet
      ;(sheet?.querySelector<HTMLElement>('[aria-current="true"]') ?? sheet?.querySelector<HTMLElement>('[data-overview-desktop]') ?? sheet)?.focus()
    })
    const onKey = (e: KeyboardEvent): void => {
      const sheet = sheetRef.current
      if (e.key !== 'Escape' || !desktopKeyFree(e, sheet, sheet)) return
      sheetSeen = sheet
      e.preventDefault()
      e.stopPropagation()
      close()
    }
    window.addEventListener('keydown', onKey, true)
    return () => {
      cancelAnimationFrame(id)
      window.removeEventListener('keydown', onKey, true)
      const now = document.activeElement
      const lost = !now || now === document.body || !now.isConnected || (sheetSeen?.contains(now) ?? false)
      if (back?.isConnected && back !== document.body && lost) back.focus()
    }
  }, [open, close])

  if (!open || !host) return null
  const size = overviewGrid(area.w, area.h, desktops.length)
  const pick = (d: OverviewDesktop): void => {
    close()
    if (d.layoutKey !== shown) useProjectsStore.getState().setActiveWorkspace(d.projectId, d.workspaceId)
  }
  // ← → ↑ ↓ move between thumbnails (↑ ↓ by a row).
  const onKeyDown = (e: React.KeyboardEvent<HTMLDivElement>): void => {
    const step = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -size.cols, ArrowDown: size.cols }[e.key]
    if (!step) return
    const items = Array.from(e.currentTarget.querySelectorAll<HTMLElement>('[data-overview-desktop]'))
    const at = items.indexOf(document.activeElement as HTMLElement)
    if (at < 0) return
    e.preventDefault()
    items[Math.min(items.length - 1, Math.max(0, at + step))]?.focus()
  }

  return createPortal(
    <div
      ref={sheetRef}
      role="dialog"
      aria-label="Desktops"
      tabIndex={-1}
      className="outline-none"
      data-desktop-overview=""
      // A press on the empty space around the thumbnails closes it.
      onMouseDown={(e) => {
        if (e.target === e.currentTarget || (e.target as HTMLElement).hasAttribute('data-overview-grid')) close()
      }}
    >
      <h2 data-overview-heading="">Desktops</h2>
      {desktops.length === 0 ? (
        <p className="type-hint text-[var(--color-text-muted)]">No workspace is shown as a desktop.</p>
      ) : (
        <div data-overview-grid="" onKeyDown={onKeyDown} style={{ gridTemplateColumns: `repeat(${size.cols}, ${size.thumbW}px)` }}>
          {desktops.map((d) => (
            <Thumbnail key={d.layoutKey} room={room} desktop={d} current={d.layoutKey === shown} size={size} onPick={() => pick(d)} />
          ))}
        </div>
      )}
    </div>,
    host,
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
  const buttonRef = useRef<HTMLButtonElement>(null)
  // The chord, only while the desktop is on screen (Overview's own sheet
  // doesn't count as a dialog over it, so the chord closes it too).
  useEffect(() => {
    const onKey = (e: KeyboardEvent): void => {
      if (e.repeat || !isOverviewChord(e, useSettingsStore.getState().keybindings, isMacPlatform())) return
      if (!desktopKeyFree(e, buttonRef.current, document.querySelector('[data-desktop-overview]'))) return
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
        ref={buttonRef}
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
