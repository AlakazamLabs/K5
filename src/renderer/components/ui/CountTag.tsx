// The one tag for a quiet count: how many agents a group has, how many rows a
// section holds. Every one is drawn here, so a change here (or to the theme's
// tokens) is a change everywhere: a pill in Glass (`--radius-pill`), a chip
// with cut corners in Terminal (`data-k2-chamfer="chip"`, `--chamfer-chip`),
// the quiet wash (`--color-wash-2`) under secondary text. The transparent
// border keeps the cut's diagonal edge unseen. One height and one line, so a
// long number never grows its row.
//
// Not for a count whose colour means something (UnreadBadge, TicketCountBadge),
// a number in a sentence, or anything in a Garden.

import { cx } from './cx'

export const COUNT_TAG_CLASS =
  'inline-flex h-[18px] min-w-[18px] flex-shrink-0 items-center justify-center whitespace-nowrap rounded-[var(--radius-pill)] border border-transparent bg-[var(--color-wash-2)] px-1.5 type-hint font-medium normal-case leading-4 tracking-normal tabular-nums text-[var(--color-text-secondary)]'

export type CountTagProps = {
  /** The number, or a short form of it ("+2"). */
  count: number | string
  /** What is counted, for screen readers ("13 agents"), where the words beside it don't say. */
  label?: string
  title?: string
  className?: string
  'aria-hidden'?: 'true'
} & Record<`data-${string}`, string | undefined>

export function CountTag({ count, label, className, ...rest }: CountTagProps): React.JSX.Element {
  return (
    <span className={cx(COUNT_TAG_CLASS, className)} data-count-tag="" data-k2-chamfer="chip" aria-label={label} {...rest}>
      {count}
    </span>
  )
}
