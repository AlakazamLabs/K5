// Desktop mode's narrow fallback: the desktop's windows as a simple tab strip
// (not the room's TabBar: the desktop keeps its own window bodies, and the
// strip only picks which one shows). Every tab of the room, then the drawer
// apps that are open, in the dock's words and glyphs. A pick brings that
// window up as the dock does (it opens one waiting in the background, brings
// back a minimised one, and focuses it). With "Sessions in the Thread" on
// too, the sessions in the Chat window aren't listed (the Chat tab is).

import { useMemo } from 'react'
import { useRoom, useRoomTabs } from '@/components/Room/RoomContext'
import { desktopKey, useDesktopState } from '@/stores/desktop-mode'
import { useDesktopStack } from '@/stores/desktop-stacking'
import { allDesktopTabs, desktopKindOfTab } from '@/lib/desktop-mode/dock-model'
import { desktopDockActions, focusedTabId } from '@/lib/desktop-mode/dock-actions'
import { DOCK_DRAWER_APPS, DOCK_KIND_ICONS, DOCK_KIND_LABELS } from '@/lib/desktop-mode/dock-kinds'
import { desktopWindowOf } from '@/lib/desktop-mode/apply-ops'
import { TAB_STRIP_HEIGHT } from '@/lib/tab-strip'
import { useTip } from '@/lib/tip'
import { withoutHiddenTabs } from '@/lib/desktop-mode/desktop-sessions'
import { useDesktopSessions } from './useDesktopSessions'

export function DesktopTabStrip(): React.JSX.Element {
  const tip = useTip()
  const room = useRoom()
  const tabs = useRoomTabs((s) => s.tabs)
  const extraGroups = useRoomTabs((s) => s.extraGroups)
  const focusedTab = useRoomTabs(focusedTabId)
  const layoutKey = useRoomTabs((s) => s.activeWorkspaceKey)
  const key = layoutKey ? desktopKey(room.scope.id, layoutKey) : null
  // The focused window, a drawer app's included; the active tab before any.
  const focused = useDesktopStack(key).focused ?? focusedTab
  const state = useDesktopState(key)
  // Sessions in the Chat window (that switch on too) are no tabs here.
  const { hiddenIds } = useDesktopSessions(room, layoutKey, tabs)
  const items = useMemo(() => {
    const out = withoutHiddenTabs(allDesktopTabs(tabs, extraGroups), hiddenIds).map((t) => ({ id: t.id, title: t.title, kind: desktopKindOfTab(t) }))
    for (const app of DOCK_DRAWER_APPS) if (desktopWindowOf(state, app.id)) out.push({ id: app.id, title: '', kind: app.kind })
    return out
  }, [tabs, extraGroups, state, hiddenIds])

  return (
    <div
      role="tablist"
      aria-label="Windows"
      data-desktop-tab-strip=""
      className={`flex ${TAB_STRIP_HEIGHT} flex-shrink-0 items-center gap-1 overflow-x-auto border-b border-[var(--color-border)] px-2`}
    >
      {items.map((it) => {
        const Icon = DOCK_KIND_ICONS[it.kind]
        const name = it.title || DOCK_KIND_LABELS[it.kind]
        const on = it.id === focused
        return (
          <button
            key={it.id}
            type="button"
            role="tab"
            aria-selected={on}
            data-desktop-strip-tab={it.id}
            data-k2-chamfer="control"
            className="k2-focus flex h-7 min-w-0 max-w-[220px] flex-shrink-0 items-center gap-1.5 rounded-[var(--radius-tab)] px-2.5 text-[12px] text-[var(--color-text-secondary)] hover:bg-[var(--color-row-hover)] hover:text-[var(--color-text-primary)] aria-selected:bg-[var(--color-wash-2)] aria-selected:text-[var(--color-text-primary)]"
            title={tip(name)}
            onClick={() => key && desktopDockActions().showWindow({ room, key }, it.id)}
          >
            <Icon size={14} />
            <span className="truncate">{name}</span>
          </button>
        )
      })}
    </div>
  )
}
