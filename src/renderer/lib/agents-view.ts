// Agents as tiles or as a list: the pure rules (stores/agents-view.ts keeps
// the choice). The choice is the person's own: it lives in their Homes on
// their home server (`/cli/me/homes`'s `view`, homes-view-v1), so it follows
// them to every computer and the web, and two people on one server never
// change it for each other. One switch sets both views.
//
// Tiles: the first nine entries of the list (pins first, the Home order of
// lib/home-row-order) as the phone's Home tiles, the rest as rows. List:
// today's rows. Collapsed, either one peeks from the window's edge (no rail).
// Never chosen (null): the list, in both and with Desktop mode too, as the
// switch in Settings says.

export type AgentsViewWord = 'tiles' | 'list'

export interface AgentsView {
  home: AgentsViewWord | null
  server: AgentsViewWord | null
}

export const AGENTS_VIEW_UNSET: AgentsView = { home: null, server: null }

/** The feature mark of a home server that keeps the choice. */
export const HOMES_VIEW_FEATURE = 'homes-view-v1'

function word(v: unknown): AgentsViewWord | null {
  return v === 'tiles' || v === 'list' ? v : null
}

/** A server's or a saved `view`: anything but the two words reads as never
 *  chosen. */
export function parseAgentsView(v: unknown): AgentsView {
  if (!v || typeof v !== 'object' || Array.isArray(v)) return AGENTS_VIEW_UNSET
  const o = v as Record<string, unknown>
  return { home: word(o.home), server: word(o.server) }
}

/** Home's sidebar as tiles. */
export function homeShowsTiles(view: AgentsView): boolean {
  return view.home === 'tiles'
}

/** The switch in Settings: on when the person chose tiles. */
export function agentsViewSwitchOn(view: AgentsView): boolean {
  return (view.server ?? view.home) === 'tiles'
}

/** The Server view's sidebar as tiles: what the switch shows, with or without
 *  Desktop mode. */
export function serverShowsTiles(view: AgentsView): boolean {
  return agentsViewSwitchOn(view)
}

/** The one switch sets both views. */
export function agentsViewFor(tiles: boolean): AgentsView {
  const w: AgentsViewWord = tiles ? 'tiles' : 'list'
  return { home: w, server: w }
}

/** How many entries are tiles in the open sidebar (the phone's Home grid). */
export const TILE_COUNT = 9
