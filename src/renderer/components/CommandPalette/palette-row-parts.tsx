// The palette's rows, in parts: the row's box in each Style, the agent's
// name with the typed words marked, and the quieter second line (the
// agent's server and folder).

import { cx } from '@/components/ui'
import { ACCENT_ROW, ON_ACCENT_QUIET } from '@/components/ui/on-accent'
import { ServerIcon } from '../icons/K2Icons'

/** Glass: a rounded tile in from the panel's sides by the menu inset, the
 *  menu rows' corner (the box's radius less that inset), and no outline on
 *  the picked one; its words keep their 16px left edge. Terminal: the full
 *  width square bar. */
const GLASS_ROW =
  '[html[data-style=glass]_&]:mx-[var(--inset-menu)] [html[data-style=glass]_&]:px-[calc(1rem-var(--inset-menu))] [html[data-style=glass]_&]:rounded-[max(0px,calc(var(--radius-box)-var(--inset-menu)))]'
export const GLASS_PICKED_NO_EDGE = '[html[data-style=glass]_&]:[box-shadow:none]'

/** A result's row; the picked one is filled with the accent. */
export const rowClass = (picked: boolean): string =>
  cx('flex items-center gap-3 px-4 py-2 cursor-pointer', GLASS_ROW, picked ? cx(ACCENT_ROW, GLASS_PICKED_NO_EDGE) : 'text-[var(--color-text-primary)]')
/** Its words: a name, and a quieter line under it. */
export const wordsClass = (picked: boolean): string => cx('flex-1 min-w-0', picked && ON_ACCENT_QUIET)
/** That quieter line, on one line. */
export const SECOND_LINE = 'text-[10px] flex items-center min-w-0 whitespace-nowrap text-[var(--color-text-muted)]'

/** Where each typed word appears in `name` as typed (any case), merged;
 *  nothing for letters that only appear scattered. */
export function matchRanges(name: string, query: string): Array<[number, number]> {
  const lower = name.toLowerCase()
  const spans: Array<[number, number]> = []
  for (const word of query.toLowerCase().split(/\s+/).filter(Boolean)) {
    for (let at = lower.indexOf(word); at !== -1; at = lower.indexOf(word, at + 1)) spans.push([at, at + word.length])
  }
  spans.sort((a, b) => a[0] - b[0])
  const merged: Array<[number, number]> = []
  for (const s of spans) {
    const last = merged[merged.length - 1]
    if (last && s[0] <= last[1]) last[1] = Math.max(last[1], s[1])
    else merged.push([...s])
  }
  return merged
}

/** The name, the typed words in it heavier. The weight comes from a stroke
 *  in the text's own colour, so no letter moves. */
export function MatchedName({ name, query }: { name: string; query: string }): React.JSX.Element {
  const parts: React.ReactNode[] = []
  let at = 0
  for (const [from, to] of matchRanges(name, query)) {
    if (from > at) parts.push(name.slice(at, from))
    parts.push(
      <span key={from} data-palette-match="" className="[-webkit-text-stroke:0.03em_currentColor]">
        {name.slice(from, to)}
      </span>,
    )
    at = to
  }
  if (at < name.length) parts.push(name.slice(at))
  return <span className="text-xs truncate block">{parts}</span>
}

/** The second line: the server's icon and name, then " · " and the folder.
 *  The folder gives way first, shortened at its start, so its last folders
 *  always show; the server's name is cut only when it alone is too long. */
export function SecondLine({ server, folder }: { server: string | null; folder: string | null }): React.JSX.Element | null {
  if (server === null && folder === null) return null
  return (
    <span className={SECOND_LINE} data-palette-line="">
      {server !== null && (
        <span className="flex items-center min-w-0" data-palette-place="">
          <ServerIcon size={9} className="shrink-0 mr-1" />
          <span className="truncate">{server}</span>
        </span>
      )}
      {server !== null && folder !== null && <span className="shrink-0">&nbsp;·&nbsp;</span>}
      {folder !== null && (
        // Right to left, so the cut and its "…" fall at the folder's start;
        // the path inside stays left to right.
        <span dir="rtl" className="flex-1 min-w-0 truncate text-left" data-palette-folder="">
          <span dir="ltr">{folder}</span>
        </span>
      )}
    </span>
  )
}
