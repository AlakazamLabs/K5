// A file's name in a chip, cut from the middle: the start gives way to
// "…" and the end (the last few characters of the name, then its type)
// always shows, so "Screen Recording 2026-12-17 at 4.14.52 PM.mov" reads
// "Screen Recording 2026-…4.14.52 PM.mov" where it doesn't fit, never
// "…at 4.14.52 P…". The whole name stays in the DOM (the chip's title and
// its ×'s label name it too), so assistive tech reads it in full.

import type { JSX } from 'react'

/** How many characters of the name before its type always show. */
export const FILE_NAME_TAIL_CHARS = 10

/** `name` as [start, end]: the end is the last FILE_NAME_TAIL_CHARS of the
 *  name before its type, then the type (".mov"). A name too short to be
 *  worth cutting comes back whole, with an empty end. */
export function splitFileName(name: string): [string, string] {
  const dot = name.lastIndexOf('.')
  const type = dot > 0 && name.length - dot <= 8 && !/\s/.test(name.slice(dot)) ? name.slice(dot) : ''
  const stem = name.slice(0, name.length - type.length)
  if (stem.length <= FILE_NAME_TAIL_CHARS + 4) return [name, '']
  return [stem.slice(0, stem.length - FILE_NAME_TAIL_CHARS), stem.slice(stem.length - FILE_NAME_TAIL_CHARS) + type]
}

/** The name on one line: the start truncates with "…", the end never does.
 *  `pre` keeps the space where the two parts meet. */
export function ThreadFileName({ name }: { name: string }): JSX.Element {
  const [start, end] = splitFileName(name)
  return (
    <span data-file-name="" className="flex min-w-0" style={{ flex: '0 1 auto' }}>
      <span data-file-name-start="" className="min-w-0 overflow-hidden text-ellipsis" style={{ whiteSpace: 'pre' }}>
        {start}
      </span>
      {end ? (
        <span data-file-name-end="" className="flex-none" style={{ whiteSpace: 'pre' }}>
          {end}
        </span>
      ) : null}
    </span>
  )
}
