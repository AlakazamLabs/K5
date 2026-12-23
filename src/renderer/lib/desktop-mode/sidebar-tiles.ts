// Desktop mode's sidebar as agent tiles: the pure rules
// (components/DesktopMode/DesktopSidebarTiles.tsx draws them).
//
//   - Collapsed: one column of tiles the rail's width, the picture with the
//     name under it (the companion watch's Home column).
//   - Open: the phone's Home grid on top (the first 9 agents, 3 columns),
//     today's rows for the rest.
//
// Sizes follow the watch's TileMetrics rule: every size on a tile scales
// from its picture, with the phone's 74px picture as the base.

/** To the nearest half pixel. */
export function half(x: number): number {
  return Math.round(x * 2) / 2
}

/** The phone's picture, the base every tile size scales from. */
export const BASE_PICTURE = 74

/** A tile's initial, as a share of its picture: the phone's 26px on 74. */
export const TILE_LETTER_SCALE = 26 / 74

export interface TileMetrics {
  picture: number
  /** The mark's colour, ring outside it. */
  mark: number
  /** The page-colour ring round marks and the unread dot. */
  ring: number
  dot: number
  rowGap: number
  /** The name's font size (semibold, one line). */
  name: number
  /** The needs-you ring round the picture: its width and how far out its
   *  outer edge sits. */
  nyWidth: number
  nyOut: number
  /** Where the mark's box sits in from the picture's right and bottom. */
  markInset: number
  /** How far left of the picture the unread dot's box starts. */
  dotPull: number
}

/** TileMetrics (the watch's HomeView rule): scaled(x) = x * picture / 74. */
export function tileMetrics(picture: number): TileMetrics {
  const s = (x: number): number => (x * picture) / BASE_PICTURE
  const ring = Math.max(1.5, half(s(2.5)))
  const dot = half(s(12))
  return {
    picture,
    mark: half(s(16)),
    ring,
    dot,
    rowGap: half(s(12)),
    name: Math.max(12, half(s(13.6))),
    nyWidth: ring,
    nyOut: ring * 2,
    markInset: half(s(1)),
    // The watch pulls the dot left by 0.68 x its size with the ring, so it
    // cuts into the picture's edge.
    dotPull: half(0.68 * (dot + 2 * ring)),
  }
}

/** The collapsed rail's picture: one watch column the rail's width, 4px
 *  in at each side, the picture 0.835 of it. */
export function railPicture(railWidth: number): number {
  return Math.round(Math.max(40, railWidth - 8) * 0.835)
}

/** The rail's Active zone: the watch's own two columns (4px edges, a 6px
 *  gap), the picture 0.835 of a column. */
export function railActivePicture(railWidth: number): number {
  return Math.round(Math.max(24, (railWidth - 2 * 4 - 6) / 2) * 0.835)
}

/** The open grid: 3 columns across the sidebar, 12px in at each side (the
 *  rows' own inset); the picture 0.75 of a column so the unread dot and the
 *  selected plate keep room, never past the phone's 74. */
export const GRID_SIDE = 12
export const GRID_COLS = 3
/** The phone's Home grid holds the first 9 rows. */
export const GRID_COUNT = 9

export function gridCell(sidebarWidth: number): number {
  return (sidebarWidth - 2 * GRID_SIDE) / GRID_COLS
}

export function gridPicture(sidebarWidth: number): number {
  return Math.min(BASE_PICTURE, Math.floor(gridCell(sidebarWidth) * 0.75))
}

/** The one mark a tile shows, by the desktop's rank: needs-you > failed >
 *  done (unseen) > working > monitoring. Idle, live and reaped show none. */
export type TileMark = 'needs-you' | 'failed' | 'done' | 'working' | 'monitoring'

export function tileMark(view: { status: string; working: boolean }): TileMark | null {
  if (view.status === 'needs-you' || view.status === 'failed' || view.status === 'done') return view.status
  if (view.working) return 'working'
  if (view.status === 'monitoring') return 'monitoring'
  return null
}

/** Terminal's needs-you ring follows the avatar's cut square grown by
 *  `out`: the outer cut and the inner edge's corner points. */
export function cutRing(avatarCut: number, out: number, width: number): { outer: number; inner: number } {
  const outer = avatarCut + out * (2 - Math.SQRT2)
  return { outer: Number(outer.toFixed(3)), inner: Number((outer + width * (Math.SQRT2 - 1)).toFixed(3)) }
}

// ── Order (today's nav's) ────────────────────────────────────────────────

interface Orderable {
  pinned: number | boolean
  focusGroupId: string | null
  /** Set on a retired agent's row (lib/agent-retire's RetiredInfo). */
  retired?: unknown
}

/** Today's nav order, split as the nav splits it: the pins (in the store's
 *  order), then the list under the focus group picker: unpinned agents in
 *  the picked group plus the ungrouped ones (all of them with no group
 *  picked). The same rule as Sidebar's `navListedProjects` (a guard test
 *  holds the two together): only the agents that work here, so a retired
 *  one is in neither zone, as in the nav (lib/agent-retire's
 *  `workingAgents`). Status never moves an agent: needs-you is never
 *  sorted up. */
export function tileZones<P extends Orderable>(projects: readonly P[], groupId: string | null): { pinned: P[]; rest: P[] } {
  const working = projects.filter((p) => !p.retired)
  const pinned = working.filter((p) => p.pinned)
  const unpinned = working.filter((p) => !p.pinned)
  const rest = groupId === null ? unpinned : unpinned.filter((p) => p.focusGroupId === groupId || p.focusGroupId == null)
  return { pinned, rest }
}

// ── Drag in the open form (a grid, then rows) ────────────────────────────

/** One reorderable item as laid out: a grid cell or a full-width row. */
export interface ZoneItemBox {
  left: number
  top: number
  right: number
  bottom: number
  grid: boolean
}

/** The gap (0..items) under the pointer, in reading order: after every
 *  grid cell above the pointer's row or left of it in that row (past the
 *  cell's middle), and after every row whose middle is above the pointer. */
export function readingOrderGap(items: readonly ZoneItemBox[], x: number, y: number): number {
  let gap = 0
  for (let i = 0; i < items.length; i++) {
    const r = items[i]
    const after = r.grid ? y > r.bottom || (y >= r.top && x > (r.left + r.right) / 2) : y > (r.top + r.bottom) / 2
    if (after) gap = i + 1
  }
  return gap
}

/** Where the drop mark for gap `gap` goes, in the container's own space:
 *  a vertical bar at a grid cell's edge (before the cell at `gap`, or after
 *  the last cell of the grid), else a horizontal line between rows. A line
 *  at either end of the rows stays half its cap inside them, as the rows'
 *  own line does (row-drag-reorder's `DROP_LINE_CAP_PX`, 6px). */
const DROP_CAP_HALF = 3

export type DropMark = { kind: 'v'; left: number; top: number; height: number } | { kind: 'h'; top: number }

export function dropMarkAt(items: readonly ZoneItemBox[], gap: number, origin: { left: number; top: number }): DropMark | null {
  if (items.length === 0) return null
  const at = items[gap]
  const before = items[gap - 1]
  if (at?.grid) return { kind: 'v', left: at.left - origin.left, top: at.top - origin.top + 4, height: at.bottom - at.top - 8 }
  if (before?.grid) return { kind: 'v', left: before.right - origin.left, top: before.top - origin.top + 4, height: before.bottom - before.top - 8 }
  if (at && before) return { kind: 'h', top: (before.bottom + at.top) / 2 - origin.top }
  if (at) return { kind: 'h', top: Math.max(at.top - origin.top, DROP_CAP_HALF) }
  return before ? { kind: 'h', top: before.bottom - origin.top - DROP_CAP_HALF } : null
}
