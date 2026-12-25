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

import { useCallback, useMemo, useRef, useState } from 'react'
import { useProjectsStore, type ProjectWithWorkspaces } from '@/stores/projects'
import { useFocusGroupsStore } from '@/stores/focus-groups'
import { useCommandPaletteStore } from '@/stores/command-palette'
import { useAddWorkspaceDialogStore } from '@/stores/add-workspace-dialog'
import { useSettingsStore } from '@/stores/settings'
import { useTerminalSettingsStore } from '@/stores/terminal-settings'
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
import ResizeHandle from '@/components/Sidebar/ResizeHandle'
import WorktreeDialog from '@/components/Sidebar/WorktreeDialog'
import ActiveBar, { useActiveBarItems } from '@/components/Sidebar/ActiveBar'
import FocusGroupDropdown from '@/components/Sidebar/FocusGroupDropdown'
import { NAV_COLLAPSE_GAP_PX, SidebarCollapseButton } from '@/components/Sidebar/SidebarCollapseButton'
import { RAIL_FOOT_ROW_CLASS } from '@/components/Sidebar/IconRail'
import { ScrollEdgeFrame } from '@/components/ui/ScrollEdgeFade'
import { GRID_FOOT_PX, gridCueLabel, useGridSnap } from './useGridSnap'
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
import {
  GRID_COLS,
  GRID_COUNT,
  dropMarkAt,
  gridLayout,
  railActivePicture,
  railServerLabel,
  railPicture,
  readingOrderGap,
  tileMetrics,
  tileZones,
  type TileMetrics,
  type ZoneItemBox,
} from '@/lib/desktop-mode/sidebar-tiles'
import { AgentTile, TILE_RAIL_WIDTH as RAIL_WIDTH, useWidth } from './SidebarTile'

type Zone = 'pinned' | 'unpinned'

// ── Order, selection, opening (today's nav's) ───────────────────────────

/** Pins, then the list under the focus group picker: today's order. */
function useTileZones(): { pinned: ProjectWithWorkspaces[]; rest: ProjectWithWorkspaces[] } {
  const projects = useProjectsStore((s) => s.projects)
  const focusGroupsEnabled = useFocusGroupsStore((s) => s.focusGroupsEnabled)
  const activeFocusGroupId = useFocusGroupsStore((s) => s.activeFocusGroupId)
  return useMemo(() => tileZones(projects, focusGroupsEnabled ? activeFocusGroupId : null), [projects, focusGroupsEnabled, activeFocusGroupId])
}

/** Pins, then every other agent (no focus group): the open grid's nine
 *  come from here unless TILES_FOLLOW_FOCUS_GROUP. */
function useWholeTileZones(): { pinned: ProjectWithWorkspaces[]; rest: ProjectWithWorkspaces[] } {
  const projects = useProjectsStore((s) => s.projects)
  return useMemo(() => tileZones(projects, null), [projects])
}

/** With a focus group picked, the open grid keeps the nine of the whole
 *  list (false) and the group's agents show as rows under the bar; true:
 *  the grid takes the group's first nine instead. One switch. */
export const TILES_FOLLOW_FOCUS_GROUP = false

/** The rows' least height under the bar (about two rows): on a short window
 *  the tiles scroll in their own area instead, so neither collapses. */
export const OPEN_ROWS_MIN_PX = 96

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
              rail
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
      data-tiles-rail=""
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
                rail
                zone="Active"
              />
            ))}
          </div>
        </div>
      )}

      {/* The foot: search and + side by side; the focus group (when groups
          are on) and » under them. */}
      <div className="flex w-full flex-shrink-0 flex-col items-center gap-1.5 pb-2" data-desktop-rail-controls="">
        {/* The top row's line mirrored, then search at the left and + at
            the right, one in each half, as Home's tiles rail. */}
        <div className={RAIL_FOOT_ROW_CLASS} data-desktop-rail-bottom="" data-rail-foot-row="">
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
  const whole = useWholeTileZones()
  // The focus group's list (pins, then the group's agents and the ungrouped).
  const all = useMemo(() => [...pinned.map((p) => ({ p, zone: 'pinned' as Zone })), ...rest.map((p) => ({ p, zone: 'unpinned' as Zone }))], [pinned, rest])
  // The grid: the first nine of the whole list (or of the group's, by the
  // switch); under the bar, the group's agents the grid doesn't show.
  const { grid, rows } = useMemo(() => {
    const wholeAll = [...whole.pinned.map((p) => ({ p, zone: 'pinned' as Zone })), ...whole.rest.map((p) => ({ p, zone: 'unpinned' as Zone }))]
    const tiles = (TILES_FOLLOW_FOCUS_GROUP ? all : wholeAll).slice(0, GRID_COUNT)
    const inGrid = new Set(tiles.map(({ p }) => p.id))
    return { grid: tiles, rows: all.filter(({ p }) => !inGrid.has(p.id)) }
  }, [all, whole])
  const shown = useMemo(() => [...grid, ...rows], [grid, rows])
  // A group picked: how many of its own agents (not the pins) are among the
  // tiles above the bar, said at the top of its rows.
  const groupInTiles = useMemo(() => {
    if (!picker.enabled || picker.value === null || TILES_FOLLOW_FOCUS_GROUP) return 0
    const inGrid = new Set(grid.map(({ p }) => p.id))
    return all.filter(({ p, zone }) => zone === 'unpinned' && inGrid.has(p.id)).length
  }, [picker.enabled, picker.value, grid, all])
  const tourId = useTourAgentId(shown.map(({ p }) => p.id))
  // Each zone in the order shown (pins among pins), for the drag.
  const zonePinned = useMemo(() => shown.filter(({ zone }) => zone === 'pinned').map(({ p }) => p), [shown])
  const zoneRest = useMemo(() => shown.filter(({ zone }) => zone === 'unpinned').map(({ p }) => p), [shown])
  const indexIn = (zone: Zone, id: string): number => (zone === 'pinned' ? zonePinned : zoneRest).findIndex((p) => p.id === id)

  // Drag: one list holds the grid and the rows; each zone reads its own
  // items in reading order (pins among pins).
  const drag = useRowDragReorder<Zone>()
  const scrollRef = useRef<HTMLDivElement>(null)
  const listRef = useRef<HTMLDivElement>(null)
  // A short window: the tiles' area keeps whole rows, with a cue for the
  // tiles below (useGridSnap).
  const gridAreaRef = useRef<HTMLDivElement>(null)
  const snap = useGridSnap(gridAreaRef, listRef, `${grid.length}|${w}`)
  const drop = useZoneDrop({ pinned: zonePinned.map((p) => p.id), unpinned: zoneRest.map((p) => p.id) })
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
    const count = dragZone === 'pinned' ? zonePinned.length : zoneRest.length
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
      {/* One list for the drag: the grid (it never scrolls away), the bar
          under it, then the rows in their own scroll area. */}
      <div ref={listRef} className="relative flex min-h-0 flex-1 flex-col" data-dsl-list="">
          {mark?.kind === 'v' && (
            <div aria-hidden="true" data-row-drop-line="" className="dsl-drop-v" style={{ left: mark.left - 1, top: mark.top, height: mark.height }} />
          )}
          {mark?.kind === 'h' && <RowDropLine top={mark.top} inset={NAV_ROW_TEXT_INSET} />}
          {grid.length > 0 && (
            // The tiles' own area: as tall as the tiles, and it scrolls only
            // when the window can't fit them, the bar, the rows' least
            // height and the footer.
            <div ref={gridAreaRef} className="relative flex min-h-0 flex-shrink flex-col" data-dsl-grid-scroll="">
            {/* While more tiles are below, the room under the last whole row
                fades (the nav's own band; never over a name) and holds the
                cue. The scroll stops on whole rows. */}
            <ScrollEdgeFrame
              fit
              className="min-h-0"
              scrollClassName="overflow-y-auto overflow-x-hidden [scroll-snap-type:y_proximity]"
              // A tile reached by keyboard scrolls into the rows above the
              // cue's room, never under it.
              // The scroll's end leaves the last row above the cue's room too.
              scrollStyle={{ scrollPaddingTop: 8, scrollPaddingBottom: snap.snapped ? snap.room : 0, paddingBottom: snap.snapped ? snap.room - GRID_FOOT_PX : 0 }}
              tint="var(--tile-fill, var(--color-bg-surface))"
              bottomEdgeHeight={`${snap.room}px`}
            >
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
                  className="flex justify-center [scroll-snap-align:start]"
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
            </ScrollEdgeFrame>
            {snap.hidden > 0 && (
              // The room under the last whole row, solid: the next row's
              // peek never shows behind the cue.
              <span aria-hidden="true" className="dsl-more-cover" style={{ height: snap.room }} />
            )}
            {snap.hidden > 0 && (
              // The tiles below: their count and their strongest mark; a
              // press scrolls on to them.
              <button
                type="button"
                data-k2-chamfer="control"
                data-k2-focus=""
                data-dsl-grid-more={snap.hidden}
                className="dsl-more no-drag"
                aria-label={gridCueLabel(snap.hidden, snap.mark, snap.marked)}
                title={tip(gridCueLabel(snap.hidden, snap.mark, snap.marked))}
                style={{ bottom: GRID_FOOT_PX }}
                onClick={snap.more}
              >
                {snap.mark && (
                  <span
                    aria-hidden="true"
                    data-dsl-grid-more-mark={snap.mark}
                    className="dsl-more-mark"
                  />
                )}
                {snap.hidden} more
                <svg aria-hidden="true" className="h-2.5 w-2.5" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={2.5} strokeLinecap="round" strokeLinejoin="round">
                  <path d="M6 9l6 6 6-6" />
                </svg>
              </button>
            )}
            </div>
          )}
          {/* The bar: the focus group picker (when groups are on) and the
              command palette, right under the tiles, always there; it is
              the divider between the tiles and the rows. */}
          <div className="flex flex-shrink-0 items-center px-3 py-2 no-drag" style={{ gap: NAV_COLLAPSE_GAP_PX }} data-nav-picker-row="" data-dsl-picker-foot="" data-dsl-focus-bar="">
            <div className="flex-1 min-w-0">
              {picker.enabled && (
                <FocusGroupDropdown cut named tip={tip} options={picker.options} value={picker.value} triggerCount={picker.triggerCount} onChange={picker.onChange} />
              )}
            </div>
            {/* The footer's « size and gap, so the picker ends where Add does
                and this ends where « does. */}
            <button
              type="button"
              data-material="frost"
              data-frost-shape="round"
              data-nav-control=""
              data-k2-chamfer="control"
              className={`${RAIL_BTN} cursor-pointer`}
              onClick={() => useCommandPaletteStore.getState().toggle()}
              aria-label="Command Palette (⌘K)"
              title={tip('Command Palette (⌘K)')}
            >
              {SEARCH_ICON}
            </button>
          </div>
          <div
            ref={scrollRef}
            className="flex-1 overflow-y-auto overflow-x-hidden"
            style={{ minHeight: rows.length > 0 ? OPEN_ROWS_MIN_PX : 0, flexBasis: 0 }}
            data-agents-nav-list=""
          >
          {groupInTiles > 0 && rows.length > 0 && (
            // The group's agents that are tiles: said once, calmly, so its
            // count and its rows agree.
            <p className="px-3 pb-1 pt-0.5 text-[11px] leading-4 text-[var(--color-text-secondary)]" data-dsl-group-in-tiles="">
              {groupInTiles} more among your tiles
            </p>
          )}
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

        {shown.length === 0 && (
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
      </div>

      {/* Today's Active drawer. */}
      <ActiveBar cutCount />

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
