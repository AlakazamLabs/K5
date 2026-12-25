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
import { showsNeedsYouRing } from '@/lib/agent-status'
import ProjectAvatar from '@/components/Sidebar/ProjectAvatar'
import { chamferCutFor } from '@/components/Thread/chamfer'
import { ELLIPSIS } from '@/components/FileTree/middleEllipsis'
import { PILL_BELOW, SELECTED_LINE_AT, TILE_LETTER_SCALE, underlineLength, TILE_RAIL_EXTRA_PX, cutRing, selectedLineColour, pillMarkPlace, pillMaxWidth, pillNameGap, tileMark, type TileMark, type TileMetrics } from '@/lib/desktop-mode/sidebar-tiles'
import './desktop-sidebar-tiles.css'

/** The rail is as wide as the window buttons (desktop-lights.css): the
 *  shell's rail width, which ends the buttons' own gap after the green one
 *  (`--k2-rail-w`, 78px, 84px where they are nudged in from a rounded
 *  corner), else the same rule here (the Windows strip, the web), never
 *  under today's 48px. */
export const TILE_RAIL_BASE = 'var(--k2-rail-w, max(48px, calc(var(--dm-lights-end, 69px) + var(--dm-lights-gap, 9px))))'
/** The tiles' rail: that width and TILE_RAIL_EXTRA_PX more (the window
 *  buttons keep their place at its left). */
export const TILE_RAIL_WIDTH = `calc(${TILE_RAIL_BASE} + ${TILE_RAIL_EXTRA_PX}px)`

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

const MARK_FILL: Record<'failed' | 'done' | 'working' | 'monitoring', string> = {
  failed: 'var(--dsl-err)',
  done: 'var(--dsl-ok)',
  working: 'var(--dsl-work)',
  monitoring: 'var(--dsl-mon)',
}

/** Terminal's needs-you: its sharp triangle without its "!" (the
 *  page-colour backing, and the plate's wash over it as on the discs'
 *  rings), and with its heavy "!" cut out. */
const TRIANGLE_SOLID = 'M12 6.349 L19.256 18.3 L4.744 18.3 Z'
const TRIANGLE_CUT = 'M12 6.349 L19.256 18.3 L4.744 18.3 Z M10.2 10.2 h3.6 v4.2 h-3.6 Z M10.2 14.8 h3.6 v3.2 h-3.6 Z'
/** Glass's needs-you: the phone's (ActivityMark.tsx), lucide's TriangleAlert
 *  outline with its rounded corners and its lighter "!" cut out (even-odd),
 *  full size in its 24-unit box; and the outline alone for its backing. */
const TRIANGLE_ROUND = 'M21.73 18l-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3z'
const TRIANGLE_ROUND_CUT = TRIANGLE_ROUND + 'M13 9a1 1 0 0 0-2 0v4a1 1 0 0 0 2 0z' + 'M13 17a1 1 0 0 0-2 0a1 1 0 0 0 2 0z'
/** Done and failed: the phone's check and cross, cut out of the badge disc
 *  (scaled 0.62 about the centre, 2.6 units of weight, square caps, mitred). */
const CHECK_PATH = 'M4.5 12.5 L9.5 17.5 L19.5 6.5'
const CROSS_PATH = 'M6.5 6.5 L17.5 17.5 M17.5 6.5 L6.5 17.5'
const GLYPH_SCALE = 0.62
const GLYPH_STROKE = 2.6

/** One mark on the picture's lower right, the phone's: a plain disc in a
 *  ring of the page colour (working green with its pulse, monitoring the
 *  accent), done and failed a disc with the check or cross cut out, needs-you
 *  the triangle (Glass the phone's rounded one, Terminal its own sharp one).
 *  The box is the phone's 20px, its ring inside it. */
function TileMarkView({ mark, m, title, place }: { mark: NonNullable<ReturnType<typeof tileMark>>; m: TileMetrics; title: string; place?: { right: number; bottom: number } }): React.JSX.Element {
  const box = m.mark + 2 * m.ring
  const pos: CSSProperties = { right: place?.right ?? m.markInset, bottom: place?.bottom ?? m.markInset, width: box, height: box }
  if (mark === 'needs-you') {
    // Terminal: the triangle's ink is about 0.6 of its 24 box: drawn 1.62x
    // the discs' box (same centre), so it reads as large as a disc.
    const big = box * 1.62
    const units = (24 / big) * m.ring * 2
    // Glass: the phone's, its box the disc's, the ring stroked outside it.
    const ringUnits = (2 * m.ring * 24) / box
    return (
      <span className="dsl-mark" data-tile-mark="needs-you" role="img" aria-label={title} style={pos}>
        <svg
          className="dsl-tri-t"
          width={big}
          height={big}
          viewBox="0 0 24 24"
          aria-hidden
          style={{ position: 'absolute', left: (box - big) / 2, top: (box - big) / 2 - box * 0.1, overflow: 'visible' }}
        >
          <path className="dsl-tri-back" d={TRIANGLE_SOLID} strokeWidth={units} />
          <path className="dsl-tri-wash" d={TRIANGLE_SOLID} strokeWidth={units} />
          <path d={TRIANGLE_CUT} fillRule="evenodd" fill="var(--dsl-ny)" />
        </svg>
        <svg className="dsl-tri-g" width={box} height={box} viewBox="0 0 24 24" aria-hidden style={{ position: 'absolute', inset: 0, overflow: 'visible' }}>
          <path className="dsl-tri-back" d={TRIANGLE_ROUND} strokeWidth={ringUnits} />
          <path className="dsl-tri-wash" d={TRIANGLE_ROUND} strokeWidth={ringUnits} />
          <path d={TRIANGLE_ROUND_CUT} fillRule="evenodd" fill="var(--dsl-ny)" />
        </svg>
      </span>
    )
  }
  const glyph = mark === 'done' ? CHECK_PATH : mark === 'failed' ? CROSS_PATH : null
  // The phone's glyph sits in its 18-unit badge; here the badge is the disc.
  const glyphScale = GLYPH_SCALE * ((m.mark * 24) / box / 18)
  return (
    <span className="dsl-mark" data-tile-mark={mark} role="img" aria-label={title} style={pos}>
      {mark === 'working' && <span className="dsl-pulse" aria-hidden style={{ inset: -m.pulse, borderWidth: m.pulse }} />}
      <RingedDisc box={box} disc={m.mark} fill={MARK_FILL[mark]} />
      {glyph && (
        <svg className="dsl-disc-svg" width={box} height={box} viewBox="0 0 24 24" aria-hidden>
          <path
            className="dsl-glyph-cut"
            d={glyph}
            transform={`translate(12 12) scale(${glyphScale.toFixed(4)}) translate(-12 -12)`}
            fill="none"
            strokeWidth={GLYPH_STROKE / GLYPH_SCALE}
            strokeLinecap="square"
            strokeLinejoin="miter"
          />
        </svg>
      )}
    </span>
  )
}

/** A disc in a ring of the page colour (the plate's wash over it on a
 *  selected or hovered tile), drawn as circles: a mark stays a true circle
 *  whatever the Corner shape, as on the phone and the watch. */
function RingedDisc({ box, disc, fill }: { box: number; disc: number; fill: string }): React.JSX.Element {
  const c = box / 2
  return (
    <svg className="dsl-disc-svg" width={box} height={box} viewBox={`0 0 ${box} ${box}`} aria-hidden>
      <circle className="dsl-ring-page" cx={c} cy={c} r={c} />
      <circle className="dsl-ring-wash" cx={c} cy={c} r={c} />
      <circle cx={c} cy={c} r={disc / 2} fill={fill} />
    </svg>
  )
}

/** What the tile says is waiting: Thread messages unread (`count`, all
 *  muted or not) and cards waiting on you (`waiting`), as the rows' badge. */
export interface TileUnread {
  count: number
  muted: boolean
  waiting?: number
}

/** The unread dot, the phone's: a plain dot (no ring) in the gap left of
 *  the picture, clear of it, centred on it, for any number unread (accent;
 *  grey muted). No figures and no orange on a tile: cards waiting on you
 *  are the needs-you mark (open sidebar), and every count is words in the
 *  tile's tip and accessible name. */
function UnreadDot({ m, unread }: { m: TileMetrics; unread: TileUnread }): React.JSX.Element | null {
  if (unread.count <= 0) return null
  return (
    <span
      className="dsl-dot"
      data-tile-unread={unread.muted ? 'muted' : 'unread'}
      aria-hidden
      style={{ left: -m.dotPull, top: (m.picture - m.dot) / 2, width: m.dot, height: m.dot, background: unread.muted ? 'var(--dsl-muted)' : 'var(--dsl-unread)' }}
    />
  )
}

/** The steady needs-you ring round the picture, the sidebar's own ring at
 *  tile size: Glass a circle; Terminal the avatar's cut square grown
 *  outward, drawn by the shared chamfer (its border, its cut moved out
 *  parallel). */
function NeedsYouRing({ m }: { m: TileMetrics }): React.JSX.Element {
  const cut = cutRing(chamferCutFor(m.picture), m.nyOut, m.nyWidth)
  return (
    <span
      className="dsl-ny-ring"
      data-k2-chamfer=""
      aria-hidden
      style={
        {
          inset: -m.nyOut,
          borderWidth: m.nyWidth,
          '--k2-ch-cut': `${cut.outer}px`,
          '--k2-ch-bw': `${m.nyWidth}px`,
        } as CSSProperties
      }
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
  needsYou: boolean
  /** The name under the picture; without it the name is the tip. */
  named: boolean
  selected: boolean
  onOpen: () => void
  onContextMenu: (e: React.MouseEvent) => void
  /** The tile's width (the name's room is this less 4px a side). */
  width: number
  nameGap: number
  padY: number
  /** More for the accessible name (the Active zone's shortcut). */
  extraLabel?: string | null
  /** The zone's word before the name in the tip and the accessible name
   *  ("Active · docs"), so a kept tile never reads as a copy of the tile
   *  above it. */
  zone?: string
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
  /** In a collapsed rail (by the rail's own style rule, no needs-you mark
   *  or ring there). */
  rail?: boolean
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
  const lead = p.zone ? `${p.zone} · ` : ''
  const on = server ? `on ${server}` : ''
  const label = lead + [...said, p.extraLabel ?? '', p.why || on].filter(Boolean).join(', ')
  const tipText = lead + [...said, p.why || p.action || ''].filter(Boolean).join(' · ')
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
        {p.needsYou && <NeedsYouRing m={m} />}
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
}: Omit<TileViewProps, 'id' | 'name' | 'avatar' | 'mark' | 'markTitle' | 'unread' | 'needsYou' | 'onOpen' | 'onContextMenu'> & {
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
      needsYou={showsNeedsYouRing(view)}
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
