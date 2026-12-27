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
 *  and as a tile: a terminal of it waits on you. Never for cards: the row has
 *  their count, the slim picture its dot. */
export function pictureNeedsYou(p: RowPicture | undefined, needsYou: boolean): boolean {
  return !p?.stale && needsYou
}

/** Unread messages, or cards that wait on you: the one dot. Grey when only
 *  muted messages are unread. */
function hasUnread(p: RowPicture): boolean {
  return (p.unread?.count ?? 0) > 0 || !!p.waiting
}

/** "<agent>, on <server>, Sign in, needs you, unread": what shows, in words.
 *  `needsYou`: the picture's own (pictureNeedsYou). */
export function pictureName(name: string, p: RowPicture | undefined, needsYou: boolean): string {
  return [
    name,
    p?.why || (p?.server ? `on ${p.server}` : ''),
    (!p?.why && p?.action) || '',
    needsYou ? 'needs you' : '',
    p && hasUnread(p) ? 'unread' : '',
  ]
    .filter(Boolean)
    .join(', ')
}

export function RailUnreadDot({ picture }: { picture: RowPicture | undefined }): React.JSX.Element | null {
  if (!picture || !hasUnread(picture)) return null
  return <span aria-hidden="true" data-rail-unread={picture.unread?.muted && !picture.waiting ? 'muted' : 'unread'} />
}
