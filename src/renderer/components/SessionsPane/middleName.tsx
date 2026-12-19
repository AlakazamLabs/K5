// A session's name, cut in the middle when there is no room: the end stays, so
// names that start the same ("grader-a11y", "grader-theme") still differ.
// CSS only (the head shrinks with an ellipsis, the tail never does): nothing is
// measured. The text is whole for screen readers and copying.

/** The part of `name` kept whole at the end: the last word after a dash,
 *  underscore, dot or space when it is 1 to 8 characters, else the last 4
 *  characters of a long name, else nothing (a short name is never split). */
export function nameTail(name: string): string {
  const m = /[-_. ]([^-_. ]{1,8})$/.exec(name)
  if (m && m.index > 0) return m[1]
  return name.length > 12 ? name.slice(-4) : ''
}

export function MiddleName({ name }: { name: string }): React.JSX.Element {
  const tail = nameTail(name)
  const head = tail ? name.slice(0, name.length - tail.length) : name
  return (
    <span data-middle-name="">
      <span data-name-head="">{head}</span>
      {tail ? <span data-name-tail="">{tail}</span> : null}
    </span>
  )
}
