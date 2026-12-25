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
//   - The drawers (Files, Agent, Chats, Workspace) are dock apps: windows
//     `app:<drawer>` with the drawer's own body, opened from the dock, a
//     drawer link or a drawer key (`setDesktopDrawers`).
//   - Snap and fill: by a drag to an edge or corner, a double-click on the
//     title, or the snap keys on the focused window (`lib/desktop-mode/snap.ts`).
//   - Each body knows whether it can be seen (placed, not minimised, not
//     wholly behind a window above it) and whether it is the window in
//     front; a terminal only marks its session viewed and takes the keyboard
//     in front.
//   - A window that can't be seen (waiting in the background, minimised, or
//     wholly behind a window above) is `inert` and aria-hidden: Tab never
//     walks into it and no code can focus its terminal. Shown again, it is
//     the same element (the attribute only), so nothing remounts.
//   - With the workspace's "Sessions in the Thread" switch on too, the agent
//     sessions the tab strip leaves out are no windows: the Chat window
//     holds them and swaps its body between them (`DesktopChatBody`,
//     `lib/desktop-mode/desktop-sessions.ts`). Their saved windows stay as
//     they are.
//   - Native pages and GPU surfaces: a browser page in a window that another
//     window overlaps shows a still until it is clear; only the topmost few
//     visible windows' terminals hold a GPU surface (`DESKTOP_GL_SLOTS`), the
//     rest draw with the DOM painter.

import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { useRoom, useRoomTabs } from '@/components/Room/RoomContext'
import { PaneLayout } from '@/components/PaneLayout/PaneLayout'
import { useBackgroundTabLoad } from '@/components/Terminal/backgroundTabs'
import { DesktopGlSlotContext, DesktopWindowOverlappedContext, FrontWindowContext, TabVisibilityContext } from '@/contexts/TabVisibilityContext'
import { useDesktopModeStore, useDesktopState } from '@/stores/desktop-mode'
import { useDesktopStack, useDesktopStackingStore } from '@/stores/desktop-stacking'
import { desktopWindowOf } from '@/lib/desktop-mode/apply-ops'
import { allDesktopTabs } from '@/lib/desktop-mode/dock-model'
import { coveredBy, DESKTOP_GL_SLOTS, overlaps, pxToRect, rectPx, windowPx, type Px } from '@/lib/desktop-mode/geometry'
import { desktopKeyAction, desktopKeysKeptBy } from '@/lib/desktop-mode/snap'
import { useSettingsStore } from '@/stores/settings'
import { desktopKeyFree, desktopOnScreen } from '@/lib/desktop-mode/on-screen'
import { isMacPlatform } from '@/lib/desktop-chrome'
import { announceDesktopWindowMoved } from '@/lib/desktop-mode/window-moved'
import {
  closeWindow,
  columnOf,
  focusWindow,
  minimiseWindow,
  placeWindow,
  setDesktopArea,
  showWindow,
  snapFocused,
  snapWindow,
  toggleFill,
  windowDockActions,
  withoutGeometry,
  type WindowActionContext,
} from '@/lib/desktop-mode/window-actions'
import { desktopDockActions, setDesktopDockActions } from '@/lib/desktop-mode/dock-actions'
import type { Tab } from '@/stores/tabs-types'
import { setDesktopDrawers, desktopDrawerHooks, type DesktopDrawerHooks, type PanelTab } from '@/stores/panels'
import { DESKTOP_APP_IDS, type DesktopAppId } from '@/lib/desktop-mode/types'
import FileTree from '@/components/FileTree/FileTree'
import AgentPanel from '@/components/AgentPanel/AgentPanel'
import ChatHistory from '@/components/ChatHistory/ChatHistory'
import WorkspacePanel from '@/components/WorkspacePanel/WorkspacePanel'
import { DesktopWindowFrame } from './DesktopWindowFrame'
import { useDesktopNarrow } from './DesktopNarrowFrame'
import { DesktopChatBody } from './DesktopChatBody'
import { useDesktopSessionGate, useDesktopSessions } from './useDesktopSessions'
import { redirectHiddenSession, withoutHiddenTabs } from '@/lib/desktop-mode/desktop-sessions'

const NO_TABS: Tab[] = []

/** A drawer's app window: its title (the drawer tab's own word) and body. */
const APPS: Record<DesktopAppId, { title: string; body: (rootPath: string) => React.ReactNode }> = {
  'app:files': { title: 'Files', body: (rootPath) => (rootPath ? <FileTree rootPath={rootPath} /> : null) },
  'app:agent': { title: 'Agent', body: () => <AgentPanel /> },
  'app:history': { title: 'Chats', body: (rootPath) => <ChatHistory projectPath={rootPath} /> },
  'app:workspace': { title: 'Workspace', body: () => <WorkspacePanel /> },
}

const appIdOf = (tab: PanelTab): DesktopAppId => `app:${tab}` as DesktopAppId

/** The window a person works in now: the active tab of the active column. */
function useFocusedTabId(): string | null {
  return useRoomTabs((s) => (s.activeGroupIndex === 0 ? s.activeTabId : s.extraGroups[s.activeGroupIndex - 1]?.activeTabId ?? null))
}

export function DesktopWindows({ desktopKey, rootPath, onCount }: { desktopKey: string; rootPath: string; onCount?: (shown: number) => void }): React.JSX.Element {
  const room = useRoom()
  const mainTabs = useRoomTabs((s) => s.tabs) ?? NO_TABS
  const extraGroups = useRoomTabs((s) => s.extraGroups)
  const workspaceKey = useRoomTabs((s) => s.activeWorkspaceKey)
  // Sessions in the Chat window are no windows (with that switch on).
  const sessions = useDesktopSessions(room, workspaceKey, mainTabs)
  const tabs = useMemo(() => withoutHiddenTabs(allDesktopTabs(mainTabs, extraGroups), sessions.hiddenIds), [mainTabs, extraGroups, sessions.hiddenIds])
  const state = useDesktopState(desktopKey)
  const loaded = useDesktopModeStore((s) => desktopKey in s.desktops)
  const stack = useDesktopStack(desktopKey)
  const focusedTab = useFocusedTabId()
  const layerRef = useRef<HTMLDivElement>(null)
  const outlineRef = useRef<HTMLDivElement>(null)
  const [area, setArea] = useState({ w: 0, h: 0 })
  const ctx: WindowActionContext = useMemo(() => ({ room, key: desktopKey }), [room, desktopKey])
  // Narrow (DesktopNarrowFrame): the windows are tabs; only the front one
  // shows, filling the area. Same elements, style only, so nothing remounts.
  // What the frames and the keys ask goes through one gate there: no
  // geometry (`place`, `move`, `slot`) reaches the shared layout, whatever
  // path asked; minimise, close and focus still work.
  const narrow = useDesktopNarrow()
  const narrowRef = useRef(narrow)
  narrowRef.current = narrow
  const frameCtx = useMemo<WindowActionContext>(
    () => ({ room, key: desktopKey, keep: (ops) => (narrowRef.current ? withoutGeometry(ops) : ops) }),
    [room, desktopKey],
  )

  // The work area's size. A 0x0 measure is the room hidden (display:none),
  // not a size: the last real one stays, so hiding and showing the room
  // changes nothing.
  useLayoutEffect(() => {
    const el = layerRef.current
    if (!el) return
    const measure = (): void => {
      const w = el.clientWidth
      const h = el.clientHeight
      if (w > 0 && h > 0) setArea((a) => (a.w === w && a.h === h ? a : { w, h }))
    }
    measure()
    const ro = new ResizeObserver(measure)
    ro.observe(el)
    return () => ro.disconnect()
  }, [])
  useEffect(() => setDesktopArea(desktopKey, area.w, area.h), [desktopKey, area.w, area.h])

  // The dock (bottom bar) acts through this layer's window actions while it
  // is drawn: each client's stacking decides "most recent".
  // Only this layer's own actions are taken back when it goes (another
  // layer may have set its own since).
  useEffect(() => {
    const mine = { ...windowDockActions }
    setDesktopDockActions(mine)
    return () => {
      if (desktopDockActions() === mine) setDesktopDockActions(null)
    }
  }, [])

  // The drawer apps that have a place (the dock opens them).
  const apps = useMemo(() => DESKTOP_APP_IDS.filter((id) => !!desktopWindowOf(state, id)), [state])
  // Windows on the desktop now (placed, not minimised).
  const up = useMemo(
    () => [...tabs.map((t) => t.id), ...apps].filter((id) => { const e = desktopWindowOf(state, id); return !!e && !e.min }),
    [tabs, apps, state],
  )
  // This client's stacking follows the layout: new arrivals go just below
  // the focused window, gone ones leave.
  useEffect(() => useDesktopStackingStore.getState().reconcile(desktopKey, up), [desktopKey, up])

  // The person's active tab is the window in front: place it when it has
  // no place yet, bring it back when minimised, raise it otherwise. Once
  // per active tab and room (the pair last handled), never because the
  // layout loaded again or the area came back. A tab that lives in the
  // Chat window brings the Chat window up showing it, never a window of
  // its own, and nothing is shown before the saved layout is there.
  const handled = useRef<string | null>(null)
  const hasArea = area.w > 0 && area.h > 0
  useDesktopSessionGate(ctx, sessions, workspaceKey, loaded && hasArea)
  useEffect(() => {
    if (!loaded || !focusedTab || !hasArea) return
    const pair = `${desktopKey}\n${focusedTab}`
    if (handled.current === pair) return
    handled.current = pair
    if (redirectHiddenSession(desktopKey, focusedTab)) return
    const entry = desktopWindowOf(state, focusedTab)
    const s = useDesktopStackingStore.getState().get(desktopKey)
    if (!entry || entry.min) showWindow(ctx, focusedTab)
    else if (s.focused !== focusedTab) focusWindow(ctx, focusedTab)
    // Only when the active tab (or the room) changes, not on every layout tick.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [focusedTab, loaded, hasArea, desktopKey])

  // The drawers are dock apps here: opening a drawer (a link to a file, a
  // drawer key) opens, raises or minimises its window, while this desktop
  // is on screen; otherwise the drawers do it as today.
  useEffect(() => {
    const shown = (): boolean => desktopOnScreen(layerRef.current)
    const hooks: DesktopDrawerHooks = {
      open: (tab) => {
        if (!shown()) return false
        showWindow(ctx, appIdOf(tab))
        return true
      },
      toggle: (tab) => {
        if (!shown()) return false
        const id = appIdOf(tab)
        const entry = desktopWindowOf(useDesktopModeStore.getState().desktops[desktopKey]?.state ?? state, id)
        if (entry && !entry.min && useDesktopStackingStore.getState().get(desktopKey).focused === id) minimiseWindow(ctx, id)
        else showWindow(ctx, id)
        return true
      },
    }
    setDesktopDrawers(hooks)
    return () => {
      if (desktopDrawerHooks() === hooks) setDesktopDrawers(null)
    }
    // `state` is read fresh from the store inside; only the room matters.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [ctx, desktopKey])

  // The snap keys act on the focused window while this desktop is on
  // screen (window-level, in the capture phase, so a terminal doesn't also
  // send them to its program; a dialog keeps them) and not narrow. Otherwise
  // the key goes on as if Desktop mode weren't here.
  useEffect(() => {
    const onKey = (e: KeyboardEvent): void => {
      if (narrowRef.current || !desktopKeyFree(e, layerRef.current)) return
      const action = desktopKeyAction(e, useSettingsStore.getState().keybindings, isMacPlatform())
      if (!action || desktopKeysKeptBy(e.target)) return
      if (snapFocused(frameCtx, action)) {
        e.preventDefault()
        e.stopPropagation()
      }
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [frameCtx])

  const z = useMemo(() => new Map(stack.order.map((id, i) => [id, i + 1])), [stack.order])
  // Narrow shows the focused window; when that one is minimised or has no
  // place (another client, a tab still waiting), the top open window.
  const narrowFront = useMemo(() => {
    const open = new Set(up)
    const want = stack.focused ?? focusedTab
    if (want && open.has(want)) return want
    for (let i = stack.order.length - 1; i >= 0; i--) if (open.has(stack.order[i])) return stack.order[i]
    return up[0] ?? null
  }, [up, stack.focused, stack.order, focusedTab])
  const pxOf = useMemo(() => {
    const m = new Map<string, Px>()
    for (const id of [...tabs.map((t) => t.id), ...apps]) {
      const e = desktopWindowOf(state, id)
      if (!e || e.min || !hasArea) continue
      if (narrow) {
        if (id === narrowFront) m.set(id, { x: 0, y: 0, w: area.w, h: area.h })
        continue
      }
      m.set(id, windowPx(e, area.w, area.h))
    }
    return m
  }, [tabs, apps, state, area.w, area.h, hasArea, narrow, narrowFront])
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
  // A window with any window above over part of it: its browser pages show
  // a still (a native page would paint over the window above).
  const overlapped = useMemo(() => {
    const out = new Set<string>()
    for (const [id, p] of pxOf) {
      const zi = z.get(id) ?? 0
      if ([...pxOf].some(([o, q]) => (z.get(o) ?? 0) > zi && overlaps(p, q))) out.add(id)
    }
    return out
  }, [pxOf, z])
  // The topmost visible windows hold GPU surfaces; the rest use the DOM
  // painter until they come up.
  const glSlots = useMemo(
    () => new Set([...visible].sort((a, b) => (z.get(b) ?? 0) - (z.get(a) ?? 0)).slice(0, DESKTOP_GL_SLOTS)),
    [visible, z],
  )
  useEffect(() => onCount?.(pxOf.size), [pxOf.size, onCount])

  // The Chat window's sessions load like any other body.
  const tabIds = useMemo(() => [...tabs.map((t) => t.id), ...sessions.hiddenIds], [tabs, sessions.hiddenIds])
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
            inert={!visible.has(tab.id)}
            freePx={entry && hasArea ? rectPx(entry.r, area.w, area.h) : px}
            slotted={!!entry?.slot}
            front={front}
            filled={entry?.slot === 'max'}
            fixed={narrow}
            closable={!tab.isSystemAgent && !tab.isPinnedDesign && !tab.isPinnedMobile}
            groupIndex={Math.max(0, columnOf(s, tab.id))}
            outline={outlineRef}
            onFocus={() => focusWindow(ctx, tab.id)}
            onMinimise={() => minimiseWindow(frameCtx, tab.id)}
            onToggleFill={() => toggleFill(frameCtx, tab.id)}
            onClose={() => closeWindow(frameCtx, tab.id)}
            onSnap={(slot) => snapWindow(frameCtx, tab.id, slot)}
            onPlace={(next, how) => {
              placeWindow(frameCtx, tab.id, pxToRect(next, area.w, area.h))
              if (how === 'move') requestAnimationFrame(announceDesktopWindowMoved)
            }}
          >
            <TabVisibilityContext.Provider value={visible.has(tab.id)}>
              <FrontWindowContext.Provider value={front}>
                <DesktopGlSlotContext.Provider value={glSlots.has(tab.id)}>
                  <DesktopWindowOverlappedContext.Provider value={overlapped.has(tab.id)}>
                    {tab.id === sessions.chatTabId ? (
                      <DesktopChatBody chatTabId={tab.id} cwd={rootPath} mainTabs={mainTabs} hiddenIds={sessions.hiddenIds} sessions={sessions.chatSessions} isLoaded={isLoaded} visible={visible.has(tab.id)} />
                    ) : isLoaded(tab.id) ? (
                      <PaneLayout tabId={tab.id} />
                    ) : null}
                  </DesktopWindowOverlappedContext.Provider>
                </DesktopGlSlotContext.Provider>
              </FrontWindowContext.Provider>
            </TabVisibilityContext.Provider>
          </DesktopWindowFrame>
        )
      })}
      {apps.map((id) => {
        const entry = desktopWindowOf(state, id)
        const px = pxOf.get(id) ?? { x: 0, y: 0, w: 0, h: 0 }
        const shown = pxOf.has(id)
        return (
          <DesktopWindowFrame
            key={id}
            id={id}
            title={APPS[id].title}
            px={px}
            area={area}
            z={z.get(id) ?? 0}
            shown={shown}
            inert={!visible.has(id)}
            freePx={entry && hasArea ? rectPx(entry.r, area.w, area.h) : px}
            slotted={!!entry?.slot}
            front={shown && stack.focused === id}
            filled={entry?.slot === 'max'}
            fixed={narrow}
            closable
            groupIndex={0}
            outline={outlineRef}
            onFocus={() => focusWindow(ctx, id)}
            onMinimise={() => minimiseWindow(frameCtx, id)}
            onToggleFill={() => toggleFill(frameCtx, id)}
            onClose={() => closeWindow(frameCtx, id)}
            onSnap={(slot) => snapWindow(frameCtx, id, slot)}
            onPlace={(next, how) => {
              placeWindow(frameCtx, id, pxToRect(next, area.w, area.h))
              if (how === 'move') requestAnimationFrame(announceDesktopWindowMoved)
            }}
          >
            <TabVisibilityContext.Provider value={visible.has(id)}>
              <FrontWindowContext.Provider value={shown && stack.focused === id}>
                <div className="h-full w-full overflow-auto" data-desktop-app={id}>
                  {APPS[id].body(rootPath)}
                </div>
              </FrontWindowContext.Provider>
            </TabVisibilityContext.Provider>
          </DesktopWindowFrame>
        )
      })}
      <div ref={outlineRef} aria-hidden data-desktop-outline="" />
    </div>
  )
}
