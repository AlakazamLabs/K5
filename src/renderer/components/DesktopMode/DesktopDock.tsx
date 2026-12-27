// Desktop mode's dock: the middle of the bottom bar. One app per kind of
// window (`dockModel`), then "+" (what the tab strip's + offers, and the
// drawer apps) and the pin. Minimised windows live inside their kind's app
// (no icons of their own); windows an agent opened wait "in the background"
// and show as a count until the person opens them.
//
// Click: the app's most recent window comes forward (or comes back, or
// opens). Right-click: the app's windows, then Minimise all and the pin.
// Arrow keys move along the dock; Esc hides a dock the keyboard showed.
//
// The look: Glass, a frost slab floating in the middle of the bar (floating
// chrome, so frost is right; only the server picker in the strip is glass);
// Terminal, a flush tray cut like its buttons. Both read the live
// theme tokens (`desktop-bar.css`), and the menus are the app's own.

import { useCallback, useMemo, useRef, type RefObject } from 'react'
import { useStore } from 'zustand'
import type { Room } from '@/stores/room'
import { useDesktopStack } from '@/stores/desktop-stacking'
import { usePresetsStore } from '@/stores/presets'
import { cachedChangesMenuState } from '@/stores/git-changes'
import { clientToCssPx, useContextMenuStore, type ContextMenuItemDef } from '@/stores/context-menu'
import { buildPlusMenuItems } from '@/components/TabBar/TabBar'
import { PinIcon, PlusIcon } from '@/components/icons/K2Icons'
import { useTip } from '@/lib/tip'
import { allDesktopTabs, dockModel, type DockApp } from '@/lib/desktop-mode/dock-model'
import { desktopDockActions, focusedTabId, type DockActionContext } from '@/lib/desktop-mode/dock-actions'
import { DOCK_DRAWER_APPS, DOCK_KIND_ICONS, DOCK_KIND_LABELS } from '@/lib/desktop-mode/dock-kinds'
import type { DesktopState } from '@/lib/desktop-mode/types'
import { withoutHiddenTabs } from '@/lib/desktop-mode/desktop-sessions'
import { slimMarkMetrics } from '@/lib/desktop-mode/sidebar-tiles'
import { TileMarkView } from './TileMark'
import { useDesktopSessions } from './useDesktopSessions'
import { useDockChatNeedsYou } from './useDockChatNeedsYou'

const DOCK_GLYPH_PX = 20

/** An app's words, for its hover tip and a screen reader alike: its name, a
 *  colon, then every window it has. How many are minimised or wait in the
 *  background follows, with the count only when it isn't all of them
 *  ("Chat: 1 window, in the background"; "Chat: 2 windows, 1 in the
 *  background"), so it reads one way. */
export function dockAppLabel(app: DockApp, needsYou = false): string {
  const name = DOCK_KIND_LABELS[app.kind]
  const total = app.open + app.minimised + app.background
  if (!total) return needsYou ? `${name}: needs you` : name
  const parts = [total === 1 ? '1 window' : `${total} windows`]
  if (app.minimised) parts.push(app.minimised === total ? 'minimised' : `${app.minimised} minimised`)
  if (app.background) parts.push(app.background === total ? 'in the background' : `${app.background} in the background`)
  if (needsYou) parts.push('needs you')
  return `${name}: ${parts.join(', ')}`
}

/** An app's right-click menu: its windows, then what it can do. */
export function dockAppMenuItems(app: DockApp, pinned: boolean): ContextMenuItemDef[] {
  const name = DOCK_KIND_LABELS[app.kind]
  const items: ContextMenuItemDef[] = [{ id: 'heading', label: name, type: 'heading' }]
  for (const w of app.windows) {
    items.push({
      id: `window:${w.id}`,
      label: w.title || name,
      hint: w.minimised ? 'minimised' : !w.placed ? 'in the background' : undefined,
    })
  }
  items.push({ id: 'sep', label: '', type: 'separator' })
  items.push({ id: 'minimise-all', label: 'Minimise all', enabled: app.open > 0 })
  items.push({ id: 'pin', label: 'Keep the dock shown', checked: pinned })
  return items
}

/** The launcher's rows: the tab strip's + menu, then the drawer apps. */
export function dockLauncherItems(room: Room, cwd: string): ContextMenuItemDef[] {
  const presets = usePresetsStore.getState().presets
  const changes = cachedChangesMenuState(room.scope, cwd) ?? 'checking'
  const items = buildPlusMenuItems(
    presets,
    null,
    false,
    changes,
    room.scope.serverSupports('mobile-sim-v1'),
    false,
    room.scope.serverSupports('remote-desktop-v1'),
  )
  items.push({ id: 'apps-sep', label: '', type: 'separator' })
  for (const app of DOCK_DRAWER_APPS) {
    const Icon = DOCK_KIND_ICONS[app.kind]
    items.push({ id: app.id, label: DOCK_KIND_LABELS[app.kind], icon: <Icon size={14} /> })
  }
  return items
}

/** Run a launcher pick in this room (column 0: the desktop's new tabs go
 *  there). The drawer apps open as windows. */
export function runDockLauncherPick(room: Room, picked: string, cwd: string, ctx: DockActionContext): void {
  const tabs = room.tabs.getState()
  if (picked.startsWith('app:')) return desktopDockActions().showWindow(ctx, picked)
  if (picked === 'terminal') tabs.addTabToGroup(0, cwd)
  else if (picked === 'new-file') void tabs.openUntitledDocument(cwd, 0)
  else if (picked === 'browser') tabs.openUrlInNewTab('', 0)
  else if (picked === 'design') tabs.openDesignTab(0)
  else if (picked === 'mobile') tabs.openMobileTab(0)
  else if (picked === 'desktop') tabs.openDesktopTab(0)
  else if (picked === 'changes') tabs.openChangesTab(cwd, 0)
  else if (picked.startsWith('preset:')) void usePresetsStore.getState().launchPreset(room.tabs, picked.slice('preset:'.length), cwd, 'tab', 0)
}

/** Open a menu just above a dock button (the app's menu keeps inside the
 *  window; this puts it over the dock rather than on it). */
async function menuAbove(el: HTMLElement, items: ContextMenuItemDef[]): Promise<string | null> {
  const r = el.getBoundingClientRect()
  const rows = items.reduce((h, i) => h + (i.type === 'separator' ? 9 : 30), 12)
  return useContextMenuStore.getState().show(clientToCssPx(r.left), Math.max(4, clientToCssPx(r.top) - 6 - rows), items)
}

interface DesktopDockProps {
  room: Room
  /** The store key of this workspace's desktop. */
  storeKey: string
  state: DesktopState
  shown: boolean
  motion: 'slide' | 'none'
  dockRef: RefObject<HTMLElement | null>
  onPin(on: boolean): void
  /** A dock menu opened (true) or closed (false): the dock stays meanwhile. */
  onMenu(open: boolean): void
  /** Esc inside the dock. */
  onEscape(): void
}

export function DesktopDock({ room, storeKey, state, shown, motion, dockRef, onPin, onMenu, onEscape }: DesktopDockProps): React.JSX.Element {
  const tip = useTip()
  const tabs = useStore(room.tabs, (s) => s.tabs)
  const extraGroups = useStore(room.tabs, (s) => s.extraGroups)
  // The focused window, a drawer app's included; the active tab before any.
  const focusedTab = useStore(room.tabs, focusedTabId)
  const focused = useDesktopStack(storeKey).focused ?? focusedTab
  // Sessions in the Chat window (that switch on too) are no dock windows;
  // one that needs the person lights the Chat app instead.
  const layoutKey = useStore(room.tabs, (s) => s.activeWorkspaceKey)
  const sessions = useDesktopSessions(room, layoutKey, tabs)
  const apps = useMemo(
    () => dockModel(withoutHiddenTabs(allDesktopTabs(tabs, extraGroups), sessions.hiddenIds), state),
    [tabs, extraGroups, state, sessions.hiddenIds],
  )
  const chatNeedsYou = useDockChatNeedsYou(room, sessions, tabs, state, focused)
  const focusedApp = apps.find((a) => a.windows.some((w) => w.id === focused && w.placed && !w.minimised))?.kind ?? null
  const ctx = useMemo<DockActionContext>(() => ({ room, key: storeKey }), [room, storeKey])
  // A menu waits on the person: what it picks goes to the workspace shown then.
  const ctxRef = useRef(ctx)
  ctxRef.current = ctx
  const pinned = state.dockPinned

  const withMenu = useCallback(
    async (el: HTMLElement, items: ContextMenuItemDef[]): Promise<string | null> => {
      onMenu(true)
      try {
        return await menuAbove(el, items)
      } finally {
        onMenu(false)
      }
    },
    [onMenu],
  )

  const openAppMenu = useCallback(
    async (e: React.MouseEvent<HTMLButtonElement>, app: DockApp) => {
      e.preventDefault()
      const picked = await withMenu(e.currentTarget, dockAppMenuItems(app, pinned))
      if (!picked) return
      if (picked.startsWith('window:')) desktopDockActions().showWindow(ctxRef.current, picked.slice('window:'.length))
      else if (picked === 'minimise-all') desktopDockActions().minimiseAll(ctxRef.current, app)
      else if (picked === 'pin') onPin(!pinned)
    },
    [onPin, pinned, withMenu],
  )

  const openLauncher = useCallback(
    async (e: React.MouseEvent<HTMLButtonElement>) => {
      const el = e.currentTarget
      // Presets that can't load leave the menu without them, never no menu.
      if (!usePresetsStore.getState().presetsLoaded) await usePresetsStore.getState().fetchPresets().catch(() => {})
      const picked = await withMenu(el, dockLauncherItems(room, room.cwd()))
      if (picked) runDockLauncherPick(room, picked, room.cwd(), ctxRef.current)
    },
    [room, withMenu],
  )

  // ← → move along the dock; Esc hands focus back.
  const onKeyDown = useCallback(
    (e: React.KeyboardEvent<HTMLElement>) => {
      if (e.key === 'Escape') {
        e.stopPropagation()
        onEscape()
        return
      }
      if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return
      const items = Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>('[data-dock-item]'))
      const at = items.indexOf(document.activeElement as HTMLButtonElement)
      if (at < 0) return
      e.preventDefault()
      items[(at + (e.key === 'ArrowRight' ? 1 : items.length - 1)) % items.length]?.focus()
    },
    [onEscape],
  )

  return (
    <nav
      ref={dockRef as RefObject<HTMLElement>}
      aria-label="Dock"
      data-desktop-dock=""
      data-dock-state={shown ? 'shown' : 'hidden'}
      data-dock-motion={motion}
      data-dock-pinned={pinned ? '' : undefined}
      data-material="frost"
      data-frost-static=""
      data-k2-chamfer="surface"
      inert={!shown}
      className="no-drag"
      onMouseDown={(e) => e.stopPropagation()}
      onDoubleClick={(e) => e.stopPropagation()}
      onContextMenu={(e) => e.preventDefault()}
      onKeyDown={onKeyDown}
    >
      {apps.map((app) => {
        const Icon = DOCK_KIND_ICONS[app.kind]
        const count = app.open + app.minimised
        const needsYou = app.kind === 'chat' && chatNeedsYou
        const label = dockAppLabel(app, needsYou)
        return (
          <span key={app.kind} data-dock-app-wrap="">
            <button
              type="button"
              data-dock-item=""
              data-dock-app={app.kind}
              data-k2-chamfer="control"
              className="k2-focus"
              data-cur={app.kind === focusedApp ? '' : undefined}
              data-dock-needs={needsYou ? '' : undefined}
              aria-label={label}
              title={tip(label)}
              onClick={() => desktopDockActions().activate(ctx, app)}
              onContextMenu={(e) => void openAppMenu(e, app)}
            >
              <Icon size={DOCK_GLYPH_PX} />
              {count > 0 || needsYou ? <span data-dock-run="" aria-hidden="true" /> : null}
            </button>
            {/* Beside the button, as the badge: Terminal's cut corner never bites it. */}
            {needsYou ? (
              <span className="dsl-root" data-dock-mark="" aria-hidden="true">
                <TileMarkView mark="needs-you" m={slimMarkMetrics(32)} title="" />
              </span>
            ) : null}
            {app.background > 0 ? (
              <span data-dock-badge="background" className="rounded-[var(--radius-badge)]" aria-hidden="true">{app.background}</span>
            ) : count > 1 ? (
              <span data-dock-badge="count" className="rounded-[var(--radius-badge)]" aria-hidden="true">{count}</span>
            ) : null}
          </span>
        )
      })}
      {apps.length > 0 ? <span data-dock-sep="" aria-hidden="true" /> : null}
      <button
        type="button"
        data-dock-item=""
        data-dock-plus=""
        data-k2-chamfer="control"
        className="k2-focus"
        aria-label="Open a window"
        aria-haspopup="menu"
        title={tip('Open a window')}
        onClick={(e) => void openLauncher(e)}
      >
        <PlusIcon size={DOCK_GLYPH_PX} />
      </button>
      <button
        type="button"
        data-dock-item=""
        data-dock-pin=""
        data-k2-chamfer="control"
        className="k2-focus"
        aria-pressed={pinned}
        aria-label="Keep the dock shown"
        title={tip(pinned ? 'The dock stays shown. Click to let it hide.' : 'Keep the dock shown')}
        onClick={() => onPin(!pinned)}
      >
        <PinIcon size={16} />
      </button>
    </nav>
  )
}
