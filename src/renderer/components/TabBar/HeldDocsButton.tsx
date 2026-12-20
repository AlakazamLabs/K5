// The held-docs button: top right of the workspace's tab bar, just right of
// the column-split button, on the rightmost column's bar only (the bar at the
// workspace's top-right corner), so one button and one feed per workspace
// shown, however many columns.
//
// Agents can work in a doc without a tab for it. The button counts the docs
// agents hold in this workspace that have no tab, as the daemon says
// (`stores/held-docs-feed.ts`): a quiet icon at 0, a badge otherwise (the
// page tabs' badge: muted ink, the accent while an agent is editing one). It
// opens the list (`HeldDocsList.tsx`). While the list is open the button
// shows pressed. The accent badge is the primary button's pair
// (`--color-accent-fill` under `--color-on-accent`), 4.5:1 in every look.
//
// Cheap at rest: a memoised component of its own, outside the tab strip's
// per-tab render, reading a count and a flag from the feed. The list mounts
// only while open; the button runs no timer.

import { memo, useCallback, useEffect, useState } from 'react'
import { useStore } from 'zustand'
import type { Room } from '@/stores/room'
import { useRoomProjects } from '@/components/Room/RoomContext'
import { useAnchoredMenu } from '@/hooks/useAnchoredMenu'
import { useTip } from '@/lib/tip'
import { badgeText, PAGE_TAB_BADGE_START } from '@/components/TopBar/PageTab'
import { heldDocsLabel, hiddenSummary, tabsHoldFile } from '@/lib/held-docs/held-docs'
import { heldDocsKey, readHeldDocsNow, subscribeHeldDocs, useHeldDocsFeed } from '@/stores/held-docs-feed'
import { HeldDocsList } from './HeldDocsList'

/** Two stacked pages, the split button's size and weight. */
function HeldDocsGlyph(): React.JSX.Element {
  return (
    <svg aria-hidden="true" width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.3">
      <path d="M3.5 2.65V0.65H9.2L11.35 2.8V9.35H8.35" />
      <path d="M0.65 2.65H6.2L8.35 4.8V11.35H0.65Z" />
    </svg>
  )
}

/** The workspace the bar shows: its id (the feed's key) and folder. */
function useWorkspace(room: Room, cwd: string): { id: string; root: string } | null {
  const id = useRoomProjects((ps) => (ps.find((p) => p.path === cwd || p.workspaces.some((w) => w.worktreePath === cwd)) ?? ps.find((p) => p.id === room.activeProjectId()))?.id ?? null)
  const root = useRoomProjects((ps) => ps.find((p) => p.id === id)?.path ?? null)
  return id ? { id, root: root ?? cwd } : null
}

export const HeldDocsButton = memo(function HeldDocsButton({ room, cwd }: { room: Room; cwd: string }): React.JSX.Element | null {
  const ws = useWorkspace(room, cwd)
  return ws ? <HeldDocsButtonFor room={room} workspace={ws.id} root={ws.root} /> : null
})

export function HeldDocsButtonFor({ room, workspace, root }: { room: Room; workspace: string; root: string }): React.JSX.Element | null {
  const tip = useTip()
  const key = heldDocsKey(room.scope, workspace)
  useEffect(() => subscribeHeldDocs(room.scope, workspace, root), [room.scope, workspace, root])
  const status = useHeldDocsFeed((s) => s.entries[key]?.status ?? 'loading')
  const unsupported = status === 'unsupported'
  const snap = useHeldDocsFeed((s) => s.entries[key]?.snap ?? null)
  // The daemon's count, less docs this workspace's layout already holds a
  // tab for (a doc just opened leaves at once). With nothing held without a
  // tab, the selector returns 0 without looking at a tab. The daemon's
  // `editing`, so no timer here: it says when editing ends.
  const summary = useStore(room.tabs, (t) => hiddenSummary(snap, root, (abs) => tabsHoldFile(t, abs)))
  const count = summary >> 1
  const editing = (summary & 1) === 1
  const [open, setOpen] = useState(false)

  // The list never outlives its workspace, or a server without the route.
  useEffect(() => setOpen(false), [key])
  useEffect(() => {
    if (unsupported) setOpen(false)
  }, [unsupported])

  const close = useCallback(() => setOpen(false), [])
  // Menu semantics: Tab doesn't walk into the list (Down or Enter does), and
  // the list itself sends Tab on past the button (HeldDocsList). The list
  // sizes itself to the window, so no minimum here.
  const menu = useAnchoredMenu<HTMLButtonElement>({ open, onClose: close, width: 'min', minWidth: 0, align: 'end', gap: 2, estimatedHeight: 280 })

  if (unsupported) return null
  // No answer yet: name it without claiming a count.
  const label = status === 'ready' ? heldDocsLabel(count) : 'Docs agents have open without a tab'
  const text = badgeText(count)
  return (
    <>
      <button
        type="button"
        ref={menu.anchorRef}
        data-held-docs-button=""
        data-count={count}
        aria-label={label}
        title={tip(label)}
        aria-haspopup="menu"
        aria-expanded={open}
        data-open={open ? '' : undefined}
        className={`flex h-full w-9 flex-shrink-0 items-center justify-center outline-none transition-colors hover:bg-[var(--color-bg-elevated)] hover:text-[var(--color-text-secondary)] focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-[var(--color-accent-text)] ${
          open
            ? 'bg-[var(--color-bg-elevated)] text-[var(--color-text-primary)]'
            : count > 0
              ? 'text-[var(--color-text-secondary)]'
              : 'text-[var(--color-text-muted)]'
        }`}
        // Like split: the list opens a doc in the focused column, so a
        // press here doesn't make this column the focused one.
        onMouseDown={(e) => e.stopPropagation()}
        onClick={() => setOpen((o) => !o)}
        // Down arrow opens it too, as other menu buttons do.
        onKeyDown={(e) => {
          if (e.key === 'ArrowDown' && !open) {
            e.preventDefault()
            setOpen(true)
          }
        }}
      >
        <span className="relative flex h-4 w-6 items-center justify-center">
          <HeldDocsGlyph />
          {text !== null && (
            <span
              data-testid="held-docs-badge"
              data-editing={editing ? '' : undefined}
              className={`absolute z-[1] -top-1.5 ${PAGE_TAB_BADGE_START} min-w-[14px] h-[14px] flex items-center justify-center text-[8px] font-bold rounded-[var(--radius-badge)] px-0.5 ${
                editing
                  ? 'bg-[var(--color-accent-fill)] text-[var(--color-on-accent)]'
                  : 'bg-[var(--color-text-muted)] text-[var(--color-bg)]'
              }`}
            >
              {text}
            </span>
          )}
        </span>
      </button>
      {open && <HeldDocsList menu={menu} room={room} feedKey={key} root={root} onClose={close} onReadNow={() => readHeldDocsNow(room.scope, workspace)} />}
    </>
  )
}
