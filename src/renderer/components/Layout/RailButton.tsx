// A control in the slim rail of pictures (PicturesRail.tsx), in both views:
// » at the top, Home's "…", search and the +. 32 x 32, no fill at rest and
// muted ink; the row hover and secondary ink on hover, round in Glass; the
// app's focus ring. `part` is the control's name in both forms of the
// sidebar: focus goes from one to the other by it (picture-flight.ts).

import { forwardRef, type ButtonHTMLAttributes } from 'react'
import { EllipsisIcon, SearchIcon } from 'lucide-react'
import { K2_ICON_PX, K2_ICON_STROKE } from '@/components/icons/K2Icons'
import { useCommandPaletteStore } from '@/stores/command-palette'
import { useTip } from '@/lib/tip'

export const RAIL_BUTTON_CLASS =
  'no-drag relative flex h-8 w-8 flex-shrink-0 cursor-pointer items-center justify-center text-[var(--color-text-muted)] transition-colors hover:bg-[var(--color-row-hover)] hover:text-[var(--color-text-secondary)] [[data-style=glass]_&]:rounded-[var(--radius-selector)]'

export const RailButton = forwardRef<HTMLButtonElement, Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'title' | 'aria-label' | 'className'> & { label: string; hint?: string; part?: string }>(
  function RailButton({ label, hint = label, part, children, ...rest }, ref) {
    const tip = useTip()
    return (
      <button ref={ref} type="button" data-k2-focus="" data-rail-button="" data-rail-part={part} className={RAIL_BUTTON_CLASS} title={tip(hint)} aria-label={label} {...rest}>
        {children}
      </button>
    )
  },
)

/** A control's glyph, the part of it that travels between the slim rail and the
 *  open sidebar (picture-flight.ts). Its control carries `data-rail-part`. */
export function RailGlyph({ children }: { children: React.ReactNode }): React.JSX.Element {
  return (
    <span data-rail-part-picture="" className="flex flex-shrink-0">
      {children}
    </span>
  )
}

const ICON = { size: K2_ICON_PX, strokeWidth: K2_ICON_STROKE, strokeLinecap: 'square', strokeLinejoin: 'miter', 'aria-hidden': true, focusable: false } as const

/** Search: the command palette. */
export function RailSearchButton({ label }: { label: string }): React.JSX.Element {
  return (
    <RailButton label={label} part="search" aria-haspopup="dialog" aria-keyshortcuts="Meta+K" onClick={() => useCommandPaletteStore.getState().toggle()}>
      <RailGlyph>
        <SearchIcon {...ICON} />
      </RailGlyph>
    </RailButton>
  )
}

/** "…", in the row under »: what the open top row's "…" does. */
export function RailMoreButton(props: { label: string; onClick: () => void; 'aria-haspopup'?: 'dialog'; 'data-group-edit-open'?: '' }): React.JSX.Element {
  return (
    <RailButton {...props} part="edit" onClick={() => props.onClick()}>
      <RailGlyph>
        <EllipsisIcon {...ICON} />
      </RailGlyph>
    </RailButton>
  )
}
