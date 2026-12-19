// A session's name, cut in the middle when there is no room: the end stays, so
// names that start the same ("grader-a11y", "grader-theme") still differ.
// CSS only (the head shrinks with an ellipsis, the tail never does): nothing is
// measured. Cuts fall between whole characters (an emoji is never split), a
// space before the tail is kept, and screen readers hear the whole name once.

const SEPARATORS = new Set(['-', '_', '.', ' '])

/** `s` as whole characters: grapheme clusters where the engine has them,
 *  else code points. */
export function characters(s: string): string[] {
  const Seg = (Intl as unknown as { Segmenter?: new (l?: string, o?: { granularity: 'grapheme' }) => { segment(s: string): Iterable<{ segment: string }> } }).Segmenter
  if (Seg) return Array.from(new Seg(undefined, { granularity: 'grapheme' }).segment(s), (x) => x.segment)
  return Array.from(s)
}

/** The part of `name` kept whole at the end: the last word after a dash,
 *  underscore, dot or space when it is 1 to 8 characters, else the last 4
 *  characters of a name over 12, else nothing (a short name is never split). */
export function nameTail(name: string): string {
  const chars = characters(name)
  let sep = -1
  for (let i = chars.length - 1; i >= 0; i--) {
    if (SEPARATORS.has(chars[i])) {
      sep = i
      break
    }
  }
  const after = chars.length - 1 - sep
  if (sep > 0 && after >= 1 && after <= 8) return chars.slice(sep + 1).join('')
  return chars.length > 12 ? chars.slice(-4).join('') : ''
}

export function MiddleName({ name }: { name: string }): React.JSX.Element {
  const tail = nameTail(name)
  if (!tail) {
    return (
      <span data-middle-name="">
        <span data-name-head="">{name}</span>
      </span>
    )
  }
  const head = name.slice(0, name.length - tail.length)
  return (
    <span data-middle-name="">
      <span className="sr-only">{name}</span>
      <span data-name-head="" aria-hidden="true">
        {head}
      </span>
      <span data-name-tail="" aria-hidden="true">
        {tail}
      </span>
    </span>
  )
}
