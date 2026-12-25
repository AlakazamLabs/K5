// Desktop mode's sidebar as agent tiles: the pure rules
// (components/DesktopMode/DesktopSidebarTiles.tsx draws them).
//
//   - Collapsed: one column of tiles the rail's width, the picture with the
//     name under it (the companion watch's Home column).
//   - Open: the phone's Home grid on top (the first 9 agents, 3 columns),
//     today's rows for the rest.
//
// Every size on a tile is the phone's Home tile scaled from its picture,
// with the phone's 74px picture as the base; the open grid keeps the
// phone's spacing, scaled to the sidebar's width.

/** To the nearest half pixel. */
export function half(x: number): number {
  return Math.round(x * 2) / 2
}

/** Tiles a tiny bit larger than the window buttons' rail and the list's
 *  sidebar (the owner, 12-24): the collapsed rail with tiles is this much
 *  wider than the buttons need, and the open sidebar's default width this
 *  much wider while it draws tiles (a width the person dragged is kept).
 *  0 turns either back. */
export const TILE_RAIL_EXTRA_PX = 8
export const TILE_OPEN_EXTRA_PX = 8

/** The phone's picture, the base every tile size scales from. */
export const BASE_PICTURE = 74

/** A tile's initial, as a share of its picture: the phone's 26px on 74. */
export const TILE_LETTER_SCALE = 26 / 74

export interface TileMetrics {
  picture: number
  /** The mark's colour, ring outside it (the disc). */
  mark: number
  /** The page-colour ring round a mark. */
  ring: number
  /** The unread dot: a plain dot, no ring (the phone's). */
  dot: number
  rowGap: number
  /** The name's font size (semibold, one line): the phone's 12px. */
  name: number
  /** The needs-you ring round the picture: its width and how far out its
   *  outer edge sits. */
  nyWidth: number
  nyOut: number
  /** Where the mark's box sits in from the picture's right and bottom. */
  markInset: number
  /** How far left of the picture the unread dot's box starts. */
  dotPull: number
  /** The working pulse: the band that breathes out round the mark. */
  pulse: number
}

/** The phone's Home tile, scaled to the picture: scaled(x) = x * picture / 74.
 *  A mark's box is the phone's 20px (its 2.5px page-colour ring inside), the
 *  unread dot its 10px plain dot 14px left of the picture, centred on it;
 *  the working pulse its 6px band. The name is the phone's 12px at every
 *  size. */
export function tileMetrics(picture: number): TileMetrics {
  const s = (x: number): number => (x * picture) / BASE_PICTURE
  const ring = Math.max(1.5, half(s(2.5)))
  return {
    picture,
    mark: half(s(20)) - 2 * ring,
    ring,
    dot: Math.max(6, half(s(10))),
    rowGap: half(s(12)),
    name: 12,
    nyWidth: ring,
    nyOut: ring * 2,
    markInset: half(s(1)),
    dotPull: half(s(14)),
    pulse: half(s(6)),
  }
}

/** The plate's inset from the column's edge (the rail's column sits 4px in
 *  at each side). */
export const RAIL_PLATE_INSET = 4

/** The collapsed rail's picture, from the rail's width inside its edge
 *  lines: centred, with equal room at the left and right, and the left room
 *  holding the unread dot clear of the picture and inside the plate (half a
 *  pixel in from the plate's edge). Whole-pixel gaps. 82px (Glass's 84px
 *  rail) gives 52; 77px (Terminal's 78px) gives 49. */
export function railPicture(innerWidth: number): number {
  for (let p = Math.floor(innerWidth); p >= 24; p--) {
    const side = (innerWidth - p) / 2
    if (!Number.isInteger(side)) continue
    if (side - tileMetrics(p).dotPull >= RAIL_PLATE_INSET + 0.5) return p
  }
  return 24
}

/** The rail's Active zone: the watch's own two columns (4px edges, a 6px
 *  gap), the picture 0.835 of a column. */
export function railActivePicture(railWidth: number): number {
  return Math.round(Math.max(24, (railWidth - 2 * 4 - 6) / 2) * 0.835)
}

/** The phone's Home grid holds the first 9 rows, 3 columns. */
export const GRID_COLS = 3
export const GRID_COUNT = 9

/** The phone's Home grid (pinGrid.ts): 74px pictures, a 37px column gap and
 *  a 14px row gap, 6px from the screen's edge to the cells. Here each tile
 *  is its picture plus the phone's 14px dot room and 4px of plate at each
 *  side (110px), so the tiles sit 29px apart and the plate never reaches the
 *  dot; the grid keeps 4px from the sidebar's edges. Wide enough (396px),
 *  it is the phone's at its size, centred; narrower, every measure scales
 *  down together, so the picture keeps the phone's share of the width. */
export const GRID_EDGE = 4
const GRID_TILE = BASE_PICTURE + 2 * (14 + 4)
const GRID_GAP = 37 - 2 * 4

export interface GridLayout {
  /** The scale against the phone (1 at 396px and up). */
  scale: number
  picture: number
  /** A tile's width (its plate). */
  tile: number
  /** The gap between two tiles' plates. */
  colGap: number
  /** The room at each side, left and right the same. */
  side: number
  /** The plate's room above and below the picture and name. */
  padY: number
  /** The gap between two rows' plates (the phone's 14px less the plates'). */
  rowGap: number
  /** Picture to name: the phone's 8px; 13px with the server pill. */
  nameGap: number
}

export function gridLayout(sidebarWidth: number): GridLayout {
  const scale = Math.max(0.3, Math.min(1, (sidebarWidth - 2 * GRID_EDGE) / (GRID_COLS * GRID_TILE + (GRID_COLS - 1) * GRID_GAP)))
  const tile = GRID_TILE * scale
  const colGap = GRID_GAP * scale
  const picture = Math.round(BASE_PICTURE * scale)
  const side = (sidebarWidth - GRID_COLS * tile - (GRID_COLS - 1) * colGap) / 2
  const m = tileMetrics(picture)
  const padY = Math.max(m.nyOut + 1, Math.round(4 * scale))
  return {
    scale,
    picture,
    tile: Number(tile.toFixed(2)),
    colGap: Number(colGap.toFixed(2)),
    side: Number(side.toFixed(2)),
    padY,
    rowGap: Math.max(0, Math.round(14 * scale) - 2 * padY),
    nameGap: Math.round(8 * scale),
  }
}

export function gridPicture(sidebarWidth: number): number {
  return gridLayout(sidebarWidth).picture
}

/** A tile's letters: the phone's rule (agentRow.ts skinInitials): the first
 *  letter of the first two words, split at spaces, hyphens and underscores. */
export function tileInitials(name: string): string {
  const parts = String(name).trim().split(/[\s\-_]+/).filter(Boolean)
  const first = Array.from(parts[0] || '?')[0] ?? '?'
  const second = parts[1] ? (Array.from(parts[1])[0] ?? '') : ''
  return (first + second).toUpperCase()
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

// ── The server pill (the phone's Home grid) ──────────────────────────────

/** The pill under a tile's picture: the phone's server chip (11px on a 15px
 *  line, 1px by 7px of room, at most pillMaxWidth wide), centred on
 *  the picture's bottom edge. It reaches `PILL_BELOW` px under the picture
 *  and `PILL_ABOVE` px up into it; the name starts `PILL_NAME_GAP` px under
 *  the pill. */
export const PILL_HEIGHT = 17
export const PILL_BELOW = 9
export const PILL_ABOVE = PILL_HEIGHT - PILL_BELOW
export const PILL_NAME_GAP = 2

/** The name's gap under the picture with a pill: the phone's grows from 8
 *  to 13 for the pill (its 9px under the picture, then 4px), scaled to the
 *  picture, never less than the pill plus PILL_NAME_GAP. */
export function pillNameGap(picture: number): number {
  return PILL_BELOW + Math.max(PILL_NAME_GAP, half((4 * picture) / BASE_PICTURE))
}

/** The pill's room inside the tile at each side. */
export const PILL_TILE_MARGIN = 3

/** The pill's widest: as on the phone it may be wider than the picture (its
 *  11px words keep their size while the picture shrinks), up to the phone's
 *  84px, and never past the tile less PILL_TILE_MARGIN a side, so it never
 *  reaches the tile's edge or the tile beside it. A centred picture centres
 *  the pill in the tile. Past that, its words end in an ellipsis (the
 *  pill's tip keeps the whole name). */
export const PILL_MAX = 84
export function pillMaxWidth(tileWidth: number): number {
  return Math.max(0, Math.min(PILL_MAX, tileWidth - 2 * PILL_TILE_MARGIN))
}

/** Where a status mark sits with a pill: the phone's place (up the picture's
 *  right side, 12 up and 2 out on its 74px picture, 4px over the pill),
 *  scaled to the tile, so the pill never covers it. */
export function pillMarkPlace(picture: number): { right: number; bottom: number } {
  const s = picture / BASE_PICTURE
  // The pill keeps its size as the picture shrinks: the mark keeps the
  // phone's 4px over the pill's top, scaled, whatever the picture.
  return { right: half(-2 * s), bottom: Math.max(half(12 * s), PILL_ABOVE + half(4 * s)) }
}

/** The server the tiles show, in the server picker's own words: its name,
 *  else the first part of its host name (the whole of an IP address), else
 *  nothing (no pill). This computer is the picker's label for it. */
export function railServerLabel(active: 'local' | { label?: string | null; hostname?: string | null }, localLabel: string): string | null {
  if (active === 'local') return localLabel
  const name = (active.label ?? '').trim()
  if (name) return name
  const host = (active.hostname ?? '').trim().replace(/^\[|\]$/g, '')
  if (!host) return null
  if (/^\d{1,3}(\.\d{1,3}){3}$/.test(host) || host.includes(':')) return host
  return host.split('.')[0] || null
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

// ── The selected tile's line (the owner, 12-24) ──────────────────────────

/** Where the selected tile's line sits: under the name (the default) or
 *  under the picture. One switch (TileView's `data-sel-line`). */
export type SelectedLineAt = 'name' | 'picture'
export const SELECTED_LINE_AT: SelectedLineAt = 'name'

type Rgb = [number, number, number]

function hexRgb(hex: string): Rgb | null {
  const m = /^#([0-9a-f]{6})$/i.exec(hex.trim())
  if (!m) return null
  const n = parseInt(m[1], 16)
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255]
}

function lum([r, g, b]: Rgb): number {
  const ch = (c: number): number => {
    const s = c / 255
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4
  }
  return 0.2126 * ch(r) + 0.7152 * ch(g) + 0.0722 * ch(b)
}

/** WCAG contrast of two colours. */
export function contrastOf(a: Rgb, b: Rgb): number {
  const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p)
  return (x + 0.05) / (y + 0.05)
}

/** The agent's own colour for the selected line, at 3:1 on the page: as
 *  it is when it holds 3:1, else moved toward white on a dark page and
 *  toward black on a light one, 10% at a time, until it does. A colour
 *  that isn't `#rrggbb` (a token) or an unknown page is used as it is. */
export function selectedLineColour(colour: string, page: Rgb | null): string {
  const c = hexRgb(colour)
  if (!c || !page) return colour
  const toward: Rgb = lum(page) < 0.5 ? [255, 255, 255] : [0, 0, 0]
  for (let t = 0; t <= 10; t++) {
    const mix = c.map((v, i) => Math.round(v + ((toward[i] - v) * t) / 10)) as Rgb
    if (contrastOf(mix, page) >= 3) return `#${mix.map((v) => v.toString(16).padStart(2, '0')).join('')}`
  }
  return colour
}

/** The selected line's one length, the same for every agent: UNDERLINE_PX
 *  on the open grid's tile at the sidebar's default width (with tiles) and
 *  never longer anywhere (the rails' larger pictures too); a smaller
 *  picture (a narrow grid, the small Active tiles) shortens it in
 *  proportion, never under 20px. 2px thick, round ends (the stylesheet). */
export const UNDERLINE_PX = 32
export const UNDERLINE_REF_PICTURE = 46
export function underlineLength(picture: number): number {
  return Math.max(20, Math.min(UNDERLINE_PX, Math.round((UNDERLINE_PX * picture) / UNDERLINE_REF_PICTURE)))
}
