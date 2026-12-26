// The name + agent count inside the two nav pickers (the Agents sidebar's
// focus-group dropdown and the Home picker), so both read the same: the
// count sits right after the name ("WORK 12"), not at the far edge. A long
// name truncates with an ellipsis; the count never shrinks, so it stays
// visible. The wrapper takes the free width, so the chevron / check stays
// at the right. A cut-off name shows in full on hover, tips on or off.

import { showTitleIfCutOff } from '@/lib/cut-off-title'
import { CountTag } from '@/components/ui/CountTag'

/** The picker button's label: name, then its count. */
export function PickerTriggerLabel({ name, count }: { name: string; count?: number }): React.JSX.Element {
  return (
    <span className="flex-1 min-w-0 flex items-center gap-1.5" data-picker-label="">
      <span
        className="min-w-0 truncate text-[11px] font-semibold text-[var(--color-text-primary)] uppercase tracking-wide"
        data-picker-name=""
        onMouseEnter={showTitleIfCutOff}
      >
        {name}
      </span>
      {count !== undefined && (
        <CountTag count={count} data-picker-count="" />
      )}
    </span>
  )
}

/** A menu row's label: name, then its count. */
export function PickerOptionLabel({ name, count }: { name: string; count?: number }): React.JSX.Element {
  return (
    <span className="flex-1 min-w-0 flex items-center gap-1.5" data-picker-label="">
      <span className="min-w-0 truncate" data-picker-name="" onMouseEnter={showTitleIfCutOff}>
        {name}
      </span>
      {count !== undefined && (
        <CountTag count={count} data-picker-count="" />
      )}
    </span>
  )
}
