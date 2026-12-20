// The held-docs list: what the tab bar's held-docs button opens. The docs
// agents have open in this workspace, grouped by agent (a doc two agents
// hold shows under each). Each row: the file, its folder, Editing (a dot in
// the agent's presence colour: the daemon's `editing`, or a live claim) or
// Viewing, and since when.
//
// A row opens its doc the way the Files drawer does (`openFileAsTab`): the
// tab joins the workspace's shared layout and is selected in this window
// only (selection is per window), and the tab joins the live doc as any file
// tab does. A doc that already has a tab is just shown.
//
// Menu semantics: arrows, Home and End move, Enter opens, Escape closes and
// gives focus back to the button, Tab leaves. Floats on the app's popover
// layer (`useAnchoredMenu`) with the popover material, so the theme's tokens
// style it in every look.

import { useEffect, useMemo, useRef, useState } from 'react'
import { useStore } from 'zustand'
import type { AnchoredMenu } from '@/hooks/useAnchoredMenu'
import { floatMaterial, MENU_LIST, MENU_ROW } from '@/components/ui/float-material'
import { LiveAvatar } from '@/components/LiveView/shell/LiveAvatar'
import { OTHERS_FIRST, presenceSlots, PRESENCE_TOKEN, type PresenceSlot } from '@/lib/live-view/shared/presence-slots'
import { agentColour, groupByAgent, hiddenCount, isEditing, sinceLabel, splitDocPath, tabsHoldFile, withLocalTabs, type HeldDocRow } from '@/lib/held-docs/held-docs'
import { useHeldDocsFeed } from '@/stores/held-docs-feed'
import { openHeldDoc } from '@/lib/held-docs/open-held-doc'
import type { Room } from '@/stores/room'

/** How often the open list re-reads its clock ("12 min"). */
const LIST_CLOCK_MS = 15_000

const MENU_ITEM = '[role="menuitem"]'

/** What Tab can land on (as useAnchoredMenu counts it). */
const TABBABLE =
  'a[href], button:not([disabled]), input:not([disabled]):not([type="hidden"]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'

/** The first stop after `anchor` in the page's Tab order, outside the list. */
function stopAfter(anchor: HTMLElement): HTMLElement | null {
  for (const el of document.querySelectorAll<HTMLElement>(TABBABLE)) {
    if (el.tabIndex < 0 || el.closest('[inert]') || el.closest('[data-held-docs-list]') || anchor.contains(el)) continue
    if (anchor.compareDocumentPosition(el) & Node.DOCUMENT_POSITION_FOLLOWING) return el
  }
  return null
}

export function HeldDocsList({
  menu,
  room,
  feedKey,
  root,
  onClose,
  onReadNow,
}: {
  menu: AnchoredMenu<HTMLButtonElement>
  room: Pick<Room, 'tabs' | 'projects'>
  feedKey: string
  root: string
  onClose: () => void
  /** Read the daemon's answer now (the list opened without one, or Try again). */
  onReadNow: () => void
}): React.JSX.Element | null {
  const feed = useHeldDocsFeed((s) => s.entries[feedKey]?.snap ?? null)
  const status = useHeldDocsFeed((s) => s.entries[feedKey]?.status ?? 'loading')
  // No answer yet, or the last read failed: ask now, rather than wait for
  // the first read's delay. Never say "none" without an answer.
  const answered = feed !== null
  useEffect(() => {
    if (!answered) onReadNow()
    // Once, as it opens.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])
  // A doc this workspace's layout already holds a tab for counts as having
  // one, as on the button.
  const tabs = useStore(room.tabs, (s) => s.tabs)
  const extraGroups = useStore(room.tabs, (s) => s.extraGroups)
  const snap = useMemo(() => withLocalTabs(feed, root, (abs) => tabsHoldFile({ tabs, extraGroups }, abs)), [feed, root, tabs, extraGroups])
  const groups = useMemo(() => groupByAgent(snap), [snap])
  const projects = useStore(room.projects, (s) => s.projects)
  const [now, setNow] = useState(() => Date.now())
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), LIST_CLOCK_MS)
    return () => clearInterval(id)
  }, [])
  // Each agent in its own colour, its sidebar avatar's; an agent the room
  // doesn't list takes a presence colour, kept while the list is open.
  const slotsRef = useRef<Map<string, PresenceSlot>>(new Map())
  const slots = useMemo(() => {
    slotsRef.current = presenceSlots(slotsRef.current, groups.map((g) => g.agentId), OTHERS_FIRST)
    return slotsRef.current
  }, [groups])

  const boxRef = useRef<HTMLDivElement | null>(null)
  const listRef = useRef<HTMLDivElement | null>(null)
  const empty = groups.length === 0
  /** No rows to show: an empty answer, no answer yet, or a failed read. */
  const note: 'empty' | 'loading' | 'error' | null = !answered ? (status === 'error' ? 'error' : 'loading') : empty ? 'empty' : null
  // Focus goes to the first row (or Try again), else to the box, so Escape
  // always comes back to the button.
  useEffect(() => {
    const first = listRef.current?.querySelector<HTMLElement>(MENU_ITEM) ?? boxRef.current?.querySelector<HTMLElement>('[data-held-docs-retry]')
    ;(first ?? boxRef.current)?.focus({ preventScroll: true })
  }, [empty, note])

  const closeToButton = (): void => {
    onClose()
    menu.anchorRef.current?.focus({ preventScroll: true })
  }

  const open = (row: HeldDocRow): void => {
    onClose()
    openHeldDoc(room, root, row.doc.path)
  }

  const onKeyDown = (e: React.KeyboardEvent): void => {
    if (e.key === 'Escape') {
      e.preventDefault()
      e.stopPropagation()
      closeToButton()
      return
    }
    // Tab leaves the list as it leaves any menu: Shift+Tab back to the
    // button, Tab on to whatever follows the button. Never to the page body.
    if (e.key === 'Tab') {
      e.preventDefault()
      const anchor = menu.anchorRef.current
      const to = anchor ? (e.shiftKey ? anchor : (stopAfter(anchor) ?? anchor)) : null
      onClose()
      to?.focus({ preventScroll: true })
      return
    }
    const items = Array.from(listRef.current?.querySelectorAll<HTMLElement>(MENU_ITEM) ?? [])
    if (items.length === 0) return
    const at = items.indexOf(document.activeElement as HTMLElement)
    let next: number | null = null
    if (e.key === 'ArrowDown') next = at < 0 ? 0 : (at + 1) % items.length
    else if (e.key === 'ArrowUp') next = at <= 0 ? items.length - 1 : at - 1
    else if (e.key === 'Home') next = 0
    else if (e.key === 'End') next = items.length - 1
    if (next === null) return
    e.preventDefault()
    items[next].focus({ preventScroll: true })
  }

  const hidden = hiddenCount(snap)
  return menu.portal(
    <div ref={menu.menuRef} style={menu.style} data-k2-chamfer-float="menu" className="no-drag" data-held-docs-list="">
      <div
        ref={boxRef}
        data-k2-chamfer="surface"
        {...floatMaterial('popover')}
        // Its rows take the menu rows' shape (MENU_LIST, MENU_ROW).
        data-k2-menu=""
        role={note ? 'dialog' : undefined}
        aria-label={note ? 'Docs agents have open' : undefined}
        aria-busy={note === 'loading' ? true : undefined}
        data-held-docs-note={note ?? undefined}
        tabIndex={-1}
        className="flex max-h-[min(480px,calc(var(--k2-vh)*0.7))] w-[min(360px,calc(var(--k2-vw)-16px))] flex-col border border-[var(--color-border)] bg-[var(--color-bg)] outline-none [box-shadow:var(--shadow-3)]"
        onKeyDown={onKeyDown}
      >
        <div className="px-3 pb-1 pt-2.5">
          <div className="type-name font-semibold text-[var(--color-text-primary)]">Docs agents have open</div>
          <div className="type-hint text-[var(--color-text-muted)]" role={note === 'loading' || note === 'error' ? 'status' : undefined}>
            {note === 'loading'
              ? 'Checking…'
              : note === 'error'
                ? "Couldn't check which docs agents have open."
                : note === 'empty'
                  ? 'No agent has a doc open right now.'
                  : hidden === 0
                    ? 'Each one has a tab.'
                    : `${hidden} open without a tab`}
          </div>
          {note === 'empty' ? <div className="type-hint mt-1 text-[var(--color-text-muted)]">When an agent opens a doc without a tab, it shows here.</div> : null}
          {note === 'error' ? (
            <button
              type="button"
              data-held-docs-retry=""
              data-k2-focus=""
              onClick={onReadNow}
              className="type-hint -ml-2 mt-1 rounded-[var(--radius-control)] px-2 py-1 font-medium text-[var(--color-accent-text)] hover:bg-[var(--color-wash-1)] focus:outline-none"
            >
              Try again
            </button>
          ) : null}
        </div>
        {note ? (
          <div className="pb-2" />
        ) : (
          <div ref={listRef} role="menu" aria-label="Docs agents have open" {...MENU_LIST} className="min-h-0 overflow-y-auto">
            {groups.map((g) => {
              const own = agentColour(g.agentId, projects)
              const slot = own ? undefined : slots.get(g.agentId)
              const colour = own ?? (slot ? PRESENCE_TOKEN[slot] : 'var(--color-text-muted)')
              return (
                <div key={g.agentId} role="group" aria-label={g.name} data-held-docs-group={g.agentId} data-agent-colour={colour} className="pb-1 pt-1.5">
                  <div aria-hidden="true" className="flex items-center gap-2 px-2 pb-1 pt-1">
                    <LiveAvatar person={{ name: g.name, kind: 'agent', colour: own ?? '', away: false, presence: slot }} size={18} />
                    <span className="type-control truncate font-semibold text-[var(--color-text-primary)]">
                      {g.name}
                      {g.sidecar ? <span className="font-normal text-[var(--color-text-muted)]"> · {g.sidecar}</span> : null}
                    </span>
                  </div>
                  {g.rows.map((row) => (
                    <HeldDocRowItem key={`${g.agentId}:${row.doc.path}`} row={row} colour={colour} now={now} onOpen={open} />
                  ))}
                </div>
              )
            })}
          </div>
        )}
      </div>
    </div>,
  )
}

/** A plain page: the row is a file, nothing more (a file-type glyph read as a button). */
function PlainFileGlyph(): React.JSX.Element {
  return (
    <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.2" className="text-[var(--color-text-muted)]">
      <path d="M3 1.1H8.4L11 3.7V12.9H3Z" />
      <path d="M8.4 1.1V3.7H11" />
    </svg>
  )
}

function HeldDocRowItem({ row, colour, now, onOpen }: { row: HeldDocRow; colour: string; now: number; onOpen: (row: HeldDocRow) => void }): React.JSX.Element {
  const { name, folder } = splitDocPath(row.doc.path)
  const editing = isEditing(row.agent)
  const since = sinceLabel(row.agent.openedAt, now)
  const action = row.doc.hasTab ? 'Show' : 'Open'
  const state = editing ? 'Editing' : 'Viewing'
  return (
    <button
      type="button"
      role="menuitem"
      data-held-doc-row={row.doc.path}
      data-has-tab={row.doc.hasTab ? '' : undefined}
      data-editing={editing ? '' : undefined}
      aria-label={`${action} ${name}${folder ? ` in ${folder}` : ''}: ${state}${since ? ` ${since}` : ''}${row.doc.hasTab ? ', has a tab' : ''}`}
      data-k2-focus=""
      {...MENU_ROW}
      onClick={() => onOpen(row)}
      className="group flex w-full items-center gap-2.5 px-2 py-1.5 text-left transition-colors hover:bg-[var(--color-wash-1)] focus:outline-none focus-visible:bg-[var(--color-wash-1)]"
    >
      <span aria-hidden="true" className="flex h-4 w-4 flex-shrink-0 items-center justify-center">
        <PlainFileGlyph />
      </span>
      <span className="flex min-w-0 flex-1 flex-col">
        <span className="flex min-w-0 items-baseline gap-1.5">
          {/* The name keeps its room; a long folder gives way first. */}
          <span className="type-control max-w-[75%] flex-shrink-0 truncate text-[var(--color-text-primary)]">{name}</span>
          {folder ? <span className="type-hint min-w-0 truncate text-[var(--color-text-muted)]">in {folder}</span> : null}
        </span>
        <span className="type-hint flex items-center gap-1.5 text-[var(--color-text-muted)]">
          {editing ? (
            <span className="flex items-center gap-1 text-[var(--color-text-secondary)]">
              <span data-held-doc-dot="" className="inline-block h-1.5 w-1.5 rounded-[var(--radius-status)]" style={{ backgroundColor: colour }} />
              Editing
            </span>
          ) : (
            <span>Viewing</span>
          )}
          {since ? (
            <>
              <span aria-hidden="true">·</span>
              <span data-held-doc-since="">{since}</span>
            </>
          ) : null}
          {row.doc.hasTab ? (
            <>
              <span aria-hidden="true">·</span>
              <span>has a tab</span>
            </>
          ) : null}
        </span>
      </span>
      {/* On the lit row (hover, keyboard focus) the action takes the primary
          ink: the accent as text falls under 4.5:1 on the lit fill in Glass
          dark. The focus ring stays the accent. */}
      <span
        aria-hidden="true"
        data-held-doc-action=""
        className="type-hint flex-shrink-0 font-medium text-[var(--color-accent-text)] group-hover:text-[var(--color-text-primary)] group-focus-visible:text-[var(--color-text-primary)]"
      >
        {action}
      </span>
    </button>
  )
}
