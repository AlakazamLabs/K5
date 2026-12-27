// An agent's picture on its own (the collapsed sidebar's pictures rail,
// Layout/PicturesRail.tsx): what its row says there, the unread dot the
// picture carries in place of the count after the name, and the tiles' status
// mark on its lower right, cut into it (DesktopMode/TileMark.tsx).
import { TileMarkView } from '@/components/DesktopMode/TileMark'
import { WORKING_COPY, STATUS_COPY, type AgentStatusView } from '@/lib/agent-status'
import { slimMarkMetrics, tileMark, type TileMark } from '@/lib/desktop-mode/sidebar-tiles'

/** What a row's picture needs beside the row's own props. */
export interface RowPicture {
  /** Another server's agent: that server, as its chip names it. */
  server?: string | null
  /** Why it can't be reached now ("Depot is offline"), in place of the server. */
  why?: string | null
  /** Fades, as an offline one (what the open row shows in words only). */
  faded?: boolean
  /** The row's own word for what stops you there ("Sign in", "No access"). */
  action?: string | null
  /** Its unread messages. */
  unread?: { count: number; muted: boolean } | null
  /** Cards of it wait on you (the row's orange count). */
  waiting?: boolean
  /** What it last said can't be trusted now (its server has Grok Bots off, is
   *  offline or signed out): it never says it needs you. */
  stale?: boolean
}

/** Does the picture say it needs you (the row's bar, the triangle)? The same
 *  answer slim, as a row and as a tile: a terminal of it waits on you. Never
 *  for cards: the row has their count, the slim picture its dot. */
export function pictureNeedsYou(p: RowPicture | undefined, needsYou: boolean): boolean {
  return !p?.stale && needsYou
}

/** The one mark the picture shows, the tiles' (tileMark): needs-you exactly
 *  when the row says it needs you (`needsYou`, pictureNeedsYou), else what the
 *  row's status shows (failed, done, working, monitoring); idle and no
 *  update, none. */
export function pictureMark(view: Pick<AgentStatusView, 'status' | 'working'> | null | undefined, needsYou: boolean): TileMark | null {
  if (needsYou) return 'needs-you'
  const m = view ? tileMark(view) : null
  return m === 'needs-you' ? (view?.working ? 'working' : null) : m
}

/** What a row out of reach shows when its server's last word stands (kept):
 *  "needs you", as the triangle in its status, with its bar and the edge's
 *  line. Otherwise the view as it is. */
export function keptView<V extends Pick<AgentStatusView, 'status' | 'title'>>(view: V, kept: boolean): V {
  return kept && view.status !== 'needs-you' ? { ...view, status: 'needs-you', title: STATUS_COPY['needs-you'] } : view
}

/** The mark in the open rows' own words: "working", "done"… */
export function markWords(mark: TileMark | null): string {
  if (mark === null) return ''
  if (mark === 'working') return WORKING_COPY.toLowerCase()
  return STATUS_COPY[mark].split(' · ')[0].toLowerCase()
}

/** Unread messages, or cards that wait on you: the one dot. Grey when only
 *  muted messages are unread. */
function hasUnread(p: RowPicture): boolean {
  return (p.unread?.count ?? 0) > 0 || !!p.waiting
}

/** "<agent>, on <server>, Sign in, needs you, unread": what shows, in words.
 *  `mark`: the picture's own (pictureMark): needs you, working, monitoring,
 *  done or failed. */
export function pictureName(name: string, p: RowPicture | undefined, mark: TileMark | null): string {
  return [
    name,
    p?.why || (p?.server ? `on ${p.server}` : ''),
    (!p?.why && p?.action) || '',
    markWords(mark),
    p && hasUnread(p) ? 'unread' : '',
  ]
    .filter(Boolean)
    .join(', ')
}

export function RailUnreadDot({ picture }: { picture: RowPicture | undefined }): React.JSX.Element | null {
  if (!picture || !hasUnread(picture)) return null
  return <span aria-hidden="true" data-rail-unread={picture.unread?.muted && !picture.waiting ? 'muted' : 'unread'} />
}

/** The tiles' mark on a collapsed sidebar's picture, lower right (32px rows'
 *  pictures, Active's 18px). Drawn whenever the pictures rail is there; shown
 *  slim only (pictures-rail.css), and faded on the moving pictures exactly
 *  while the open row's own status comes or goes (picture-flight.ts). */
export function SlimStatusMark({ mark, picture }: { mark: TileMark | null; picture: 32 | 18 }): React.JSX.Element | null {
  if (mark === null) return null
  return (
    <span className="dsl-root" data-slim-mark={mark} aria-hidden="true">
      <TileMarkView mark={mark} m={slimMarkMetrics(picture)} title="" />
    </span>
  )
}
