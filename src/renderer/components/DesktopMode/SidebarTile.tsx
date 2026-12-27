// The sidebar's agent tile, the phone's Home tile (lib/desktop-mode/sidebar-tiles.ts
// holds its sizes): one picture with the phone's rim, one status mark on its
// lower right, the plain unread dot in the gap left of it, the steady
// needs-you ring round it, the server pill over its bottom edge and the
// name under it, on a calm plate when selected. Shared by the Server view's
// tiles (DesktopSidebarTiles.tsx) and Home's (Home/HomeTiles.tsx), with
// or without Desktop mode; every rule of its look sits under `.dsl-root`
// (desktop-sidebar-tiles.css), so nothing here draws outside a tiles view.

import { useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react'
import type { ProjectWithWorkspaces } from '@/stores/projects'
import { useWorkspaceThreadUnread } from '@/stores/unread'
import { primaryScope } from '@/kessel/server-scope'
import { useTip } from '@/lib/tip'
import { useAgentStatus } from '@/components/AgentStatus/useAgentStatus'
import ProjectAvatar from '@/components/Sidebar/ProjectAvatar'
import { ELLIPSIS } from '@/components/FileTree/middleEllipsis'
import { PILL_BELOW, SELECTED_LINE_AT, TILE_LETTER_SCALE, underlineLength, selectedLineColour, pillMarkPlace, pillMaxWidth, pillNameGap, tileMark, type TileMark, type TileMetrics } from '@/lib/desktop-mode/sidebar-tiles'
import { TileMarkView } from './TileMark'
import './desktop-sidebar-tiles.css'

/** The element's laid-out width (0 until measured), and its width inside
 *  its edge lines (clientWidth; 0 until measured). */
export function useWidth<T extends HTMLElement>(): [React.RefObject<T | null>, number, number] {
  const ref = useRef<T>(null)
  const [w, setW] = useState(0)
  const [inner, setInner] = useState(0)
  useLayoutEffect(() => {
    const el = ref.current
    if (!el) return
    const update = (): void => {
      setW(el.getBoundingClientRect().width)
      setInner(el.clientWidth)
    }
    update()
    if (typeof ResizeObserver === 'undefined') return
    const ro = new ResizeObserver(update)
    ro.observe(el)
    return () => ro.disconnect()
  }, [])
  return [ref, w, inner]
}

// ── The page colour (the selected line's contrast) ──────────────────────

/** The sidebar's own fill as RGB, read once per look (a probe on the
 *  nav's fill token; a translucent fill laid over the window colour).
 *  Null where there is no page to read (tests). */
let pageCache: { key: string; rgb: [number, number, number] | null } | null = null
function readRgb(css: string): [number, number, number, number] | null {
  const m = /rgba?\(([^)]+)\)/.exec(css)
  if (!m) return null
  const [r, g, b, a] = m[1].split(/[ ,/]+/).filter(Boolean).map(Number)
  return [r, g, b, Number.isFinite(a) ? a : 1]
}
function pageRgb(): [number, number, number] | null {
  if (typeof document === 'undefined') return null
  const h = document.documentElement
  const key = `${h.getAttribute('data-style')}|${h.getAttribute('data-scheme')}|${h.getAttribute('data-palette')}`
  if (pageCache?.key === key) return pageCache.rgb
  const probe = (bg: string): [number, number, number, number] | null => {
    const el = document.createElement('span')
    el.style.background = bg
    document.body.appendChild(el)
    const got = readRgb(getComputedStyle(el).backgroundColor)
    el.remove()
    return got
  }
  const fill = probe('var(--tile-fill, var(--color-bg-surface))')
  const under = probe('var(--color-bg)')
  let rgb: [number, number, number] | null = null
  if (fill) {
    const [r, g, b, a] = fill
    rgb = a >= 1 || !under ? [r, g, b] : ([0, 1, 2].map((i) => Math.round(fill[i] * a + under[i] * (1 - a))) as [number, number, number])
  }
  pageCache = { key, rgb }
  return rgb
}

// ── The name: shrunk, then cut at its end ───────────────────────────────

let measureCtx: CanvasRenderingContext2D | null = null
function measurer(font: string): (t: string) => number {
  if (!measureCtx && typeof document !== 'undefined') measureCtx = document.createElement('canvas').getContext('2d')
  return (t: string) => {
    if (!measureCtx) return t.length * 7
    measureCtx.font = font
    return measureCtx.measureText(t).width
  }
}

/** The body's font, read once per style (a style switch can change it). */
let bodyFont: { style: string | null; family: string } | null = null
function nameFamily(): string {
  const style = document.documentElement.getAttribute('data-style')
  if (!bodyFont || bodyFont.style !== style) bodyFont = { style, family: getComputedStyle(document.body).fontFamily || 'system-ui' }
  return bodyFont.family
}

/** Fitted names by font, weight, size, width and name: a tile's render
 *  (a status or unread change) measures nothing it has measured before. A
 *  font that finishes loading clears it. */
const fitted = new Map<string, { text: string; size: number }>()
let fontsWatched = false

/** The name at its size, else shrunk to 85% (the watch's floor, never
 *  under 11px), else cut at its end with an ellipsis, keeping as much of
 *  its start as fits (the words people read and search by). Cut by
 *  characters, so an emoji is never split. The tile's tip and accessible
 *  name keep the whole name. */
function fittedName(name: string, size: number, weight: number, maxWidth: number): { text: string; size: number } {
  if (typeof document === 'undefined' || maxWidth <= 0) return { text: name, size }
  if (!fontsWatched && typeof document.fonts?.addEventListener === 'function') {
    fontsWatched = true
    document.fonts.addEventListener('loadingdone', () => fitted.clear())
  }
  const family = nameFamily()
  const key = `${family}|${weight}|${size}|${maxWidth}|${name}`
  const hit = fitted.get(key)
  if (hit) return hit
  if (fitted.size > 512) fitted.clear()
  const fit = measureName(name, size, weight, maxWidth, family)
  fitted.set(key, fit)
  return fit
}

function measureName(name: string, size: number, weight: number, maxWidth: number, family: string): { text: string; size: number } {
  const at = (px: number): ((t: string) => number) => measurer(`${weight} ${px}px ${family}`)
  if (at(size)(name) <= maxWidth) return { text: name, size }
  const small = Math.max(11, Math.round(size * 0.85 * 2) / 2)
  const m = at(small)
  if (m(name) <= maxWidth) return { text: name, size: small }
  const chars = Array.from(name)
  for (let keep = chars.length - 1; keep >= 2; keep--) {
    const text = chars.slice(0, keep).join('').trimEnd() + ELLIPSIS
    if (m(text) <= maxWidth) return { text, size: small }
  }
  return { text: (chars[0] ?? '') + ELLIPSIS, size: small }
}

// ── Marks ────────────────────────────────────────────────────────────────

// The mark itself is TileMark.tsx (the collapsed sidebar's pictures use it too).

/** What the tile says is waiting: Thread messages unread (`count`, all
 *  muted or not) and cards waiting on you (`waiting`), as the rows' badge. */
export interface TileUnread {
  count: number
  muted: boolean
  waiting?: number
}

/** The unread dot, the phone's: a plain dot (no ring) in the gap left of
 *  the picture, clear of it, centred on it, for any number unread or cards
 *  waiting on you (accent; grey when only muted messages are unread). No
 *  figures and no orange on a tile: every count is words in the tile's tip
 *  and accessible name. */
function UnreadDot({ m, unread }: { m: TileMetrics; unread: TileUnread }): React.JSX.Element | null {
  const cards = (unread.waiting ?? 0) > 0
  if (unread.count <= 0 && !cards) return null
  const muted = unread.muted && !cards
  return (
    <span
      className="dsl-dot"
      data-tile-unread={muted ? 'muted' : 'unread'}
      aria-hidden
      style={{ left: -m.dotPull, top: (m.picture - m.dot) / 2, width: m.dot, height: m.dot, background: muted ? 'var(--dsl-muted)' : 'var(--dsl-unread)' }}
    />
  )
}



// ── A tile ───────────────────────────────────────────────────────────────

export interface TileViewProps {
  /** The row's id (`data-sidebar-tile`). */
  id: string
  name: string
  /** The picture at `m.picture` (an agent's, a person's, a channel's). */
  avatar: ReactNode
  m: TileMetrics
  mark: TileMark | null
  /** The mark's own words (its tip and accessible name). */
  markTitle?: string
  unread: TileUnread | null
  /** The name under the picture; without it the name is the tip. */
  named: boolean
  selected: boolean
  onOpen: () => void
  onContextMenu: (e: React.MouseEvent) => void
  /** The tile's width (the name's room is this less 4px a side). */
  width: number
  nameGap: number
  padY: number
  /** The server the row is on, as the server picker names it: a pill under
   *  the picture (the phone's Home grid), its whole name its own tip, and
   *  ", on <server>" in the tile's accessible name. */
  server?: string | null
  /** Offline or gone: the picture drawn at the rows' dimmed strength (the
   *  pill and the name stay readable). */
  dimmed?: boolean
  /** Why it can't be reached now ("Depot is offline"): in place of the
   *  action in the tip and of ", on <server>" in the accessible name. */
  why?: string | null
  /** What a click does, when it isn't plainly "open" (another server's row):
   *  after the state in the tip. */
  action?: string | null
  /** More attributes for the tile's own button (the Home row's address). */
  attrs?: Record<string, string | undefined>
  /** The row's own colour (the agent's avatar colour): the selected line's.
   *  None: the accent. */
  color?: string | null
}

/** One tile, from what it shows: the Server view's agents and every kind of
 *  Home row draw through this. */
export function TileView(p: TileViewProps): React.JSX.Element {
  const tip = useTip()
  const { m, mark, unread, server, width, named } = p
  // The phone's name: semibold whatever is unread (the dot says it); the
  // selected tile's a touch stronger.
  const weight = p.selected ? 700 : 600
  const fit = named ? fittedName(p.name, m.name, weight, width - 8) : null
  // What the tile shows of the name ('' with no name drawn): the tip then
  // carries the whole name whatever the setting, as a cut-off name's does.
  const shown = fit ? fit.text : ''
  const markTitle = p.markTitle ?? ''
  const waiting = unread?.waiting ?? 0
  const hasUnread = !!unread && (unread.count > 0 || waiting > 0)
  // The state in the marks' own words (the rows' tips): the tip and the
  // accessible name both carry it, so a hover says what the mark means.
  const said = [p.name, mark ? markTitle : '', unread && unread.count > 0 ? `${unread.count} unread${unread.muted ? ' (muted)' : ''}` : '', waiting > 0 ? `${waiting} waiting on you` : ''].filter(Boolean)
  const on = server ? `on ${server}` : ''
  const label = [...said, p.why || on].filter(Boolean).join(', ')
  const tipText = [...said, p.why || p.action || ''].filter(Boolean).join(' · ')
  return (
    <button
      type="button"
      className="dsl-tile no-drag"
      data-sidebar-tile={p.id}
      data-tile-status={mark ?? 'idle'}
      data-tile-dimmed={p.dimmed ? '' : undefined}
      data-row-drag-handle=""
      data-k2-focus=""
      data-sel-line={SELECTED_LINE_AT}
      {...p.attrs}
      aria-current={p.selected ? 'true' : undefined}
      aria-label={label}
      title={shown !== p.name ? tipText : tip(tipText)}
      onClick={p.onOpen}
      onContextMenu={p.onContextMenu}
      style={{ width, paddingTop: p.padY, paddingBottom: p.padY, '--dsl-sel': p.color ? selectedLineColour(p.color, pageRgb()) : 'var(--color-accent-text)' } as CSSProperties}
    >
      <span className="dsl-plate" data-k2-chamfer="surface" aria-hidden />
      <span className="dsl-pic" style={{ width: m.picture, height: m.picture }}>
        {p.avatar}
        {hasUnread && <UnreadDot m={m} unread={unread!} />}
        {mark && <TileMarkView mark={mark} m={m} title={markTitle} place={server ? pillMarkPlace(m.picture) : undefined} />}
        {/* The selected line under the picture (SELECTED_LINE_AT 'picture'):
            in the gap above the name, under the pill when there is one. */}
        <span className="dsl-sel dsl-sel-pic" aria-hidden style={{ top: m.picture + (server ? PILL_BELOW + 1.5 : 2) }} />
        {server && (
          // The server pill: over the picture's bottom edge, centred, cut
          // with an ellipsis at the tile's width less a margin (the phone's
          // 84px at most; its tip and the tile's accessible name keep the
          // whole name).
          <span className="dsl-chip" data-tile-server="" data-k2-chamfer="chip" aria-hidden title={tip(server)} style={{ maxWidth: pillMaxWidth(width) }}>
            {server}
          </span>
        )}
      </span>
      {fit && (
        // The name, and the selected line under it: as wide as the name.
        <span className="dsl-label" style={{ maxWidth: width - 8 }}>
          <span
            className="dsl-name"
            data-tile-name=""
            style={{ fontSize: fit.size, lineHeight: `${Math.round(m.name * 1.25)}px`, fontWeight: weight, marginTop: server ? Math.max(p.nameGap, pillNameGap(m.picture)) : p.nameGap, maxWidth: width - 8 }}
          >
            {shown}
          </span>
          <span className="dsl-sel dsl-sel-name" aria-hidden style={{ width: underlineLength(m.picture) }} />
        </span>
      )}
    </button>
  )
}

/** An agent on this window's server as a tile: its own status, unread and
 *  picture. */
export function AgentTile({
  project,
  onOpen,
  onContextMenu,
  ...rest
}: Omit<TileViewProps, 'id' | 'name' | 'avatar' | 'mark' | 'markTitle' | 'unread' | 'onOpen' | 'onContextMenu'> & {
  project: ProjectWithWorkspaces
  onOpen: (p: ProjectWithWorkspaces) => void
  onContextMenu: (e: React.MouseEvent, projectId: string) => void
}): React.JSX.Element {
  const view = useAgentStatus(primaryScope(), { projectId: project.id, path: project.path, heartbeatEnabled: project.heartbeatEnabled })
  const unread = useWorkspaceThreadUnread(project.id)
  const mark = tileMark(view)
  return (
    <TileView
      {...rest}
      id={project.id}
      name={project.name}
      mark={mark}
      markTitle={mark === 'working' ? view.workingTitle || 'Working' : view.title}
      unread={unread && (unread.unread > 0 || unread.waiting > 0) ? { count: unread.unread, muted: !!unread.muted, waiting: unread.waiting } : null}
      onOpen={() => onOpen(project)}
      onContextMenu={(e) => onContextMenu(e, project.id)}
      color={project.color}
      avatar={
        <ProjectAvatar
          projectPath={project.path}
          projectName={project.name}
          projectColor={project.color}
          projectId={project.id}
          iconUrl={project.iconUrl}
          size={rest.m.picture}
          letterScale={TILE_LETTER_SCALE}
          tile
        />
      }
    />
  )
}
