// Desktop mode's sidebar as agent tiles (0363, experimental): `Layout` draws
// these in place of today's rail and list while the mode is on. With the
// mode off nothing here is drawn.
//
// Collapsed (`DesktopRailTiles`): one column of tiles the rail's width,
// after the companion watch's Home. The agents start right under the window
// buttons, in today's order (pins, then the rest), and scroll under a soft
// fade at each end. The rail's Active zone follows as small named tiles in
// the same column, on the big tiles' axis. Search, +, the focus group (when
// groups are on, drawn as a group) and » sit at the rail's foot, so nothing
// comes between the window buttons and the agents.
//
// Open (`DesktopSidebarTiles`): the phone's Home grid on top (the first 9
// agents, 3 columns, names under), then today's rows for the rest; then
// today's Active drawer, the focus group picker (when groups are on) and
// today's footer, at the foot.
//
// Each tile is the phone's Home tile: the agent's own picture (Terminal's
// cut square, Glass round with the phone's rim and sheen), one mark on its
// lower right by the desktop's rank (working a green dot that pulses,
// monitoring an accent dot, done and failed a check or cross, needs-you a
// triangle), the plain unread dot in the gap left of it, the steady
// needs-you ring round it, and a calm plate (the rows' selected wash, with
// a 3:1 edge) behind the selected one. Sizes scale from the picture, and
// the open grid keeps the phone's spacing (lib/desktop-mode/sidebar-tiles.ts).
// Right-click opens the row's own menu (agent-row-menu.ts); a drag reorders
// with the rows' gesture and writes the same canonical order (pins stay
// among pins). Nothing moves but the working grid's own cells (opacity
// only, still under Reduce motion) and the working mark's pulse (off under
// Reduce motion). No :has(), and no style element per tile.

import { useCallback, useLayoutEffect, useMemo, useRef, useState, type CSSProperties } from 'react'
import { useProjectsStore, type ProjectWithWorkspaces } from '@/stores/projects'
import { useFocusGroupsStore } from '@/stores/focus-groups'
import { useCommandPaletteStore } from '@/stores/command-palette'
import { useAddWorkspaceDialogStore } from '@/stores/add-workspace-dialog'
import { useSettingsStore } from '@/stores/settings'
import { useTerminalSettingsStore } from '@/stores/terminal-settings'
import { useWorkspaceThreadUnread } from '@/stores/unread'
import { closeGrokChat } from '@/stores/grokbots'
import { closeHomeChat } from '@/stores/home-chat'
import { useRoomCovered } from '@/lib/room-covered'
import { pickWorkspaceFolder } from '@/lib/pick-workspace-folder'
import { addWorkspaceWithIngest } from '@/lib/add-workspace'
import { LOCAL_SCOPE_LABEL, primaryScope } from '@/kessel/server-scope'
import { useConnectHostStore } from '@/stores/connect-host'
import { useFirstRunStore } from '@/stores/first-run'
import { leadAgentOf, tourAgentRowId } from '@/lib/tours/first-agent'
import { useTip } from '@/lib/tip'
import { useAgentStatus } from '@/components/AgentStatus/useAgentStatus'
import { showsNeedsYouRing } from '@/lib/agent-status'
import ProjectAvatar from '@/components/Sidebar/ProjectAvatar'
import ResizeHandle from '@/components/Sidebar/ResizeHandle'
import WorktreeDialog from '@/components/Sidebar/WorktreeDialog'
import ActiveBar, { useActiveBarItems } from '@/components/Sidebar/ActiveBar'
import FocusGroupDropdown from '@/components/Sidebar/FocusGroupDropdown'
import { NAV_COLLAPSE_GAP_PX, SidebarCollapseButton } from '@/components/Sidebar/SidebarCollapseButton'
import { ADD_MENU_LABEL, ADD_MENU_TITLE, AddMenu } from '@/components/Sidebar/add-menu'
import { NAV_FOOTER_ROW_CLASS, NavFooterButton, NavFooterPlus } from '@/components/Sidebar/NavFooterButton'
import { NavRowDivider, SingleProjectItem, navListedProjects } from '@/components/Sidebar/Sidebar'
import { NavSectionLabel } from '@/components/Sidebar/NavSection'
import { openAgentRowMenu } from '@/components/Sidebar/agent-row-menu'
import { NAV_ROW_TEXT_INSET, RowDropLine, reorderedZoneIds, useRowDragReorder } from '@/components/Sidebar/row-drag-reorder'
import { activeShortcutText } from '@/components/Sidebar/active-pins-reorder'
import { SetupChecklist, SetupChecklistRailButton } from '@/components/SetupChecklist/SetupChecklist'
import { GrokBotSidebarSection } from '@/components/GrokBots/GrokBotRows'
import RetiredAgents from '@/components/Sidebar/RetiredAgents'
import { chamferCutFor } from '@/components/Thread/chamfer'
import { ELLIPSIS } from '@/components/FileTree/middleEllipsis'
import {
  GRID_COLS,
  GRID_COUNT,
  TILE_LETTER_SCALE,
  cutRing,
  dropMarkAt,
  gridLayout,
  pillMarkPlace,
  pillMaxWidth,
  pillNameGap,
  railActivePicture,
  railServerLabel,
  railPicture,
  readingOrderGap,
  tileMark,
  tileMetrics,
  tileZones,
  type TileMetrics,
  type ZoneItemBox,
} from '@/lib/desktop-mode/sidebar-tiles'
import './desktop-sidebar-tiles.css'

type Zone = 'pinned' | 'unpinned'

// ── Order, selection, opening (today's nav's) ───────────────────────────

/** Pins, then the list under the focus group picker: today's order. */
function useTileZones(): { pinned: ProjectWithWorkspaces[]; rest: ProjectWithWorkspaces[] } {
  const projects = useProjectsStore((s) => s.projects)
  const focusGroupsEnabled = useFocusGroupsStore((s) => s.focusGroupsEnabled)
  const activeFocusGroupId = useFocusGroupsStore((s) => s.activeFocusGroupId)
  return useMemo(() => tileZones(projects, focusGroupsEnabled ? activeFocusGroupId : null), [projects, focusGroupsEnabled, activeFocusGroupId])
}

/** Selected only for what the main area shows (a Grok Bot or Home chat
 *  covering the room selects its own row), as the rows. */
function useSelectedAgentId(): string | null {
  const active = useProjectsStore((s) => s.activeProjectId)
  return useRoomCovered() ? null : active
}

/** The tile the workspace tour opens (`data-tour="sidebar-agent"`), as
 *  today's rows: the lead agent's when it's listed, else the first shown. */
function useTourAgentId(ids: readonly string[]): string | null {
  const leadAgentId = useFirstRunStore((s) => leadAgentOf(s.entries[primaryScope().id]?.doc)?.id ?? null)
  return tourAgentRowId(ids, leadAgentId)
}

/** The server the tiles are from: the one the server picker shows (this
 *  window's server; the rail and grid list only its agents), in the
 *  picker's words. Null when it has no name to show (no pill). */
function useTileServer(): string | null {
  const active = useConnectHostStore((s) => s.activeHost)
  return railServerLabel(active, LOCAL_SCOPE_LABEL)
}

function useOpenAgent(): (p: ProjectWithWorkspaces) => void {
  const setActiveWorkspace = useProjectsStore((s) => s.setActiveWorkspace)
  return useCallback(
    (p: ProjectWithWorkspaces) => {
      closeGrokChat()
      closeHomeChat()
      const ws = p.workspaces[0]
      if (ws) setActiveWorkspace(p.id, ws.id)
    },
    [setActiveWorkspace],
  )
}

function addWorkspace(): void {
  void (async () => {
    const folderPath = await pickWorkspaceFolder()
    if (!folderPath) return
    useAddWorkspaceDialogStore.getState().open({
      path: folderPath,
      onConfirm: async ({ seedWiki, seedAgentsMd, fanout }) => {
        await addWorkspaceWithIngest(folderPath, { seedWiki, seedAgentsMd, fanout })
      },
    })
  })()
}

/** The row's menu, with this nav's New Worktree dialog. */
function useAgentMenu(): {
  onContextMenu: (e: React.MouseEvent, projectId: string) => void
  dialog: React.JSX.Element | null
} {
  const [worktree, setWorktree] = useState<{ projectId: string; projectPath: string } | null>(null)
  const onContextMenu = useCallback((e: React.MouseEvent, projectId: string) => {
    void openAgentRowMenu(e, projectId, { onNewWorktree: (id, path) => setWorktree({ projectId: id, projectPath: path }) })
  }, [])
  const dialog = worktree ? (
    <WorktreeDialog projectId={worktree.projectId} projectPath={worktree.projectPath} open={true} onClose={() => setWorktree(null)} />
  ) : null
  return { onContextMenu, dialog }
}

/** A drop writes the canonical workspace order, as the rows' does: the
 *  dragged agent moves within its own list (pins among pins), every other
 *  agent keeps its slot. */
function useZoneDrop(zones: Record<Zone, string[]>): (zone: Zone, projectId: string, gap: number) => void {
  const reorderProjects = useProjectsStore((s) => s.reorderProjects)
  const zonesRef = useRef(zones)
  zonesRef.current = zones
  return useCallback(
    (zone: Zone, projectId: string, gap: number) => {
      const allIds = useProjectsStore.getState().projects.map((p) => p.id)
      const ids = reorderedZoneIds(allIds, zonesRef.current[zone], projectId, gap)
      if (ids) void reorderProjects(ids)
    },
    [reorderProjects],
  )
}

/** The element's laid-out width (0 until measured), and its width inside
 *  its edge lines (clientWidth; 0 until measured). */
function useWidth<T extends HTMLElement>(): [React.RefObject<T | null>, number, number] {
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

/** The unread dot, the phone's: a plain dot (no ring) in the gap left of the
 *  picture, clear of it, centred on it. Accent unread, grey muted. */
function UnreadDot({ m, muted, count }: { m: TileMetrics; muted: boolean; count: number }): React.JSX.Element {
  return (
    <span
      className="dsl-dot"
      data-tile-unread={muted ? 'muted' : 'unread'}
      role="img"
      aria-label={muted ? `${count} unread (muted)` : `${count} unread`}
      style={{ left: -m.dotPull, top: (m.picture - m.dot) / 2, width: m.dot, height: m.dot, background: muted ? 'var(--dsl-muted)' : 'var(--dsl-unread)' }}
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

function AgentTile({
  project,
  m,
  named,
  selected,
  onOpen,
  onContextMenu,
  width,
  nameGap,
  padY,
  extraLabel,
  zone,
  server,
}: {
  project: ProjectWithWorkspaces
  m: TileMetrics
  /** The name under the picture; without it the name is the tip. */
  named: boolean
  selected: boolean
  onOpen: (p: ProjectWithWorkspaces) => void
  onContextMenu: (e: React.MouseEvent, projectId: string) => void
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
  /** The server the tile's agent is on, as the server picker names it: a
   *  pill under the picture (the phone's Home grid), its whole name its
   *  own tip, and ", on <server>" in the tile's accessible name. */
  server?: string | null
}): React.JSX.Element {
  const tip = useTip()
  const view = useAgentStatus(primaryScope(), { projectId: project.id, path: project.path, heartbeatEnabled: project.heartbeatEnabled })
  const unread = useWorkspaceThreadUnread(project.id)
  const mark = tileMark(view)
  const markTitle = mark === 'working' ? view.workingTitle || 'Working' : view.title
  const hasUnread = !!unread && unread.unread > 0
  // The phone's name: semibold whatever is unread (the dot says it).
  const weight = 600
  const fit = named ? fittedName(project.name, m.name, weight, width - 8) : null
  // What the tile shows of the name ('' with no name drawn): the tip then
  // carries the whole name whatever the setting, as a cut-off name's does.
  const shown = fit ? fit.text : ''
  // The state in the marks' own words (the rows' tips): the tip and the
  // accessible name both carry it, so a hover says what the mark means.
  const said = [project.name, mark ? markTitle : '', hasUnread ? `${unread!.unread} unread${unread!.muted ? ' (muted)' : ''}` : ''].filter(Boolean)
  const lead = zone ? `${zone} · ` : ''
  const on = server ? `on ${server}` : ''
  const label = lead + [...said, extraLabel ?? '', on].filter(Boolean).join(', ')
  const tipText = lead + said.join(' · ')
  return (
    <button
      type="button"
      className="dsl-tile no-drag"
      data-sidebar-tile={project.id}
      data-tile-status={mark ?? 'idle'}
      data-row-drag-handle=""
      data-k2-focus=""
      aria-current={selected ? 'true' : undefined}
      aria-label={label}
      title={shown !== project.name ? tipText : tip(tipText)}
      onClick={() => onOpen(project)}
      onContextMenu={(e) => onContextMenu(e, project.id)}
      style={{ width, paddingTop: padY, paddingBottom: padY }}
    >
      <span className="dsl-plate" data-k2-chamfer="surface" aria-hidden />
      <span className="dsl-pic" style={{ width: m.picture, height: m.picture }}>
        {showsNeedsYouRing(view) && <NeedsYouRing m={m} />}
        <ProjectAvatar
          projectPath={project.path}
          projectName={project.name}
          projectColor={project.color}
          projectId={project.id}
          iconUrl={project.iconUrl}
          size={m.picture}
          letterScale={TILE_LETTER_SCALE}
          tile
        />
        {hasUnread && <UnreadDot m={m} muted={unread!.muted} count={unread!.unread} />}
        {mark && <TileMarkView mark={mark} m={m} title={markTitle} place={server ? pillMarkPlace(m.picture) : undefined} />}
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
        <span
          className="dsl-name"
          data-tile-name=""
          style={{ fontSize: fit.size, lineHeight: `${Math.round(m.name * 1.25)}px`, fontWeight: weight, marginTop: server ? Math.max(nameGap, pillNameGap(m.picture)) : nameGap, maxWidth: width - 8 }}
        >
          {shown}
        </span>
      )}
    </button>
  )
}

/** The sizes in use (pictures and checks read them). */
function metricsAttr(m: TileMetrics, extra: Record<string, number>): string {
  return JSON.stringify({ ...m, ...extra })
}

const SEARCH_ICON = (
  <svg className="w-3.5 h-3.5" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={2} strokeLinecap="round" strokeLinejoin="round">
    <circle cx="11" cy="11" r="8" />
    <line x1="21" y1="21" x2="16.65" y2="16.65" />
  </svg>
)

/** The focus group picker's options and value, as the open nav builds them. */
function useFocusPicker(): {
  enabled: boolean
  options: Array<{ id: string; name: string; color: string | null; count: number }>
  value: string | null
  triggerCount: number
  onChange: (id: string | null) => void
} {
  const projects = useProjectsStore((s) => s.projects)
  const enabled = useFocusGroupsStore((s) => s.focusGroupsEnabled)
  const focusGroups = useFocusGroupsStore((s) => s.focusGroups)
  const value = useFocusGroupsStore((s) => s.activeFocusGroupId)
  const onChange = useFocusGroupsStore((s) => s.setActiveFocusGroup)
  const options = useMemo(
    () => focusGroups.map((g) => ({ id: g.id, name: g.name, color: g.color, count: navListedProjects(projects, g.id).length })),
    [focusGroups, projects],
  )
  return { enabled, options, value, triggerCount: navListedProjects(projects, value).length, onChange }
}

// ── Collapsed: the watch's column ───────────────────────────────────────

const RAIL_BTN =
  'no-drag flex items-center justify-center w-8 h-8 flex-shrink-0 text-[var(--color-text-muted)] hover:text-[var(--color-text-secondary)] hover:bg-[var(--color-wash-1)] transition-colors'
const RAIL_DROP_INSET = { left: 4, right: 4 } as const
/** The rail is as wide as the window buttons (desktop-lights.css): the
 *  shell's rail width, which ends the buttons' own gap after the green one
 *  (`--k2-rail-w`, 78px, 84px where they are nudged in from a rounded
 *  corner), else the same rule here (the Windows strip, the web), never
 *  under today's 48px. */
const RAIL_WIDTH = 'var(--k2-rail-w, max(48px, calc(var(--dm-lights-end, 69px) + var(--dm-lights-gap, 9px))))'

export function DesktopRailTiles(): React.JSX.Element {
  const tip = useTip()
  const { pinned, rest } = useTileZones()
  const active = useActiveBarItems()
  const shortcutLayout = useTerminalSettingsStore((s) => s.shortcutLayout)
  const selectedId = useSelectedAgentId()
  const open = useOpenAgent()
  const menu = useAgentMenu()
  const picker = useFocusPicker()
  const tourId = useTourAgentId([...pinned, ...rest].map((p) => p.id))
  const server = useTileServer()
  const [ref, measured, measuredInner] = useWidth<HTMLDivElement>()
  const railWidth = measured || 84
  // Inside the rail's edge lines: the tiles centre in it, with the same room
  // at the left and the right, the left holding the unread dot.
  const inner = measuredInner || railWidth - 2
  const m = tileMetrics(railPicture(inner))
  const am = tileMetrics(railActivePicture(railWidth))
  const colW = Math.max(0, inner - 8)
  // The plate's room above and below the picture comes out of the row gap;
  // enough that the needs-you ring (2 rings out) clears the plate's edge.
  const padY = 6
  // Picture to name: the phone's 8px, scaled to the picture.
  const nameGap = Math.max(3, Math.round((8 * m.picture) / 74))
  const gap = Math.max(0, m.rowGap - 2 * padY)
  const activePadY = Math.ceil(am.nyOut + 2)
  const activeNameGap = Math.max(2, Math.round((3 * am.picture) / 74))

  // Drag: each zone is its own column (pins among pins).
  const drag = useRowDragReorder<Zone>()
  const scrollRef = useRef<HTMLDivElement>(null)
  const zoneRefs = { pinned: useRef<HTMLDivElement>(null), unpinned: useRef<HTMLDivElement>(null) }
  const drop = useZoneDrop({ pinned: pinned.map((p) => p.id), unpinned: rest.map((p) => p.id) })
  const startDrag = drag.onRowMouseDown

  const zone = (z: Zone, list: ProjectWithWorkspaces[]): React.JSX.Element | null =>
    list.length === 0 ? null : (
      <div ref={zoneRefs[z]} className="relative flex flex-col items-center" style={{ gap }} data-dsl-zone={z}>
        <RowDropLine top={drag.dropLineTop(z)} inset={RAIL_DROP_INSET} />
        {list.map((p, index) => (
          <div
            key={p.id}
            data-project-id={p.id}
            data-dsl-zone-item={z}
            data-tour={p.id === tourId ? 'sidebar-agent' : undefined}
            style={{ opacity: drag.isDragging(z, index) ? 0.4 : 1 }}
            onMouseDown={(e) =>
              startDrag(e, {
                zone: z,
                index,
                container: () => zoneRefs[z].current,
                rowSelector: `[data-dsl-zone-item="${z}"]`,
                bounds: () => scrollRef.current,
                onDrop: (_from, g) => drop(z, p.id, g),
              })
            }
            onClickCapture={drag.onRowClickCapture}
          >
            <AgentTile
              project={p}
              m={m}
              named
              selected={p.id === selectedId}
              onOpen={open}
              onContextMenu={menu.onContextMenu}
              width={colW}
              nameGap={nameGap}
              padY={padY}
              server={server}
            />
          </div>
        ))}
      </div>
    )

  return (
    <div
      ref={ref}
      data-material="tile"
      data-nav-rail=""
      data-desktop-rail-tiles=""
      data-dsl-metrics={metricsAttr(m, { railWidth, inner, column: colW, nameGap, tileGap: gap, padY, activePicture: am.picture })}
      className="dsl-root flex flex-col items-center h-full bg-[var(--color-bg-surface)] border-r border-[var(--color-border)] flex-shrink-0"
      style={{ width: RAIL_WIDTH }}
    >
      <div
        ref={scrollRef}
        className="dsl-rail-scroll hide-scrollbar flex-1 min-h-0 w-full overflow-y-auto overflow-x-hidden"
        data-desktop-rail-scroll=""
        role="group"
        aria-label="Workspaces"
      >
        {/* The list's end clears the bottom fade (desktop-sidebar-tiles.css). */}
        <div className="dsl-rail-list flex flex-col items-center" style={{ gap, paddingTop: 6 }}>
          {zone('pinned', pinned)}
          {zone('unpinned', rest)}
        </div>
      </div>

      {/* The rail's Active zone (today: small icons under a rule, at most
          40% of the rail): under the rule its "Active" label, then small
          tiles with their names, in the column on the big tiles' axis and
          at their width. Each says "Active · <name>", so a kept agent that
          is also in the list reads as the kept set, not a copy. */}
      {active.length > 0 && (
        <div
          className="dsl-rail-active hide-scrollbar w-full flex-shrink min-h-0 max-h-[40%] overflow-y-auto overflow-x-hidden border-t border-[var(--color-border)]"
          data-desktop-rail-active=""
          role="group"
          aria-label="Active"
        >
          <div className="flex flex-col items-center" style={{ gap: 2, padding: '6px 0 4px' }}>
            {/* Its name under the rule, the nav's section label (the group
                already says it to a screen reader). */}
            <span className="dsl-active-label" data-dsl-active-label="" aria-hidden="true">
              <NavSectionLabel>Active</NavSectionLabel>
            </span>
            {active.map((p, i) => (
              <AgentTile
                key={p.id}
                project={p}
                m={am}
                named
                selected={p.id === selectedId}
                onOpen={open}
                onContextMenu={menu.onContextMenu}
                width={colW}
                nameGap={activeNameGap}
                padY={activePadY}
                extraLabel={activeShortcutText(i, shortcutLayout)}
                zone="Active"
              />
            ))}
          </div>
        </div>
      )}

      {/* The foot: search and + side by side; the focus group (when groups
          are on) and » under them. */}
      <div className="flex flex-shrink-0 flex-col items-center gap-1.5 pt-1.5 pb-2" data-desktop-rail-controls="">
        <div className="flex items-center gap-1.5">
          <button
            type="button"
            data-material="frost"
            data-frost-shape="round"
            data-nav-control=""
            className={RAIL_BTN}
            onClick={() => useCommandPaletteStore.getState().toggle()}
            aria-label="Search Workspaces (⌘K)"
            title={tip('Search Workspaces (⌘K)')}
          >
            {SEARCH_ICON}
          </button>
          <AddMenu
            addWorkspace={addWorkspace}
            trigger={(t) => (
              <button
                {...t}
                type="button"
                data-tour="sidebar-add"
                data-material="frost"
                data-frost-shape="round"
                data-nav-control=""
                className={RAIL_BTN}
                title={tip(ADD_MENU_TITLE)}
                aria-label={ADD_MENU_TITLE}
              >
                <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                  <path strokeLinecap="round" strokeLinejoin="round" d="M12 4v16m8-8H4" />
                </svg>
              </button>
            )}
          />
        </div>
        <SetupChecklistRailButton />
        <div className="flex items-center gap-1.5">
          {picker.enabled && (
            <FocusGroupDropdown
              compact
              options={picker.options}
              value={picker.value}
              triggerCount={picker.triggerCount}
              onChange={picker.onChange}
            />
          )}
          <SidebarCollapseButton railClassName={RAIL_BTN} />
        </div>
      </div>
      {menu.dialog}
    </div>
  )
}

// ── Open: the phone's Home grid, then rows ──────────────────────────────

/** The zone's items as laid out (grid cells and rows, in order). */
function zoneBoxes(container: Element, zone: Zone): ZoneItemBox[] {
  return Array.from(container.querySelectorAll(`[data-dsl-zone-item="${zone}"]`)).map((el) => {
    const r = el.getBoundingClientRect()
    return { left: r.left, top: r.top, right: r.right, bottom: r.bottom, grid: el.hasAttribute('data-dsl-grid-cell') }
  })
}

export function DesktopSidebarTiles(): React.JSX.Element {
  const tip = useTip()
  const { pinned, rest } = useTileZones()
  const selectedId = useSelectedAgentId()
  const open = useOpenAgent()
  const menu = useAgentMenu()
  const picker = useFocusPicker()
  const projects = useProjectsStore((s) => s.projects)
  const server = useTileServer()
  const [ref, measured] = useWidth<HTMLDivElement>()
  const w = measured || 240
  // The phone's Home grid, scaled to the sidebar (lib/desktop-mode/sidebar-tiles.ts).
  const g = gridLayout(w)
  const cell = g.tile
  const m = tileMetrics(g.picture)
  const padY = g.padY
  const nameGap = g.nameGap
  const all = useMemo(() => [...pinned.map((p) => ({ p, zone: 'pinned' as Zone })), ...rest.map((p) => ({ p, zone: 'unpinned' as Zone }))], [pinned, rest])
  const tourId = useTourAgentId(all.map(({ p }) => p.id))
  const grid = all.slice(0, GRID_COUNT)
  const rows = all.slice(GRID_COUNT)
  const indexIn = (zone: Zone, id: string): number => (zone === 'pinned' ? pinned : rest).findIndex((p) => p.id === id)

  // Drag: one list holds the grid and the rows; each zone reads its own
  // items in reading order (pins among pins).
  const drag = useRowDragReorder<Zone>()
  const scrollRef = useRef<HTMLDivElement>(null)
  const listRef = useRef<HTMLDivElement>(null)
  const drop = useZoneDrop({ pinned: pinned.map((p) => p.id), unpinned: rest.map((p) => p.id) })
  const startDrag = drag.onRowMouseDown
  const dragProps = (zone: Zone, p: ProjectWithWorkspaces): React.HTMLAttributes<HTMLDivElement> => {
    const index = indexIn(zone, p.id)
    return {
      style: { opacity: drag.isDragging(zone, index) ? 0.4 : 1 },
      onMouseDown: (e) =>
        startDrag(e, {
          zone,
          index,
          container: () => listRef.current,
          rowSelector: `[data-dsl-zone-item="${zone}"]`,
          gapAt: (container, x, y) => readingOrderGap(zoneBoxes(container, zone), x, y),
          bounds: () => scrollRef.current,
          onDrop: (_from, g) => drop(zone, p.id, g),
        }),
      onClickCapture: drag.onRowClickCapture,
    }
  }
  // Where a release lands: a bar between grid cells, a line between rows.
  const dragZone: Zone | null = drag.draggingIn('pinned') ? 'pinned' : drag.draggingIn('unpinned') ? 'unpinned' : null
  let mark: ReturnType<typeof dropMarkAt> = null
  if (dragZone && drag.dropLineTop(dragZone) !== null && listRef.current) {
    const count = dragZone === 'pinned' ? pinned.length : rest.length
    for (let g = 0; g <= count; g++) {
      if (!drag.showsDropLineAt(dragZone, g)) continue
      const origin = listRef.current.getBoundingClientRect()
      mark = dropMarkAt(zoneBoxes(listRef.current, dragZone), g, { left: origin.left, top: origin.top })
      break
    }
  }

  return (
    <div
      ref={ref}
      className="dsl-root relative flex flex-col h-full"
      data-desktop-sidebar-tiles=""
      data-dsl-metrics={metricsAttr(m, { sidebarWidth: w, cell, colGap: g.colGap, side: g.side, gridRowGap: g.rowGap, nameGap, padY })}
    >
      <ResizeHandle />
      <div ref={scrollRef} className="flex-1 overflow-y-auto overflow-x-hidden" data-agents-nav-list="">
        <div ref={listRef} className="relative" data-dsl-list="">
          {mark?.kind === 'v' && (
            <div aria-hidden="true" data-row-drop-line="" className="dsl-drop-v" style={{ left: mark.left - 1, top: mark.top, height: mark.height }} />
          )}
          {mark?.kind === 'h' && <RowDropLine top={mark.top} inset={NAV_ROW_TEXT_INSET} />}
          {grid.length > 0 && (
            <div
              className="grid"
              data-desktop-sidebar-grid=""
              role="group"
              aria-label="Workspaces"
              style={{ gridTemplateColumns: `repeat(${GRID_COLS}, ${cell}px)`, padding: `8px ${g.side}px 10px`, columnGap: g.colGap, rowGap: g.rowGap }}
            >
              {grid.map(({ p, zone }) => (
                <div
                  key={p.id}
                  className="flex justify-center"
                  data-project-id={p.id}
                  data-dsl-zone-item={zone}
                  data-dsl-grid-cell=""
                  data-tour={p.id === tourId ? 'sidebar-agent' : undefined}
                  {...dragProps(zone, p)}
                >
                  <AgentTile
                    project={p}
                    m={m}
                    named
                    selected={p.id === selectedId}
                    onOpen={open}
                    onContextMenu={menu.onContextMenu}
                    width={cell}
                    nameGap={nameGap}
                    padY={padY}
                    server={server}
                  />
                </div>
              ))}
            </div>
          )}
          {rows.length > 0 && <NavRowDivider />}
          <div className="relative" data-nav-rows="">
            {rows.map(({ p, zone }, idx) => (
              <OpenRow
                key={p.id}
                project={p}
                zone={zone}
                selected={p.id === selectedId}
                last={idx === rows.length - 1}
                tour={p.id === tourId}
                onContextMenu={menu.onContextMenu}
                dragProps={dragProps(zone, p)}
              />
            ))}
          </div>
        </div>

        {all.length === 0 && (
          <div className="px-3 py-6 text-center">
            <p className="text-xs text-[var(--color-text-muted)]">{projects.length === 0 ? 'No workspaces yet' : 'No workspaces in this group'}</p>
            <p className="text-xs text-[var(--color-text-muted)] mt-1 opacity-60">
              {projects.length === 0 ? 'Add a folder to get started' : 'Assign workspaces in Settings'}
            </p>
          </div>
        )}

        {/* Retired agents: folded, after the ones that work here, as the
            nav draws them (Sidebar.tsx). The tiles leave them out, so this
            is where Bring Back… is. The collapsed rail has none, as today's
            rail (IconRail) has none: one » away. */}
        <RetiredAgents onContextMenu={menu.onContextMenu} />

        {/* Local Grok Bots (0.45.7): only when the server has Show on. */}
        <GrokBotSidebarSection />
      </div>

      {/* Today's Active drawer. */}
      <ActiveBar cutCount />

      {/* The focus group picker (when groups are on), at the foot: the grid
          keeps its place under the window buttons. */}
      {picker.enabled && (
        <div
          className="flex items-center px-3 py-2 border-t border-[var(--color-border)] no-drag"
          style={{ gap: NAV_COLLAPSE_GAP_PX }}
          data-nav-picker-row=""
          data-dsl-picker-foot=""
        >
          <div className="flex-1 min-w-0">
            <FocusGroupDropdown cut named tip={tip} options={picker.options} value={picker.value} triggerCount={picker.triggerCount} onChange={picker.onChange} />
          </div>
          {/* The footer's « size and gap, so the picker ends where Add does
              and this ends where « does. */}
          <button
            type="button"
            data-material="frost"
            data-frost-shape="round"
            data-nav-control=""
            className={`${RAIL_BTN} cursor-pointer`}
            onClick={() => useCommandPaletteStore.getState().toggle()}
            aria-label="Command Palette (⌘K)"
            title={tip('Command Palette (⌘K)')}
          >
            {SEARCH_ICON}
          </button>
        </div>
      )}

      {/* Workspace limit warning (as today's nav). */}
      {!picker.enabled && projects.length >= 15 && (
        <div className="px-3 py-2 border-t border-[var(--color-border)]">
          <p className="text-[10px] text-[var(--color-status-error-soft)] font-medium leading-snug">
            Too many workspaces without Focus Groups. Enable Focus Groups to organize your workspaces before adding more.{' '}
            <button
              className="underline text-[var(--color-status-error-soft)] hover:text-[var(--color-status-error-bright)] cursor-pointer"
              onClick={() => useSettingsStore.getState().openSettings('projects')}
            >
              Open Settings
            </button>
          </p>
        </div>
      )}

      <SetupChecklist />

      {/* Today's footer: Add, then «. */}
      <div className="p-3 border-t border-[var(--color-border)]" data-nav-footer="">
        <div className={NAV_FOOTER_ROW_CLASS}>
          <AddMenu
            addWorkspace={addWorkspace}
            trigger={(t) => (
              <NavFooterButton
                data-tour="sidebar-add"
                label={ADD_MENU_LABEL}
                title={ADD_MENU_TITLE}
                icon={<NavFooterPlus />}
                disabled={!picker.enabled && projects.length >= 15}
                {...t}
              />
            )}
          />
          <SidebarCollapseButton footer />
        </div>
      </div>
      {menu.dialog}
    </div>
  )
}

/** Past the grid: today's row as it is (it wears the sidebar's own
 *  needs-you ring), in a wrapper the drag reads. */
function OpenRow({
  project,
  zone,
  selected,
  last,
  tour,
  onContextMenu,
  dragProps,
}: {
  project: ProjectWithWorkspaces
  zone: Zone
  selected: boolean
  last: boolean
  /** The workspace tour's anchor (as today's rows). */
  tour: boolean
  onContextMenu: (e: React.MouseEvent, projectId: string) => void
  dragProps: React.HTMLAttributes<HTMLDivElement>
}): React.JSX.Element {
  return (
    <div data-project-id={project.id} data-nav-row="" data-dsl-zone-item={zone} data-tour={tour ? 'sidebar-agent' : undefined} {...dragProps}>
      <SingleProjectItem project={project} isActive={selected} onContextMenu={onContextMenu} />
      {!last && <NavRowDivider />}
    </div>
  )
}
