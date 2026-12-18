// Desktop mode: the room's tabs as windows on the canvas.
//
//   - One keyed body per tab, every column's tabs, all under ONE parent and
//     in a fixed order: moving, raising, minimising or a snap change style
//     only (left/top/size, z-index, display), so a window never remounts.
//   - Where a window sits comes from the shared layout; which is on top and
//     which has focus from this client's stacking.
//   - A tab with no entry waits "in the background" (an agent or the daemon
//     opened it): not drawn. When the person makes it the active tab (a new
//     tab, a tab key, the dock), it gets a place beside their focused window
//     and comes up on top.
//   - Snap and fill: by a drag to an edge or corner, a double-click on the
//     title, or the snap keys on the focused window (`lib/desktop-mode/snap.ts`).
//   - Each body knows whether it can be seen (placed, not minimised, not
//     wholly behind a window above it) and whether it is the window in
//     front; a terminal only marks its session viewed and takes the keyboard
//     in front.

import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { useRoom, useRoomTabs } from '@/components/Room/RoomContext'
import { PaneLayout } from '@/components/PaneLayout/PaneLayout'
import { useBackgroundTabLoad } from '@/components/Terminal/backgroundTabs'
import { FrontWindowContext, TabVisibilityContext } from '@/contexts/TabVisibilityContext'
import { useDesktopModeStore, useDesktopState } from '@/stores/desktop-mode'
import { useDesktopStack, useDesktopStackingStore } from '@/stores/desktop-stacking'
import { desktopWindowOf } from '@/lib/desktop-mode/apply-ops'
import { allDesktopTabs } from '@/lib/desktop-mode/dock-model'
import { coveredBy, pxToRect, rectPx, windowPx, type Px } from '@/lib/desktop-mode/geometry'
import { desktopKeyAction, desktopKeysKeptBy } from '@/lib/desktop-mode/snap'
import { useSettingsStore } from '@/stores/settings'
import { isMacPlatform } from '@/lib/desktop-chrome'
import { announceDesktopWindowMoved } from '@/lib/desktop-mode/window-moved'
import {
  closeWindow,
  columnOf,
  focusWindow,
  minimiseWindow,
  setDesktopArea,
  showWindow,
  snapFocused,
  snapWindow,
  toggleFill,
  type WindowActionContext,
} from '@/lib/desktop-mode/window-actions'
import type { Tab } from '@/stores/tabs-types'
import { DesktopWindowFrame } from './DesktopWindowFrame'

const NO_TABS: Tab[] = []

/** The window a person works in now: the active tab of the active column. */
function useFocusedTabId(): string | null {
  return useRoomTabs((s) => (s.activeGroupIndex === 0 ? s.activeTabId : s.extraGroups[s.activeGroupIndex - 1]?.activeTabId ?? null))
}

export function DesktopWindows({ desktopKey, onCount }: { desktopKey: string; onCount?: (shown: number) => void }): React.JSX.Element {
  const room = useRoom()
  const mainTabs = useRoomTabs((s) => s.tabs) ?? NO_TABS
  const extraGroups = useRoomTabs((s) => s.extraGroups)
  const workspaceKey = useRoomTabs((s) => s.activeWorkspaceKey)
  const tabs = useMemo(() => allDesktopTabs(mainTabs, extraGroups), [mainTabs, extraGroups])
  const state = useDesktopState(desktopKey)
  const loaded = useDesktopModeStore((s) => desktopKey in s.desktops)
  const stack = useDesktopStack(desktopKey)
  const focusedTab = useFocusedTabId()
  const layerRef = useRef<HTMLDivElement>(null)
  const outlineRef = useRef<HTMLDivElement>(null)
  const [area, setArea] = useState({ w: 0, h: 0 })
  const ctx: WindowActionContext = useMemo(() => ({ room, key: desktopKey }), [room, desktopKey])

  // The work area's size.
  useLayoutEffect(() => {
    const el = layerRef.current
    if (!el) return
    const measure = (): void => setArea({ w: el.clientWidth, h: el.clientHeight })
    measure()
    const ro = new ResizeObserver(measure)
    ro.observe(el)
    return () => ro.disconnect()
  }, [])
  useEffect(() => setDesktopArea(desktopKey, area.w, area.h), [desktopKey, area.w, area.h])

  // Windows on the desktop now (placed, not minimised).
  const up = useMemo(() => tabs.filter((t) => { const e = desktopWindowOf(state, t.id); return !!e && !e.min }).map((t) => t.id), [tabs, state])
  // This client's stacking follows the layout: new arrivals go just below
  // the focused window, gone ones leave.
  useEffect(() => useDesktopStackingStore.getState().reconcile(desktopKey, up), [desktopKey, up])

  // The person's active tab is the window in front: place it when it has
  // no place yet, bring it back when minimised, raise it otherwise.
  useEffect(() => {
    if (!loaded || !focusedTab || area.w <= 0) return
    const entry = desktopWindowOf(state, focusedTab)
    const s = useDesktopStackingStore.getState().get(desktopKey)
    if (!entry || entry.min) showWindow(ctx, focusedTab)
    else if (s.focused !== focusedTab) focusWindow(ctx, focusedTab)
    // Only when the active tab (or the room) changes, not on every layout tick.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [focusedTab, loaded, area.w > 0, desktopKey])

  // The snap keys act on the focused window while this desktop shows
  // (window-level, in the capture phase, so a terminal doesn't also send
  // them to its program; a dialog keeps them).
  useEffect(() => {
    const onKey = (e: KeyboardEvent): void => {
      // Not while the room is hidden (another page, a chat, Home's empty
      // state: its wrapper is aria-hidden) or Settings covers it.
      const layer = layerRef.current
      if (e.isComposing || !layer || layer.closest('[aria-hidden="true"]')) return
      const settings = useSettingsStore.getState()
      if (settings.settingsOpen) return
      const action = desktopKeyAction(e, settings.keybindings, isMacPlatform())
      if (!action || desktopKeysKeptBy(e.target)) return
      if (snapFocused(ctx, action)) {
        e.preventDefault()
        e.stopPropagation()
      }
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [ctx])

  const z = useMemo(() => new Map(stack.order.map((id, i) => [id, i + 1])), [stack.order])
  const pxOf = useMemo(() => {
    const m = new Map<string, Px>()
    for (const t of tabs) {
      const e = desktopWindowOf(state, t.id)
      if (e && !e.min && area.w > 0) m.set(t.id, windowPx(e, area.w, area.h))
    }
    return m
  }, [tabs, state, area.w, area.h])
  // A window wholly behind one window above it can't be seen.
  const visible = useMemo(() => {
    const out = new Set<string>()
    for (const [id, p] of pxOf) {
      const zi = z.get(id) ?? 0
      const above = [...pxOf].filter(([o]) => (z.get(o) ?? 0) > zi).map(([, q]) => q)
      if (!coveredBy(p, above)) out.add(id)
    }
    return out
  }, [pxOf, z])
  useEffect(() => onCount?.(pxOf.size), [pxOf.size, onCount])

  const tabIds = useMemo(() => tabs.map((t) => t.id), [tabs])
  const isLoaded = useBackgroundTabLoad(tabIds, stack.focused ?? focusedTab, workspaceKey)

  return (
    <div ref={layerRef} className="absolute inset-0" data-desktop-windows="">
      {tabs.map((tab) => {
        const entry = desktopWindowOf(state, tab.id)
        const px = pxOf.get(tab.id) ?? { x: 0, y: 0, w: 0, h: 0 }
        const shown = pxOf.has(tab.id)
        const front = shown && stack.focused === tab.id
        const s = room.tabs.getState()
        return (
          <DesktopWindowFrame
            key={tab.id}
            id={tab.id}
            title={tab.title}
            px={px}
            area={area}
            z={z.get(tab.id) ?? 0}
            shown={shown}
            freePx={entry && area.w > 0 ? rectPx(entry.r, area.w, area.h) : px}
            slotted={!!entry?.slot}
            front={front}
            filled={entry?.slot === 'max'}
            closable={!tab.isSystemAgent && !tab.isPinnedDesign && !tab.isPinnedMobile}
            groupIndex={Math.max(0, columnOf(s, tab.id))}
            outline={outlineRef}
            onFocus={() => focusWindow(ctx, tab.id)}
            onMinimise={() => minimiseWindow(ctx, tab.id)}
            onToggleFill={() => toggleFill(ctx, tab.id)}
            onClose={() => closeWindow(ctx, tab.id)}
            onSnap={(slot) => snapWindow(ctx, tab.id, slot)}
            onPlace={(next, how) => {
              void useDesktopModeStore.getState().apply(desktopKey, [{ op: 'move', id: tab.id, r: pxToRect(next, area.w, area.h) }]).catch(() => {})
              if (how === 'move') requestAnimationFrame(announceDesktopWindowMoved)
            }}
          >
            <TabVisibilityContext.Provider value={visible.has(tab.id)}>
              <FrontWindowContext.Provider value={front}>{isLoaded(tab.id) ? <PaneLayout tabId={tab.id} /> : null}</FrontWindowContext.Provider>
            </TabVisibilityContext.Provider>
          </DesktopWindowFrame>
        )
      })}
      <div ref={outlineRef} aria-hidden data-desktop-outline="" />
    </div>
  )
}
