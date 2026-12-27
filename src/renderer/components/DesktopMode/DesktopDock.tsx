// Desktop mode's App Bar (`dock` in the code): the middle of the bottom bar.
// One app per kind of window (`dockModel`). On the left the apps the person
// pinned, with or without a window, then "+" (the tab strip's + panel, with
// the drawer apps). Right of the divider every other app that has a window,
// for as long as it has one. Minimised windows live inside their kind's app
// (no icons of their own); windows an agent opened wait "in the background"
// and show as a count until the person opens them.
//
// Click: the app's most recent window comes forward (or comes back, or
// opens); a pinned app without one opens a new one (`usePinnedApps`).
// Right-click: the app's windows, Minimise all, pin or unpin, and last
// whether the bar stays shown; that alone on the bar's empty space.
// Arrow keys move along the bar; Esc hides a bar the keyboard showed.
//
// Too narrow: the icons shrink (28 px at least). When not all fit, the App
// Bar has a row of its own (`app-bar-room.ts`), and there only the right side
// scrolls; the pinned apps and + stay in sight. Only a window too narrow for them alone scrolls
// the whole bar.
//
// The look: Glass, a frost slab floating in the middle of the bar (floating
// chrome, so frost is right; only the server picker in the strip is glass);
// Terminal, a flush tray cut like its buttons. Both read the live
// theme tokens (`desktop-bar.css`), and the menus are the app's own.

import { useCallback, useEffect, useMemo, useRef, useSyncExternalStore, type RefObject } from 'react'
import { useStore } from 'zustand'
import type { Room } from '@/stores/room'
import { useDesktopStack } from '@/stores/desktop-stacking'
import { menuAbove, menuOver, type MenuPoint } from '@/lib/menu-anchor'
import { useContextMenuStore, type ContextMenuItemDef } from '@/stores/context-menu'
import { usePlusMenu } from '@/components/PlusMenu/usePlusMenu'
import type { PlusTarget } from '@/components/PlusMenu/plus-menu-actions'
import { PlusIcon } from '@/components/icons/K2Icons'
import { useTip } from '@/lib/tip'
import { allDesktopTabs, appBarModel, dockModel, type DockApp } from '@/lib/desktop-mode/dock-model'
import { desktopDockActions, focusedTabId, type DockActionContext } from '@/lib/desktop-mode/dock-actions'
import { DOCK_DRAWER_APPS, dockKindIcon, dockKindLabel } from '@/lib/desktop-mode/dock-kinds'
import { onSignInMark, signInMark } from '@/lib/press'
import { keepInSight, noteScrollsOn, watchFrontApp } from '@/lib/desktop-mode/keep-in-sight'
import type { DesktopState } from '@/lib/desktop-mode/types'
import { withoutHiddenTabs } from '@/lib/desktop-mode/desktop-sessions'
import { slimMarkMetrics } from '@/lib/desktop-mode/sidebar-tiles'
import { canPin, useAppBarPins } from '@/stores/app-bar-pins'
import { TileMarkView } from './TileMark'
import { useDesktopSessions } from './useDesktopSessions'
import { useDockChatNeedsYou } from './useDockChatNeedsYou'
import { usePinnedApps } from './usePinnedApps'

const DOCK_GLYPH_PX = 20

/** An app's words, for its hover tip and a screen reader alike: its name, a
 *  colon, then every window it has. How many are minimised or wait in the
 *  background follows, with the count only when it isn't all of them
 *  ("Chat: 1 window, in the background"; "Chat: 2 windows, 1 in the
 *  background"), so it reads one way. */
export function dockAppLabel(app: DockApp, needsYou = false): string {
  const name = dockKindLabel(app.kind)
  const total = app.open + app.minimised + app.background
  if (!total) return needsYou ? `${name}: needs you` : name
  const parts = [total === 1 ? '1 window' : `${total} windows`]
  if (app.minimised) parts.push(app.minimised === total ? 'minimised' : `${app.minimised} minimised`)
  if (app.background) parts.push(app.background === total ? 'in the background' : `${app.background} in the background`)
  if (needsYou) parts.push('needs you')
  return `${name}: ${parts.join(', ')}`
}

/** Whether the bar stays shown: the last row of every menu here. */
const keepShownItem = (keepShown: boolean): ContextMenuItemDef => ({ id: 'keep-shown', label: 'Keep the App Bar shown', checked: keepShown })

/** An app's right-click menu: its windows, then what it can do. `pin`: which
 *  side it is on; null: it can't be pinned. */
export function dockAppMenuItems(app: DockApp, opts: { keepShown: boolean; pin: 'pinned' | 'temporary' | null }): ContextMenuItemDef[] {
  const name = dockKindLabel(app.kind)
  const items: ContextMenuItemDef[] = [{ id: 'heading', label: name, type: 'heading' }]
  for (const w of app.windows) {
    items.push({
      id: `window:${w.id}`,
      label: w.title || name,
      hint: w.minimised ? 'minimised' : !w.placed ? 'in the background' : undefined,
    })
  }
  if (app.windows.length > 0) items.push({ id: 'sep', label: '', type: 'separator' })
  if (opts.pin) items.push({ id: 'pin', label: opts.pin === 'pinned' ? 'Unpin from App Bar' : 'Pin in App Bar' })
  if (app.windows.length > 0) items.push({ id: 'minimise-all', label: 'Minimise all', enabled: app.open > 0 })
  if (items.length > 1) items.push({ id: 'sep-bar', label: '', type: 'separator' })
  items.push(keepShownItem(opts.keepShown))
  return items
}

/** The drawer apps, listed at the end of the + panel's Apps. */
export const DOCK_LAUNCHER_APPS = DOCK_DRAWER_APPS.map((app) => {
  const Icon = dockKindIcon(app.kind)
  return { id: app.id, label: dockKindLabel(app.kind), icon: <Icon size={14} /> }
})

/** Where the dock's + opens a pick: column 0 (the desktop's new tabs are its
 *  windows); the drawer apps open as windows. */
export function dockPlusTarget(room: Room, ctx: DockActionContext): PlusTarget {
  return { group: 0, cwd: room.cwd(), openApp: (id) => desktopDockActions().showWindow(ctx, id) }
}

/** Between a menu and the bar's top edge, in CSS px: as the + panel's. */
const MENU_GAP = 4

/** An up-and-down wheel moves what scrolls sideways. */
function sideways(e: React.WheelEvent<HTMLElement>): void {
  if (Math.abs(e.deltaY) > Math.abs(e.deltaX)) e.currentTarget.scrollLeft += e.deltaY
}

interface DesktopDockProps {
  room: Room
  /** The store key of this workspace's desktop. */
  storeKey: string
  state: DesktopState
  shown: boolean
  motion: 'slide' | 'none'
  dockRef: RefObject<HTMLElement | null>
  onKeepShown(on: boolean): void
  /** A dock menu opened (true) or closed (false): the dock stays meanwhile. */
  onMenu(open: boolean): void
  /** Esc inside the dock. */
  onEscape(): void
}

export function DesktopDock({ room, storeKey, state, shown, motion, dockRef, onKeepShown, onMenu, onEscape }: DesktopDockProps): React.JSX.Element {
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
  const { pins, setPinned } = useAppBarPins(room.scope)
  const bar = useMemo(() => appBarModel(apps, pins), [apps, pins])
  const chatNeedsYou = useDockChatNeedsYou(room, sessions, tabs, state, focused)
  const focusedApp = apps.find((a) => a.windows.some((w) => w.id === focused && w.placed && !w.minimised))?.kind ?? null
  const ctx = useMemo<DockActionContext>(() => ({ room, key: storeKey }), [room, storeKey])
  // A menu waits on the person: what it picks goes to the workspace shown then.
  const ctxRef = useRef(ctx)
  ctxRef.current = ctx
  const keepShown = state.dockPinned

  const menusOpen = useRef(0)
  const withMenu = useCallback(
    async (at: MenuPoint, items: ContextMenuItemDef[], centred?: true): Promise<string | null> => {
      const from = document.activeElement
      const byKey = dockRef.current?.contains(from) === true
      onMenu(true)
      menusOpen.current++
      try {
        return await useContextMenuStore.getState().show(at.x, at.y, items, { above: true, centred })
      } finally {
        menusOpen.current--
        onMenu(false)
        // A pick leaves focus nowhere: back to its icon, wherever that is now.
        if (byKey) {
          requestAnimationFrame(() => {
            if (document.activeElement !== document.body) return
            const app = from?.getAttribute('data-dock-app')
            const icon = from?.isConnected ? from : (app && dockRef.current?.querySelector(`[data-dock-app="${app}"]`)) || dockRef.current?.querySelector('[data-dock-item]')
            ;(icon as HTMLElement | null | undefined)?.focus()
          })
        }
      }
    },
    [onMenu, dockRef],
  )
  // A menu belongs to the workspace, the server and the sign-in it opened on.
  const login = useSyncExternalStore(onSignInMark, () => signInMark(room.scope))
  useEffect(() => () => void (menusOpen.current > 0 && useContextMenuStore.getState().close()), [storeKey, login])

  const openAppMenu = useCallback(
    async (e: React.MouseEvent<HTMLButtonElement>, app: DockApp) => {
      e.preventDefault()
      e.stopPropagation()
      const side = pins.includes(app.kind) ? 'pinned' : 'temporary'
      const pin = setPinned && canPin(app.kind) ? side : null
      const picked = await withMenu(menuOver(e.currentTarget, MENU_GAP, dockRef.current ?? undefined), dockAppMenuItems(app, { keepShown, pin }), true)
      if (!picked) return
      if (picked.startsWith('window:')) desktopDockActions().showWindow(ctxRef.current, picked.slice('window:'.length))
      else if (picked === 'minimise-all') desktopDockActions().minimiseAll(ctxRef.current, app)
      else if (picked === 'pin') setPinned?.(app.kind, side === 'temporary')
      else if (picked === 'keep-shown') onKeepShown(!keepShown)
    },
    [onKeepShown, keepShown, withMenu, pins, setPinned, dockRef],
  )

  // The bar's own, on its empty space and the divider.
  const openBarMenu = useCallback(
    async (e: React.MouseEvent<HTMLElement>) => {
      // The + panel is drawn elsewhere, but its events come by here too.
      if (!e.currentTarget.contains(e.target as Node)) return
      e.preventDefault()
      const at = { x: e.clientX, y: menuAbove(e.currentTarget, MENU_GAP).y }
      if ((await withMenu(at, [keepShownItem(keepShown)])) === 'keep-shown') onKeepShown(!keepShown)
    },
    [onKeepShown, keepShown, withMenu],
  )

  const windowless = useMemo(() => (room.readOnly ? [] : bar.pinned.filter((a) => a.windows.length === 0).map((a) => a.kind)), [bar, room.readOnly])
  const pinnedApps = usePinnedApps(room, windowless, shown, () => dockPlusTarget(room, ctxRef.current))

  // The app in front is in sight, also when the right side or all of it scrolls.
  const rowRef = useRef<HTMLDivElement | null>(null)
  const rightRef = useRef<HTMLSpanElement | null>(null)
  useEffect(() => {
    for (const box of [rightRef.current, rowRef.current]) {
      const cur = box?.querySelector('[data-cur]')
      if (box && cur) keepInSight(box, cur)
      if (box) noteScrollsOn(box)
    }
  }, [storeKey, focusedApp, bar.temporary.length, bar.pinned.length, pinnedApps.size])
  const scrollable = bar.temporary.length > 0
  useEffect(() => {
    return watchFrontApp([rightRef.current, rowRef.current].filter((box) => box !== null))
  }, [scrollable])

  // The + opens the tab bar's panel, above the button; the dock stays shown
  // while it is open.
  const plusMenu = usePlusMenu({
    room,
    prefer: 'up',
    extraApps: DOCK_LAUNCHER_APPS,
    target: () => dockPlusTarget(room, ctxRef.current),
    onOpenChange: onMenu,
  })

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

  const icon = (app: DockApp, side: 'pinned' | 'temporary'): React.JSX.Element | null => {
    // Pinned without a window: what a click opens, if it can here.
    const fresh = app.windows.length === 0 ? pinnedApps.get(app.kind) : undefined
    if (app.windows.length === 0 && !fresh) return null
    const Icon = dockKindIcon(app.kind)
    const count = app.open + app.minimised
    const needsYou = app.kind === 'chat' && chatNeedsYou
    const grey = fresh?.grey ?? null
    const name = dockAppLabel(app, needsYou)
    const label = !grey ? name : grey.startsWith(name) ? grey : `${name}: ${grey}`
    return (
      <span key={app.kind} data-dock-app-wrap="" data-dock-side={side}>
        <button
          type="button"
          data-dock-item=""
          data-dock-app={app.kind}
          data-k2-chamfer="control"
          className="k2-focus"
          data-cur={app.kind === focusedApp ? '' : undefined}
          data-dock-needs={needsYou ? '' : undefined}
          aria-label={label}
          title={tip(grey ?? label)}
          aria-disabled={grey ? true : undefined}
          onClick={() => (fresh ? fresh.open() : desktopDockActions().activate(ctx, app))}
          onContextMenu={(e) => void openAppMenu(e, app)}
        >
          <Icon size={DOCK_GLYPH_PX} />
          {count > 0 || needsYou ? <span data-dock-run={app.open === 0 && !needsYou ? 'minimised' : ''} aria-hidden="true" /> : null}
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
  }

  const left = bar.pinned.map((app) => icon(app, 'pinned')).filter((el) => el !== null)
  return (
    <nav
      ref={dockRef as RefObject<HTMLElement>}
      aria-label="App Bar"
      data-desktop-dock=""
      data-dock-state={shown ? 'shown' : 'hidden'}
      data-dock-motion={motion}
      data-dock-pinned={keepShown ? '' : undefined}
      data-material="frost"
      data-frost-static=""
      data-k2-chamfer="surface"
      inert={!shown}
      className="no-drag"
      onMouseDown={(e) => e.stopPropagation()}
      onDoubleClick={(e) => e.stopPropagation()}
      onContextMenu={(e) => void openBarMenu(e)}
      onKeyDown={onKeyDown}
    >
      <div
        ref={rowRef}
        data-dock-row=""
        onFocus={(e) => e.currentTarget.contains(e.target) && keepInSight(e.currentTarget, e.target)}
        onScroll={(e) => noteScrollsOn(e.currentTarget)}
        onWheel={sideways}
      >
      {left}
      {!room.readOnly && <button
        type="button"
        data-dock-item=""
        data-dock-plus=""
        data-k2-chamfer="control"
        className="k2-focus"
        aria-label="Open a window"
        aria-haspopup="dialog"
        aria-expanded={plusMenu.isOpen}
        aria-controls={plusMenu.controls}
        title={tip('Open a window')}
        onClick={(e) => void plusMenu.toggle(e)}
      >
        <PlusIcon size={DOCK_GLYPH_PX} />
      </button>}
      {plusMenu.panel}
      {bar.temporary.length > 0 ? (
        <>
          {left.length > 0 || !room.readOnly ? <span data-dock-sep="" aria-hidden="true" /> : null}
          <span
            ref={rightRef}
            data-dock-temporary=""
            onFocus={(e) => keepInSight(e.currentTarget, e.target)}
            onScroll={(e) => noteScrollsOn(e.currentTarget)}
            onWheel={sideways}
          >
            {bar.temporary.map((app) => icon(app, 'temporary'))}
          </span>
        </>
      ) : null}
      </div>
    </nav>
  )
}
