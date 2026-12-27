// The + panel: what a new tab (or a new desktop window) can be. A search
// field on top, then the columns (Agents | Apps | New file), then a foot
// line. The tab bar's + and the Desktop dock's + open the same panel; only
// where a pick opens differs (the target).
//
// Keyboard: focus starts in the search field with the default agent marked.
// ↑/↓ move inside a column, ←/→ between columns; on a kind with types (Code
// ›) → or Enter unfolds it in place and ← or Esc folds it again. Typing turns
// the columns into one list of what matches (the first one marked), Enter
// opens the marked row; Esc clears the search first, then closes and gives
// focus back to the +. Tab moves through the panel's own controls.
//
// It never leaves the window: it caps its height to the room above or below
// the + (whichever is larger) and, below the width the columns need side by
// side, it is one scrolling column with the headings.

import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react'
import type { Room } from '@/stores/room'
import type { AgentPreset } from '@/stores/presets'
import { useAnchoredMenu, ANCHORED_MENU_MARGIN } from '@/hooks/useAnchoredMenu'
import { boxScale, cssViewport } from '@/lib/app-zoom'
import { cachedChangesMenuState, probeChangesMenuState, type ChangesMenuState } from '@/stores/git-changes'
import { floatMaterial, MENU_LIST, MENU_ROW } from '@/components/ui/float-material'
import { BetaTag, Tag } from '@/components/ui/Tag'
import { SearchField } from '@/components/ui/SearchField'
import { cx } from '@/components/ui/cx'
import { KeyCombo } from '@/components/KeySymbol'
import AgentIcon from '@/components/AgentIcon/AgentIcon'
import { FEATURE_ICONS } from '@/components/icons/feature-icons'
import { MonitorIcon } from '@/components/icons/K2Icons'
import { isMacPlatform } from '@/lib/desktop-chrome'
import { useTip } from '@/lib/tip'
import { openSettingsPage } from '@/lib/open-settings-page'
import {
  buildPlusColumns,
  columnsFit,
  initialMark,
  isPickable,
  moveMark,
  PLUS_COLUMN_PX,
  searchPlus,
  visibleEntries,
  type PlusColumn,
  type PlusEntry,
  type PlusIcon,
  type PlusMenuInput,
} from './plus-menu-model'
import { runPlusPick, type PlusGates, type PlusTarget } from './plus-menu-actions'
import { notePlusMenuOpen } from './plus-menu-open'
import { KindIcon, PeopleIcon } from './kind-icons'
import { useNewFiles } from './useNewFiles'

/** The people mark's words: a screen reader's and the hover tip's. */
export const OPENS_MULTIPLAYER = 'Opens in multiplayer'

/** Pixels between the + and the panel. */
const GAP = 4

/** Terminal's fill, edge and shadow, as classes so Frost can replace them in
 *  Glass, as the app's other menus do. */
const PANEL_CLASS =
  'bg-[var(--color-bg)] border border-[var(--color-border)] [box-shadow:var(--shadow-3)] [font-family:var(--font-ui)] flex flex-col min-h-0'

/** What the panel itself reads of its room: its server's connection and its
 *  workspace, and its tabs to hear a move. The panel reads it through this
 *  type only; the whole room goes on, untouched, to what makes files and
 *  opens tabs (`useNewFiles`, `runPlusPick`) and to the git probe. */
export type PanelRoom = Pick<Room, 'roomId'> & {
  scope: Pick<Room['scope'], 'connectionKey'>
  tabs: Pick<Room['tabs'], 'subscribe'>
}

export interface PlusMenuPanelProps {
  /** The panel's own id, for the +'s `aria-controls`. */
  id?: string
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
  if ('kind' in icon) return <KindIcon icon={icon.kind} />
  if ('preset' in icon) {
    return icon.preset.emoji ? <span style={{ fontSize: 14, lineHeight: 1 }}>{icon.preset.emoji}</span> : <AgentIcon agent={icon.preset.label} size={14} />
  }
  switch (icon.glyph) {
    case 'terminal':
      return <FEATURE_ICONS.terminal />
    case 'browser':
      return <FEATURE_ICONS.browser className="w-3.5 h-3.5" />
    case 'design':
      return <FEATURE_ICONS.design size={14} />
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
  if ('kind' in icon) return icon.kind
  return 'app'
}

function Row({
  entry,
  rowId,
  marked,
  via,
  open,
  busy,
  indented,
  onMark,
  onPick,
}: {
  entry: PlusEntry
  rowId: string
  marked: boolean
  via: string | null
  /** A kind with types: unfolded now. */
  open?: boolean
  /** Its file is being made. */
  busy?: boolean
  /** A type shown under its unfolded kind (never in results). */
  indented?: boolean
  onMark(): void
  onPick(alt: boolean): void
}): React.JSX.Element {
  const tip = useTip()
  const pickable = isPickable(entry) && !busy
  const greyed = !isPickable(entry) || entry.muted === true
  return (
    <button
      type="button"
      role="option"
      aria-selected={marked}
      id={rowId}
      tabIndex={-1}
      data-plus-item={entry.id}
      data-plus-icon={glyphName(entry.icon)}
      data-plus-default={entry.isDefault ? '' : undefined}
      data-muted={entry.muted ? '' : undefined}
      aria-disabled={pickable ? undefined : true}
      aria-busy={busy || undefined}
      aria-keyshortcuts={entry.shortcut && !entry.hint ? ariaKeys(entry.shortcut) : undefined}
      // The extension gives way first when the row is short of room: then the tip says it.
      title={tip(entry.tooltip ?? (entry.ext ? `${entry.label} (${entry.ext})` : undefined))}
      {...MENU_ROW}
      // The marked row (keys or pointer): its muted words step up to
      // secondary on the band, as in the app's other menus.
      data-highlighted={marked ? '' : undefined}
      className={cx(
        'no-drag flex w-full items-center gap-2 py-1.5 pr-3 text-left type-control whitespace-nowrap overflow-hidden transition-colors',
        indented ? 'pl-8' : 'pl-3',
        greyed ? 'text-[var(--color-text-muted)] opacity-60' : 'text-[var(--color-text-secondary)]',
        pickable ? 'cursor-pointer' : 'cursor-default',
        // Busy keeps the mark: the row still says where you are.
        marked && isPickable(entry) ? 'bg-[var(--color-overlay-soft-border)] text-[var(--color-text-primary)]' : null,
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
      {/* The name never gives way while the row has its room (only at a
          width no column has, it shortens). */}
      <span data-plus-name="" className="max-w-full flex-shrink-0 truncate">
        {entry.label}
      </span>
      {/* A tag stands beside the name, so the extensions keep their own column. */}
      {entry.badge ? /^beta$/i.test(entry.badge) ? <BetaTag data-plus-badge="" /> : <Tag tone="accent" data-plus-badge="">{entry.badge}</Tag> : null}
      {entry.unfolds ? (
        <>
          <span aria-hidden="true" data-plus-unfold="" className="flex-shrink-0 text-[var(--color-text-muted)]">
            {open ? '⌄' : '›'}
          </span>
          {/* An option can't say it is expanded: its name says so. */}
          <span className="sr-only">{open ? ', unfolded' : ', folded'}</span>
        </>
      ) : null}
      {entry.multiplayer ? (
        <span role="img" aria-label={OPENS_MULTIPLAYER} title={tip(OPENS_MULTIPLAYER)} data-plus-multiplayer="" className="inline-flex flex-shrink-0 text-[var(--color-accent)]">
          <PeopleIcon />
        </span>
      ) : null}
      {/* What gives way: one line that wraps out of sight whole, never cut. */}
      <span data-plus-giveway="" className="flex h-[1lh] min-w-0 flex-1 flex-wrap items-center justify-end gap-x-2 overflow-hidden">
        {via && via !== entry.ext ? <span data-plus-via="" className="type-hint text-[var(--color-text-muted)]">{via}</span> : null}
        {!busy && entry.ext ? <span data-plus-ext="" className="type-hint text-[var(--color-text-muted)]">{entry.ext}</span> : null}
        {entry.hint ? (
          <span data-plus-hint="" className="type-hint text-[var(--color-text-muted)]">{entry.hint}</span>
        ) : entry.shortcut ? (
          <span data-plus-shortcut="" className="type-hint text-[var(--color-text-muted)]">
            <KeyCombo combo={entry.shortcut} />
          </span>
        ) : null}
      </span>
      {busy ? (
        <span data-plus-busy="" className="flex-shrink-0 type-hint text-[var(--color-text-muted)]">
          Making…
        </span>
      ) : null}
    </button>
  )
}

/** A box from getBoundingClientRect in CSS px, as this engine reports boxes
 *  (window px in Chromium and WebKit 26 and later, CSS px in WebKit 17 and 18). */
function cssBox(el: Element): { top: number; bottom: number; width: number; height: number } {
  const r = el.getBoundingClientRect()
  const k = boxScale()
  return { top: r.top / k, bottom: r.bottom / k, width: r.width / k, height: r.height / k }
}

/** The room the panel may use: the larger of the space below and above the
 *  +, and the window's width, in CSS px. */
/** The frame the + stands in, when it has one (the Desktop dock): opened
 *  upwards, the panel keeps its gap from the frame's top, not the button's. */
function dockFrameOf(anchor: HTMLElement): Element | null {
  return anchor.closest('[data-desktop-dock]')
}

/** How much higher the dock's frame reaches than its + (CSS px): added to the
 *  gap when the panel opens upwards, so it stands clear of the frame. */
export function frameLift(anchor: HTMLElement): number {
  const frame = dockFrameOf(anchor)
  return frame ? Math.max(0, cssBox(anchor).top - cssBox(frame).top) : 0
}

function roomFor(anchor: HTMLElement): { maxHeight: number; width: number } {
  const vp = cssViewport()
  const r = cssBox(anchor)
  const below = vp.height - ANCHORED_MENU_MARGIN - (r.bottom + GAP)
  const above = r.top - frameLift(anchor) - GAP - ANCHORED_MENU_MARGIN
  return { maxHeight: Math.max(120, Math.floor(Math.max(below, above))), width: vp.width }
}

/** A chord label ("⇧⌘T", "Super+T") in the names a screen reader reads ("Shift+Meta+T"). */
export function ariaKeys(label: string): string {
  const names: Record<string, string> = { '⌘': 'Meta', '⇧': 'Shift', '⌥': 'Alt', '⌃': 'Control', Super: 'Meta', Ctrl: 'Control' }
  const parts = label.includes('+') ? label.split('+') : Array.from(label)
  return parts.map((p) => names[p] ?? p).join('+')
}

/** Calls `fn` when the app zoom changes: it lives in <html>'s style. It does
 *  the same as components/Layout/peek-hooks.ts's; merging the two is for later. */
export function onZoomChange(fn: () => void): () => void {
  if (typeof MutationObserver === 'undefined') return () => {}
  const mo = new MutationObserver(fn)
  mo.observe(document.documentElement, { attributes: true, attributeFilter: ['style'] })
  return () => mo.disconnect()
}

/** How far the list fades at an edge with more beyond it (CSS px). */
export const LIST_FADE_PX = 16

/** The list's own fade: its content (not a band over it) fades out at an
 *  edge where there is more to scroll to, so it works on every ground the
 *  panel draws. Only while it can scroll; written straight to the element,
 *  so a scroll renders nothing. */
/** Under this much left to scroll (CSS px) an edge counts as reached: a
 *  zoomed WebKit stops a list's scroll a fraction of a px short of its end. */
const LIST_END_SLACK_PX = 2

export function fadeListEdges(list: HTMLElement): void {
  const room = list.scrollHeight - list.clientHeight
  const top = room > LIST_END_SLACK_PX && list.scrollTop > LIST_END_SLACK_PX
  const bottom = room > LIST_END_SLACK_PX && list.scrollTop < room - LIST_END_SLACK_PX
  const mask =
    top || bottom
      ? `linear-gradient(to bottom, ${top ? 'transparent' : 'black'} 0, black ${top ? LIST_FADE_PX : 0}px, black calc(100% - ${bottom ? LIST_FADE_PX : 0}px), ${bottom ? 'transparent' : 'black'} 100%)`
      : ''
  const edges = `${top ? 'top' : ''}${top && bottom ? ' ' : ''}${bottom ? 'bottom' : ''}`
  if ((list.getAttribute('data-plus-fade') ?? '') === edges && list.hasAttribute('data-plus-fade')) return
  list.setAttribute('data-plus-fade', edges)
  list.style.setProperty('mask-image', mask)
  list.style.setProperty('-webkit-mask-image', mask)
}

/** A box's own size in CSS px: its rect, read with every scale on it or
 *  above it in the same frame and taken out (Glass grows menus open from
 *  0.96), through the app zoom. */
export function restingSize(el: HTMLElement): { width: number; height: number } {
  const r = cssBox(el)
  let sx = 1
  let sy = 1
  for (let n: Element | null = el; n && n !== document.body && n !== document.documentElement; n = n.parentElement) {
    const cs = getComputedStyle(n)
    if (cs.scale && cs.scale !== 'none') {
      const [x, y] = cs.scale.split(/\s+/).map(Number)
      if (x > 0) sx *= x
      if ((y ?? x) > 0) sy *= y ?? x
    }
    if (cs.transform && cs.transform !== 'none' && typeof DOMMatrixReadOnly === 'function') {
      const m = new DOMMatrixReadOnly(cs.transform)
      sx *= Math.hypot(m.a, m.b) || 1
      sy *= Math.hypot(m.c, m.d) || 1
    }
  }
  return { width: r.width / sx, height: r.height / sy }
}

function stop(e: React.SyntheticEvent): void {
  e.stopPropagation()
}

export function PlusMenuPanel({
  id,
  room: passOn,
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
  const room: PanelRoom = passOn
  const uid = useId().replace(/[^A-Za-z0-9_-]/g, '')
  const searchRef = useRef<HTMLInputElement | null>(null)
  const panelRef = useRef<HTMLDivElement | null>(null)
  const bodyRef = useRef<HTMLDivElement | null>(null)
  const [query, setQuery] = useState('')
  const [optionHeld, setOptionHeld] = useState(altAtOpen)
  const [changes, setChanges] = useState<ChangesMenuState>(() => cachedChangesMenuState(passOn.scope, target.cwd) ?? 'checking')
  const [space, setSpace] = useState(() => roomFor(anchor))
  /** At rest nothing is held: the panel follows what's in it (late rows, the
   *  people marks) up to the window's room. Its last resting size is kept,
   *  and held as a floor only while something goes on (typing, Making…, a
   *  failure or notice line, and at the dock Code unfolded), so the panel
   *  and its search field stay still; it may still grow then, never shrink.
   *  A resize or an app zoom change lets go and reads it again. Opening
   *  upward (the dock) the height is held too: the panel stands on its
   *  bottom edge there. */
  const [held, setHeld] = useState<{ width: number; height?: number } | null>(null)
  const resting = useRef<{ width: number; height: number } | null>(null)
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
  // Opened upwards from the dock, the gap counts from the dock's frame.
  const gap = prefer === 'up' ? GAP + frameLift(anchor) : GAP
  const menu = useAnchoredMenu<HTMLElement>({ open: true, onClose: closeByMenu, gap, width: 'min', minWidth: 0, estimatedHeight: 360, prefer })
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
    probeChangesMenuState(passOn.scope, target.cwd).then(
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
  }, [passOn, target.cwd])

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

  // The room it may use follows the window. At rest the size is read again
  // at once: the panel's own width may not change with the window, so the
  // resize observer wouldn't say so. While something goes on the held size
  // stays (the panel's max width keeps it inside the new room); the narrow
  // list on screen then is never taken for the resting size.
  useLayoutEffect(() => {
    const update = (): void => {
      setSpace((prev) => {
        const next = roomFor(anchor)
        return prev.maxHeight === next.maxHeight && prev.width === next.width ? prev : next
      })
      if (activeRef.current) return
      resting.current = null
      readRest()
    }
    update()
    window.addEventListener('resize', update)
    // The app zoom lives in <html>'s style: a change re-fits as a resize does.
    const stopZoom = onZoomChange(update)
    return () => {
      window.removeEventListener('resize', update)
      stopZoom()
    }
  }, [anchor])

  // Focus into the search field on open.
  useEffect(() => {
    searchRef.current?.focus({ preventScroll: true })
  }, [])

  const files = useNewFiles(passOn, target, close)
  const sandboxHint = optionHeld && gates.canSandbox
  const columns = useMemo<PlusColumn[]>(
    () =>
      buildPlusColumns({
        presets,
        defaultPresetId,
        sandboxHint,
        changes,
        mobile: gates.mobile,
        desktop: gates.desktop,
        chords,
        extraApps,
        newFiles: files.newFiles,
      }).filter((c) => c.entries.length > 0),
    [presets, defaultPresetId, sandboxHint, changes, gates, chords, extraApps, files.newFiles],
  )
  /** The kind with types unfolded now (one at a time). */
  const [unfolded, setUnfolded] = useState<string | null>(null)
  const searching = query.trim().length > 0
  const results = useMemo(() => (searching ? searchPlus(columns, query) : []), [searching, columns, query])
  const shown = useMemo(() => columns.map((c) => ({ ...c, entries: visibleEntries(c.entries, unfolded) })), [columns, unfolded])
  const layout = useMemo(() => (searching ? [results.map((m) => m.entry)] : shown.map((c) => c.entries)), [searching, results, shown])
  // Something goes on: the resting size is held as a floor (see `held`).
  const active = searching || files.busy !== null || files.failure !== null || files.notice !== null || (prefer === 'up' && unfolded !== null)
  const activeRef = useRef(active)
  activeRef.current = active
  /** Read the resting size, only while nothing goes on (what shows while held isn't one). */
  const readRest = useCallback(() => {
    const el = panelRef.current
    if (!el || activeRef.current) return
    const size = restingSize(el)
    if (size.width > 0) resting.current = size
  }, [])
  // A change of size at rest (late rows, the marks, a font) is the next resting size.
  useLayoutEffect(() => {
    readRest()
    const el = panelRef.current
    if (!el || typeof ResizeObserver === 'undefined') return
    const ro = new ResizeObserver(() => readRest())
    ro.observe(el)
    return () => ro.disconnect()
  }, [readRest])
  useLayoutEffect(() => {
    if (!active) {
      // Let go; once the panel is at rest again, what it shows is the resting size.
      if (held) setHeld(null)
      else readRest()
      return
    }
    if (held) return
    const el = panelRef.current
    const size = resting.current ?? (el ? restingSize(el) : null)
    if (size && size.width > 0) setHeld({ width: size.width, height: prefer === 'up' ? size.height : undefined })
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active, held])

  // The list fades at an edge with more beyond it: on scroll (once a frame),
  // when it or what's in it changes size, and when what it shows changes.
  useLayoutEffect(() => {
    const list = bodyRef.current
    if (!list) return
    let frame = 0
    const soon = (): void => {
      if (frame === 0) frame = requestAnimationFrame(() => {
        frame = 0
        fadeListEdges(list)
      })
    }
    fadeListEdges(list)
    list.addEventListener('scroll', soon, { passive: true })
    const ro = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(soon)
    ro?.observe(list)
    for (const child of Array.from(list.children)) ro?.observe(child)
    return () => {
      list.removeEventListener('scroll', soon)
      ro?.disconnect()
      if (frame !== 0) cancelAnimationFrame(frame)
    }
  }, [searching, results, shown])

  const entryById = (id: string | null): PlusEntry | undefined => (id ? columns.flatMap((c) => c.entries).find((e) => e.id === id) : undefined)

  const [marked, setMarked] = useState<string | null>(() => initialMark(columns))
  // Typing marks the first match; clearing marks the default again.
  useEffect(() => {
    if (searching) setMarked(results.find((m) => isPickable(m.entry))?.entry.id ?? null)
    else setMarked(initialMark(columns))
    // Only when the words change, not on every repaint (Changes, Option).
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [query])

  // A search, or the mark leaving the New file column, folds Code again.
  useEffect(() => {
    if (searching) setUnfolded(null)
  }, [searching])
  useEffect(() => {
    if (unfolded && entryById(marked)?.column !== 'files') setUnfolded(null)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [marked])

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

  /** Unfold a kind with types and mark its first type; fold it back. */
  const unfold = (id: string): void => {
    setUnfolded(id)
    const first = columns.flatMap((c) => c.entries).find((e) => e.parent === id)
    if (first) setMarked(first.id)
  }
  const fold = (): void => {
    if (!unfolded) return
    setMarked(unfolded)
    setUnfolded(null)
  }

  const pick = useCallback(
    (id: string, alt: boolean) => {
      // A second click or Enter as it closes acts no more.
      if (closed.current) return
      const entry = columns.flatMap((c) => c.entries).find((e) => e.id === id)
      if (entry?.unfolds) {
        if (unfolded === id) fold()
        else unfold(id)
        return
      }
      // A new file: made here, the panel stays open until it's there.
      if (entry?.make) {
        void files.make(entry)
        return
      }
      close()
      void runPlusPick(passOn, id, target, { sandbox: alt && gates.canSandbox })
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [columns, unfolded, files.make, close, passOn, target, gates.canSandbox],
  )

  const onSearchKey = (e: React.KeyboardEvent<HTMLInputElement>): void => {
    const here = entryById(marked)
    if (!searching && e.key === 'ArrowRight' && here?.unfolds && unfolded !== here.id) {
      e.preventDefault()
      unfold(here.id)
      return
    }
    if (!searching && e.key === 'ArrowLeft' && here?.parent) {
      e.preventDefault()
      fold()
      return
    }
    // One column (a narrow window): ↓ goes on into the next group, and ←/→
    // only unfold and fold (above).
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
      // An unfolded kind folds first.
      if (unfolded) {
        fold()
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
  // The ⌥ line only while an agent row is shown (not over results that are only files).
  const hasAgents = layout.flat().some((e) => e.column === 'agents')
  const footLine = gates.canSandbox && hasAgents ? `Hold ${isMacPlatform() ? '⌥' : 'Alt'} to open an agent in a sandbox` : null
  // The people mark's line, only while a mark is shown.
  const markShown = layout.flat().some((e) => e.multiplayer)
  const tip = useTip()
  const maxWidth = space.width - 2 * ANCHORED_MENU_MARGIN

  const renderRow = (entry: PlusEntry, via: string | null, inColumn: boolean): React.JSX.Element => (
    <div key={entry.id}>
      {entry.groupStart ? <div aria-hidden="true" data-menu-separator="" className="my-1 border-t border-[var(--k2-menu-separator,var(--color-border))]" /> : null}
      {inColumn && entry.subgroup ? (
        <div role="presentation" data-plus-subheading="" className="px-3 pt-2 pb-0.5 type-hint text-[var(--color-text-muted)]">
          {entry.subgroup}
        </div>
      ) : null}
      <Row
        entry={entry}
        rowId={rowId(entry.id)}
        marked={marked === entry.id}
        via={via}
        open={unfolded === entry.id}
        busy={files.busy === entry.id}
        indented={inColumn && Boolean(entry.parent)}
        onMark={() => setMarked(entry.id)}
        onPick={(alt) => pick(entry.id, alt)}
      />
      {files.failure?.id === entry.id ? (
        <p data-plus-failure="" className="px-3 pb-1.5 pl-8 type-hint text-[var(--color-status-error-soft)] whitespace-normal break-words [contain:inline-size]">
          {files.failure.message}
        </p>
      ) : null}
      {files.notice?.id === entry.id ? (
        <div data-plus-notice="" className="px-3 pb-1.5 pl-8 type-hint text-[var(--color-text-secondary)] whitespace-normal break-words [contain:inline-size]">
          {files.notice.message}
          {files.notice.canTurnOn ? (
            <>
              {' '}
              <button
                type="button"
                data-plus-turn-on=""
                className="k2-focus no-drag underline decoration-dotted underline-offset-2 hover:text-[var(--color-text-primary)]"
                title={tip('Settings → Multiplayer')}
                onClick={() => {
                  close()
                  void openSettingsPage('multiplayer')
                }}
              >
                Turn on in Settings
              </button>
            </>
          ) : null}
        </div>
      ) : null}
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
        id={id}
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
        data-plus-held={held ? '' : undefined}
        style={{
          maxHeight: space.maxHeight,
          maxWidth,
          width: wide ? undefined : Math.min(maxWidth, PLUS_COLUMN_PX + 120),
          // Held: a floor, never a fixed size, so late content still fits.
          minWidth: held ? Math.min(held.width, maxWidth) : undefined,
          minHeight: held?.height !== undefined ? Math.min(held.height, space.maxHeight) : undefined,
        }}
        onKeyDown={onPanelKey}
      >
        <div className="flex flex-shrink-0 items-center gap-2 p-2">
          <SearchField
            ref={searchRef}
            className="flex-1"
            quiet
            placeholder="Type to find"
            aria-label="Type to find"
            role="combobox"
            aria-expanded={!(searching && results.length === 0)}
            aria-autocomplete="list"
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
          ref={bodyRef}
          id={`${uid}-body`}
          data-plus-body=""
          // One list for a screen reader: each column (or the results) a
          // named group of options; the search field points at the marked one.
          role={searching && results.length === 0 ? undefined : 'listbox'}
          aria-label={searching && results.length === 0 ? undefined : 'New tab'}
          className={cx('min-h-0 flex-1 overflow-y-auto', wide && !searching ? 'flex flex-row' : 'flex flex-col')}
          // A row brought into view by the keys stays clear of the fade.
          style={{ scrollPaddingBlock: LIST_FADE_PX }}
        >
          {searching ? (
            <div role="group" aria-label="Results" data-plus-results="" {...MENU_LIST}>
              {results.length > 0 ? (
                results.map((m) => renderRow(m.entry, m.via, false))
              ) : (
                <p role="status" data-plus-none="" className="px-3 py-2 type-hint text-[var(--color-text-muted)] whitespace-normal">
                  Nothing matches “{query.trim()}”. Esc clears the search.
                </p>
              )}
            </div>
          ) : (
            shown.map((col, i) => (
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
                <div role="presentation" data-plus-heading-row="" className="flex items-center justify-between gap-2 px-3 pt-1 pb-1">
                  <span id={`${uid}-h-${col.id}`} data-plus-heading="" className="type-hint font-semibold text-[var(--color-text-muted)]">
                    {col.title}
                  </span>
                  {col.shortcut ? (
                    <span data-plus-heading-shortcut="" className="type-hint text-[var(--color-text-muted)]">
                      <KeyCombo combo={col.shortcut} />
                    </span>
                  ) : null}
                </div>
                {col.entries.map((entry) => renderRow(entry, null, true))}
              </div>
            ))
          )}
        </div>
        {/* Outside the list: what a screen reader hears of a pick. */}
        <div role="status" aria-live="polite" className="sr-only" data-plus-live="">
          {files.busy ? `${entryById(files.busy)?.label ?? ''}: Making…` : files.notice ? files.notice.message : ''}
        </div>
        <div role="alert" className="sr-only" data-plus-alert="">
          {files.failure ? files.failure.message : ''}
        </div>
        {footLine || markShown ? (
          <div data-plus-foot="" className="flex flex-shrink-0 flex-wrap items-center justify-between gap-x-4 gap-y-1 border-t border-[var(--k2-menu-separator,var(--color-border))] px-3 py-2 type-hint text-[var(--color-text-muted)]">
            <span data-plus-foot-sandbox="">{footLine}</span>
            {markShown ? (
              <span data-plus-foot-multiplayer="" className="inline-flex items-center gap-1.5">
                <span aria-hidden="true" className="inline-flex text-[var(--color-accent)]">
                  <PeopleIcon />
                </span>
                <span>{OPENS_MULTIPLAYER}.</span>
                {files.settingsOffered ? (
                <button
                  type="button"
                  data-plus-settings=""
                  className="k2-focus no-drag underline decoration-dotted underline-offset-2 hover:text-[var(--color-text-secondary)]"
                  title={tip('Settings → Multiplayer')}
                  onClick={() => {
                    close()
                    void openSettingsPage('multiplayer')
                  }}
                >
                  Choose in Settings
                </button>
                ) : null}
              </span>
            ) : null}
          </div>
        ) : null}
      </div>
    </div>,
  )
}
