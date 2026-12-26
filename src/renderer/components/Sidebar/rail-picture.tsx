// An agent's picture on its own (the collapsed sidebar's pictures rail,
// Layout/PicturesRail.tsx): what its row says there, and the unread dot the
// picture carries in place of the count after the name.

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

/** Does the picture wear the needs-you ring? The same answer slim, as a row
 *  and as a tile: its status says it needs you, or cards of it wait on you
 *  (the row says those with a count too). */
export function pictureNeedsYou(p: RowPicture | undefined, needsYou: boolean): boolean {
  return !p?.stale && (needsYou || !!p?.waiting)
}

/** "<agent>, on <server>, Sign in, needs you, unread": what shows, in words.
 *  `needsYou`: the picture's own (pictureNeedsYou). */
export function pictureName(name: string, p: RowPicture | undefined, needsYou: boolean): string {
  return [
    name,
    p?.why || (p?.server ? `on ${p.server}` : ''),
    (!p?.why && p?.action) || '',
    needsYou ? 'needs you' : '',
    (p?.unread?.count ?? 0) > 0 ? 'unread' : '',
  ]
    .filter(Boolean)
    .join(', ')
}

export function RailUnreadDot({ unread }: { unread: RowPicture['unread'] }): React.JSX.Element | null {
  if (!unread || unread.count <= 0) return null
  return <span aria-hidden="true" data-rail-unread={unread.muted ? 'muted' : 'unread'} />
}
