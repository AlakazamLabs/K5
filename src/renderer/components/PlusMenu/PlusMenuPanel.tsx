// The + panel: what a new tab (or a new desktop window) can be. A search
// field on top, then the columns (Agents | Apps), then a foot line. The
// tab bar's + and the Desktop dock's + open the same panel; only where a
// pick opens differs (the target).
//
// Keyboard: focus starts in the search field with the default agent marked.
// ↑/↓ move inside a column, ←/→ between columns; typing turns the columns
// into one list of what matches (the first one marked), Enter opens the
// marked row; Esc clears the search first, then closes and gives focus back
// to the +. Tab moves through the panel's own controls.
//
// It never leaves the window: it caps its height to the room above or below
// the + (whichever is larger) and, below the width the columns need side by
// side, it is one scrolling column with the headings.

import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react'
import type { Room } from '@/stores/room'
import type { AgentPreset } from '@/stores/presets'
import { useAnchoredMenu, ANCHORED_MENU_MARGIN } from '@/hooks/useAnchoredMenu'
import { clientRectToCss, cssViewport } from '@/lib/app-zoom'
import { cachedChangesMenuState, probeChangesMenuState, type ChangesMenuState } from '@/stores/git-changes'
import { floatMaterial, MENU_LIST, MENU_ROW } from '@/components/ui/float-material'
import { BetaTag, Tag } from '@/components/ui/Tag'
import { SearchField } from '@/components/ui/SearchField'
import { cx } from '@/components/ui/cx'
import { KeyCombo } from '@/components/KeySymbol'
import AgentIcon from '@/components/AgentIcon/AgentIcon'
import { FEATURE_ICONS } from '@/components/icons/feature-icons'
import { MonitorIcon, PencilIcon } from '@/components/icons/K2Icons'
import { isMacPlatform } from '@/lib/desktop-chrome'
import { useTip } from '@/lib/tip'
import {
  buildPlusColumns,
  columnsFit,
  initialMark,
  isPickable,
  moveMark,
  PLUS_COLUMN_PX,
  searchPlus,
  type PlusColumn,
  type PlusEntry,
  type PlusIcon,
  type PlusMenuInput,
} from './plus-menu-model'
import { runPlusPick, type PlusGates, type PlusTarget } from './plus-menu-actions'
import { notePlusMenuOpen } from './plus-menu-open'

/** Pixels between the + and the panel. */
const GAP = 4

/** Terminal's fill, edge and shadow, as classes so Frost can replace them in
 *  Glass, as the app's other menus do. */
const PANEL_CLASS =
  'bg-[var(--color-bg)] border border-[var(--color-border)] [box-shadow:var(--shadow-3)] [font-family:var(--font-ui)] flex flex-col min-h-0'

export interface PlusMenuPanelProps {
  room: Room
  /** The + that opened it: the panel is placed against it and focus goes back to it. */
  anchor: HTMLElement
  target: PlusTarget
  presets: AgentPreset[]
  defaultPresetId: string | null
  gates: PlusGates
  chords: PlusMenuInput['chords']
  extraApps?: PlusMenuInput['extraApps']
  /** Option was down on the click that opened it. */
  altAtOpen: boolean
  /** The side it opens toward when both fit (the dock opens upward). */
  prefer?: 'down' | 'up'
  onClose(): void
}

function Glyph({ icon }: { icon: PlusIcon | undefined }): React.JSX.Element | null {
  if (!icon) return null
  if ('node' in icon) return <>{icon.node}</>
  if ('preset' in icon) {
    return icon.preset.emoji ? <span style={{ fontSize: 14, lineHeight: 1 }}>{icon.preset.emoji}</span> : <AgentIcon agent={icon.preset.label} size={14} />
  }
  switch (icon.glyph) {
    case 'terminal':
      return <FEATURE_ICONS.terminal />
    case 'file':
      return <PencilIcon size={14} />
    case 'browser':
      return <FEATURE_ICONS.browser className="w-3.5 h-3.5" />
    case 'design':
      return <FEATURE_ICONS.design size={14} />
    case 'board':
      return <FEATURE_ICONS.board size={14} />
    case 'mobile':
      return <FEATURE_ICONS.mobile size={14} />
    case 'desktop':
      return <MonitorIcon size={14} />
    case 'changes':
      return <FEATURE_ICONS.changes />
  }
}

function glyphName(icon: PlusIcon | undefined): string | undefined {
  if (!icon) return undefined
  if ('glyph' in icon) return icon.glyph
  if ('preset' in icon) return 'preset'
  return 'app'
}

function Row({
  entry,
  rowId,
  marked,
  via,
  onMark,
  onPick,
}: {
  entry: PlusEntry
  rowId: string
  marked: boolean
  via: string | null
  onMark(): void
  onPick(alt: boolean): void
}): React.JSX.Element {
  const tip = useTip()
  const pickable = isPickable(entry)
  const greyed = !pickable || entry.muted === true
  return (
    <button
      type="button"
      id={rowId}
      tabIndex={-1}
      data-plus-item={entry.id}
      data-plus-icon={glyphName(entry.icon)}
      data-plus-default={entry.isDefault ? '' : undefined}
      data-muted={entry.muted ? '' : undefined}
      aria-disabled={pickable ? undefined : true}
      aria-keyshortcuts={entry.shortcut && !entry.hint ? ariaKeys(entry.shortcut) : undefined}
      title={tip(entry.tooltip)}
      {...MENU_ROW}
      // The marked row (keys or pointer): its muted words step up to
      // secondary on the band, as in the app's other menus.
      data-highlighted={marked ? '' : undefined}
      className={cx(
        'no-drag flex w-full items-center gap-2 px-3 py-1.5 text-left type-control whitespace-nowrap overflow-hidden transition-colors',
        greyed ? 'text-[var(--color-text-muted)] opacity-60' : 'text-[var(--color-text-secondary)]',
        pickable ? 'cursor-pointer' : 'cursor-default',
        marked && pickable ? 'bg-[var(--color-overlay-soft-border)] text-[var(--color-text-primary)]' : null,
      )}
      // Focus stays in the search field.
      onMouseDown={(e) => e.preventDefault()}
      onMouseEnter={() => {
        if (pickable) onMark()
      }}
      onClick={(e) => {
        if (pickable) onPick(e.altKey)
      }}
    >
      <span aria-hidden="true" className="inline-flex w-3.5 h-3.5 flex-shrink-0 items-center justify-center">
        <Glyph icon={entry.icon} />
      </span>
      <span className="min-w-0 flex-1 truncate">{entry.label}</span>
      {via ? <span data-plus-via="" className="flex-shrink-0 type-hint text-[var(--color-text-muted)]">{via}</span> : null}
      {entry.hint ? (
        <span data-plus-hint="" className="flex-shrink-0 type-hint text-[var(--color-text-muted)]">{entry.hint}</span>
      ) : entry.shortcut ? (
        <span data-plus-shortcut="" className="flex-shrink-0 type-hint text-[var(--color-text-muted)]">
          <KeyCombo combo={entry.shortcut} />
        </span>
      ) : null}
      {entry.badge ? /^beta$/i.test(entry.badge) ? <BetaTag /> : <Tag tone="accent">{entry.badge}</Tag> : null}
    </button>
  )
}

/** The room the panel may use: the larger of the space below and above the
 *  +, and the window's width, in CSS px. */
function roomFor(anchor: HTMLElement): { maxHeight: number; width: number } {
  const vp = cssViewport()
  const r = clientRectToCss(anchor.getBoundingClientRect())
  const below = vp.height - ANCHORED_MENU_MARGIN - (r.bottom + GAP)
  const above = r.top - GAP - ANCHORED_MENU_MARGIN
  return { maxHeight: Math.max(120, Math.floor(Math.max(below, above))), width: vp.width }
}

/** A chord label ("⇧⌘T", "Super+T") in the names a screen reader reads ("Shift+Meta+T"). */
export function ariaKeys(label: string): string {
  const names: Record<string, string> = { '⌘': 'Meta', '⇧': 'Shift', '⌥': 'Alt', '⌃': 'Control', Super: 'Meta', Ctrl: 'Control' }
  const parts = label.includes('+') ? label.split('+') : Array.from(label)
  return parts.map((p) => names[p] ?? p).join('+')
}

function stop(e: React.SyntheticEvent): void {
  e.stopPropagation()
}

export function PlusMenuPanel({
  room,
  anchor,
  target,
  presets,
  defaultPresetId,
  gates,
  chords,
  extraApps,
  altAtOpen,
  prefer = 'down',
  onClose,
}: PlusMenuPanelProps): React.JSX.Element | null {
  const uid = useId().replace(/[^A-Za-z0-9_-]/g, '')
  const searchRef = useRef<HTMLInputElement | null>(null)
  const panelRef = useRef<HTMLDivElement | null>(null)
  const [query, setQuery] = useState('')
  const [optionHeld, setOptionHeld] = useState(altAtOpen)
  const [changes, setChanges] = useState<ChangesMenuState>(() => cachedChangesMenuState(room.scope, target.cwd) ?? 'checking')
  const [space, setSpace] = useState(() => roomFor(anchor))
  const closed = useRef(false)

  const close = useCallback(() => {
    if (closed.current) return
    closed.current = true
    onClose()
  }, [onClose])

  // Esc caught outside the field (focus left in the panel or nowhere) also gives focus back to the +.
  const closeByMenu = useCallback(() => {
    const at = document.activeElement
    close()
    if (!at || at === document.body || panelRef.current?.contains(at)) anchor.focus({ preventScroll: true })
  }, [close, anchor])
  const menu = useAnchoredMenu<HTMLElement>({ open: true, onClose: closeByMenu, gap: GAP, width: 'min', minWidth: 0, estimatedHeight: 360, prefer })
  // The + is the anchor; set before the menu's layout effect places it.
  menu.anchorRef.current = anchor

  useEffect(() => notePlusMenuOpen(close), [close])

  // The room moved to another server or workspace while open: what it would
  // make or open belongs to the old one, so it closes.
  useEffect(() => {
    const where = (): string => `${room.scope.connectionKey}|${room.roomId() ?? ''}`
    const opened = where()
    return room.tabs.subscribe(() => {
      if (where() !== opened) close()
    })
  }, [room, close])

  // Changes is always listed; paint from the last answer at once, then ask
  // git on the room's server and repaint in place if it moved.
  useEffect(() => {
    let live = true
    probeChangesMenuState(room.scope, target.cwd).then(
      (state) => {
        if (live) setChanges(state)
      },
      (err: unknown) => {
        console.warn('[plus-menu] git/info for the + panel failed', err)
        // Keep a cached answer if there is one; else stop saying "Checking…".
        if (live) setChanges((s) => (s === 'checking' ? 'error' : s))
      },
    )
    return () => {
      live = false
    }
  }, [room, target.cwd])

  // Option held, live while open: presets then say "open in sandbox".
  useEffect(() => {
    const onKeyDown = (ev: KeyboardEvent): void => {
      if (ev.key === 'Alt') setOptionHeld(true)
      else if (ev.key !== 'Enter') setOptionHeld(ev.altKey)
    }
    const onKeyUp = (ev: KeyboardEvent): void => {
      if (ev.key === 'Alt') setOptionHeld(false)
    }
    const onBlur = (): void => setOptionHeld(false)
    window.addEventListener('keydown', onKeyDown, true)
    window.addEventListener('keyup', onKeyUp, true)
    window.addEventListener('blur', onBlur)
    return () => {
      window.removeEventListener('keydown', onKeyDown, true)
      window.removeEventListener('keyup', onKeyUp, true)
      window.removeEventListener('blur', onBlur)
    }
  }, [])

  // The room it may use follows the window.
  useLayoutEffect(() => {
    const update = (): void => setSpace((prev) => {
      const next = roomFor(anchor)
      return prev.maxHeight === next.maxHeight && prev.width === next.width ? prev : next
    })
    update()
    window.addEventListener('resize', update)
    return () => window.removeEventListener('resize', update)
  }, [anchor])

  // Focus into the search field on open.
  useEffect(() => {
    searchRef.current?.focus({ preventScroll: true })
  }, [])

  const sandboxHint = optionHeld && gates.canSandbox
  const columns = useMemo<PlusColumn[]>(
    () =>
      buildPlusColumns({
        presets,
        defaultPresetId,
        sandboxHint,
        changes,
        mobile: gates.mobile,
        board: gates.board,
        desktop: gates.desktop,
        chords,
        extraApps,
      }).filter((c) => c.entries.length > 0),
    [presets, defaultPresetId, sandboxHint, changes, gates, chords, extraApps],
  )
  const searching = query.trim().length > 0
  const results = useMemo(() => (searching ? searchPlus(columns, query) : []), [searching, columns, query])
  const layout = useMemo(() => (searching ? [results.map((m) => m.entry)] : columns.map((c) => c.entries)), [searching, results, columns])

  const [marked, setMarked] = useState<string | null>(() => initialMark(columns))
  // Typing marks the first match; clearing marks the default again.
  useEffect(() => {
    if (searching) setMarked(results.find((m) => isPickable(m.entry))?.entry.id ?? null)
    else setMarked(initialMark(columns))
    // Only when the words change, not on every repaint (Changes, Option).
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [query])

  // The list moved under a search (Changes answered): keep the mark on a row that's there.
  useEffect(() => {
    if (searching && marked && !results.some((m) => m.entry.id === marked)) setMarked(results.find((m) => isPickable(m.entry))?.entry.id ?? null)
  }, [searching, results, marked])

  const rowId = (id: string): string => `${uid}-row-${id.replace(/[^A-Za-z0-9_-]/g, '_')}`

  useEffect(() => {
    if (!marked) return
    const el = document.getElementById(rowId(marked))
    if (el && typeof el.scrollIntoView === 'function') el.scrollIntoView({ block: 'nearest' })
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [marked])

  const pick = useCallback(
    (id: string, alt: boolean) => {
      // A second click or Enter as it closes acts no more.
      if (closed.current) return
      close()
      void runPlusPick(room, id, target, { sandbox: alt && gates.canSandbox })
    },
    [close, room, target, gates.canSandbox],
  )

  const onSearchKey = (e: React.KeyboardEvent<HTMLInputElement>): void => {
    // One column (a narrow window): ↓ goes on into the next group, and ←/→
    // move nothing.
    if (!wide && !searching && (e.key === 'ArrowLeft' || e.key === 'ArrowRight')) {
      e.preventDefault()
      return
    }
    if (e.key === 'ArrowUp' || e.key === 'ArrowDown' || ((e.key === 'ArrowLeft' || e.key === 'ArrowRight') && !searching)) {
      e.preventDefault()
      const keys = wide ? layout : [layout.flat()]
      setMarked((m) => moveMark(keys, m, e.key as 'ArrowUp' | 'ArrowDown' | 'ArrowLeft' | 'ArrowRight'))
      return
    }
    if (e.key === 'Enter') {
      e.preventDefault()
      const entry = layout.flat().find((x) => x.id === marked)
      if (entry && isPickable(entry)) pick(entry.id, e.altKey)
    }
  }

  // Esc: with words, the search field clears them first (and keeps the key);
  // else, from anywhere in the panel, it clears what's left or closes and
  // gives focus back to the +. Tab moves through the panel's own controls.
  const onPanelKey = (e: React.KeyboardEvent<HTMLDivElement>): void => {
    if (e.key === 'Escape') {
      if (e.defaultPrevented) return
      e.preventDefault()
      if (query) {
        setQuery('')
        searchRef.current?.focus({ preventScroll: true })
        return
      }
      close()
      anchor.focus({ preventScroll: true })
      return
    }
    if (e.key !== 'Tab' || !panelRef.current) return
    const stops = Array.from(panelRef.current.querySelectorAll<HTMLElement>('input, button:not([disabled]), [tabindex]:not([tabindex="-1"])')).filter(
      (el) => el.tabIndex >= 0,
    )
    if (stops.length === 0) return
    e.preventDefault()
    const at = stops.indexOf(document.activeElement as HTMLElement)
    const next = e.shiftKey ? (at <= 0 ? stops.length - 1 : at - 1) : (at + 1) % stops.length
    stops[next].focus()
  }

  const wide = columnsFit(space.width, columns.length)
  const hasAgents = columns.some((c) => c.id === 'agents')
  const footLine = gates.canSandbox && hasAgents ? `Hold ${isMacPlatform() ? '⌥' : 'Alt'} to open an agent in a sandbox` : null
  const maxWidth = space.width - 2 * ANCHORED_MENU_MARGIN

  const renderRow = (entry: PlusEntry, via: string | null): React.JSX.Element => (
    <div key={entry.id}>
      {entry.groupStart ? <div role="separator" data-menu-separator="" className="my-1 border-t border-[var(--k2-menu-separator,var(--color-border))]" /> : null}
      <Row
        entry={entry}
        rowId={rowId(entry.id)}
        marked={marked === entry.id}
        via={via}
        onMark={() => setMarked(entry.id)}
        onPick={(alt) => pick(entry.id, alt)}
      />
    </div>
  )

  return menu.portal(
    <div
      ref={menu.menuRef}
      style={menu.style}
      data-k2-chamfer-float="menu"
      className="no-drag"
      // The panel is portalled, but React still bubbles its events to the
      // +'s ancestors (a column's focus, a bar's double-click, the dock's
      // keys): they stop here.
      onMouseDown={stop}
      onClick={stop}
      onDoubleClick={stop}
      onContextMenu={stop}
      onKeyDown={stop}
    >
      <div
        ref={panelRef}
        role="dialog"
        // The +'s own words: "New tab" from the tab bar, "Open a window" from the dock.
        aria-label={anchor.getAttribute('aria-label') ?? 'New tab'}
        data-plus-menu=""
        data-plus-layout={wide ? 'columns' : 'one'}
        data-k2-chamfer="surface"
        {...floatMaterial('popover', 'frost')}
        // Rows take the menu's shape when lit (MENU_ROW).
        data-k2-menu=""
        className={PANEL_CLASS}
        style={{ maxHeight: space.maxHeight, maxWidth, width: wide ? undefined : Math.min(maxWidth, PLUS_COLUMN_PX + 120) }}
        onKeyDown={onPanelKey}
      >
        <div className="flex flex-shrink-0 items-center gap-2 p-2">
          <SearchField
            ref={searchRef}
            className="flex-1"
            placeholder="Type to find"
            aria-label="Type to find"
            aria-controls={`${uid}-body`}
            aria-activedescendant={marked ? rowId(marked) : undefined}
            autoComplete="off"
            spellCheck={false}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={onSearchKey}
          />
          {!query ? (
            <span aria-hidden="true" className="flex-shrink-0 pr-1 type-hint text-[var(--color-text-muted)]">
              esc
            </span>
          ) : null}
        </div>
        <div
          id={`${uid}-body`}
          data-plus-body=""
          className={cx('min-h-0 flex-1 overflow-y-auto', wide && !searching ? 'flex flex-row' : 'flex flex-col')}
        >
          {searching ? (
            <div role="group" aria-label="Results" data-plus-results="" {...MENU_LIST}>
              {results.length > 0 ? (
                results.map((m) => renderRow(m.entry, m.via))
              ) : (
                <p role="status" data-plus-none="" className="px-3 py-2 type-hint text-[var(--color-text-muted)] whitespace-normal">
                  Nothing matches “{query.trim()}”. Esc clears the search.
                </p>
              )}
            </div>
          ) : (
            columns.map((col, i) => (
              <div
                key={col.id}
                role="group"
                aria-labelledby={`${uid}-h-${col.id}`}
                data-plus-column={col.id}
                className={cx(
                  'flex flex-col',
                  wide ? 'min-w-0 flex-1' : null,
                  i > 0 ? (wide ? 'border-l border-[var(--k2-menu-separator,var(--color-border))]' : 'border-t border-[var(--k2-menu-separator,var(--color-border))]') : null,
                )}
                style={wide ? { minWidth: PLUS_COLUMN_PX } : undefined}
                {...MENU_LIST}
              >
                <div id={`${uid}-h-${col.id}`} data-plus-heading="" className="px-3 pt-1 pb-1 type-hint font-medium text-[var(--color-text-muted)]">
                  {col.title}
                </div>
                {col.entries.map((entry) => renderRow(entry, null))}
              </div>
            ))
          )}
        </div>
        {footLine ? (
          <div data-plus-foot="" className="flex-shrink-0 border-t border-[var(--k2-menu-separator,var(--color-border))] px-3 py-2 type-hint text-[var(--color-text-muted)]">
            {footLine}
          </div>
        ) : null}
      </div>
    </div>,
  )
}
