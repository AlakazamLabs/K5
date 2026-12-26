// The open sidebar's bottom row, in Home and in the Server view alike
// (K2 Design's Home nav mock): [ ⌘K search field ][ + ].
//
// - The field is the command palette's entry point, not a filter: it reads
//   like the palette ("Search…", with a ⌘K hint) and clicking it,
//   typing in it (the text carries over) or ⌘K opens the real palette.
//   When the palette closes with nothing focused, focus comes back here.
// - + opens Add to Home on the current group (`AddToHomeModal`); in the
//   Server view, its Add menu (Sidebar/ServerNavFooter.tsx).
//
// The row is a container: under 12.5rem (a nav under about 225px) the ⌘K
// hint drops, so the placeholder keeps its room. The 8px gap is the
// footer's (`NAV_COLLAPSE_GAP_PX`).

import { forwardRef, useRef } from 'react'
import { Button, cx, type ButtonProps } from '@/components/ui'
import { SearchField } from '@/components/ui/SearchField'
import { NAV_FOOTER_ROW_CLASS, NavFooterPlus } from '@/components/Sidebar/NavFooterButton'
import { RailGlyph } from '@/components/Layout/RailButton'
import { useCommandPaletteStore } from '@/stores/command-palette'
import { useHomeAddPickerStore } from './home-room'

/** What it says: short enough to read whole beside the ⌘K hint at the
 *  sidebar's default width in every look ("Search agents…" is cut in
 *  Terminal's mono). The accessible name says what it searches. */
export const NAV_PALETTE_PLACEHOLDER = 'Search…'
export const NAV_PALETTE_LABEL = 'Search agents (⌘K)'

/** The footer field's height: the footer row's (32px), not the standalone
 *  36px; room on the right for the ⌘K hint while it shows (narrow, it goes
 *  and gives its room back), and a placeholder that ends in an ellipsis where
 *  it still doesn't fit. */
export const NAV_PALETTE_FIELD_STYLE = { '--control-search-height': '32px', paddingRight: 'var(--palette-hint-room, 40px)', textOverflow: 'ellipsis' } as React.CSSProperties

/** Open the palette from `field`, with `text`; when it closes and nothing
 *  else took focus, focus comes back to `field`. */
function openPaletteFrom(field: HTMLElement | null, text: string): void {
  useCommandPaletteStore.getState().open(text)
  const off = useCommandPaletteStore.subscribe((s) => {
    if (s.isOpen) return
    off()
    requestAnimationFrame(() => {
      const a = document.activeElement
      if (field && field.isConnected && (!a || a === document.body)) field.focus()
    })
  })
}

/** The ⌘K field: looks like a search field, opens the palette. */
export function NavPaletteField({ className }: { className?: string }): React.JSX.Element {
  const ref = useRef<HTMLInputElement>(null)
  return (
    <span className={cx('relative flex min-w-0 flex-1 items-center @max-[12.5rem]:[--palette-hint-room:12px]', className)} data-home-palette-field="" data-rail-part="search">
      <SearchField
        ref={ref}
        type="text"
        value=""
        placeholder={NAV_PALETTE_PLACEHOLDER}
        aria-label={NAV_PALETTE_LABEL}
        aria-haspopup="dialog"
        aria-keyshortcuts="Meta+K"
        title={NAV_PALETTE_LABEL}
        autoComplete="off"
        spellCheck={false}
        escapeClears={false}
        className="w-full"
        style={NAV_PALETTE_FIELD_STYLE}
        data-home-palette-input=""
        onChange={(e) => {
          const text = e.target.value
          if (text) openPaletteFrom(ref.current, text)
        }}
        onClick={() => openPaletteFrom(ref.current, '')}
        onKeyDown={(e) => {
          if (e.key === 'Enter' || e.key === 'ArrowDown') {
            e.preventDefault()
            openPaletteFrom(ref.current, '')
          }
        }}
      />
      <kbd
        aria-hidden="true"
        data-home-palette-kbd=""
        className="pointer-events-none absolute right-2 z-[2] border border-[var(--color-border)] bg-[var(--color-bg)] px-1.5 py-0.5 text-[10px] leading-none text-[var(--color-text-muted)] rounded-[var(--radius-selector)] @max-[12.5rem]:hidden"
      >
        ⌘K
      </kbd>
    </span>
  )
}

/** The round + itself, with no action of its own. In the bottom row
 *  (`data-home-footer-row`) globals.css draws it as Frost by
 *  `data-home-add-open`, whoever's it is. */
export const FooterPlusButton = forwardRef<HTMLButtonElement, Omit<ButtonProps, 'children' | 'variant' | 'size'>>(function FooterPlusButton({ className, ...rest }, ref) {
  return (
    <Button ref={ref} variant="quiet" size="md" data-frost-shape="round" data-nav-control="" className={cx('flex h-8 w-8 flex-shrink-0 items-center justify-center p-0!', className)} {...rest}>
      <RailGlyph>
        <NavFooterPlus />
      </RailGlyph>
    </Button>
  )
})

/** + : Add to Home on the current group. `place` says which + opened it
 *  (focus goes back to it on close). The footer's quiet control: the
 *  control edge and cut corners in Terminal, 32 × 32. In Glass the footer's
 *  + is Frost, a round glass button like the nav's others (globals.css,
 *  "The Home nav footer"); the empty Home's + stays the quiet Button. */
export const HomeAddButton = forwardRef<
  HTMLButtonElement,
  { place: 'footer' | 'empty'; label?: string; title?: string; className?: string }
>(function HomeAddButton({ place, label = 'Add to Home', title = 'Add to Home', className }, ref) {
  return (
    <FooterPlusButton
      ref={ref}
      data-material={place === 'footer' ? 'frost' : undefined}
      data-home-add-open={place}
      data-rail-part={place === 'footer' ? 'add' : undefined}
      data-tour={place === 'footer' ? 'home-add' : undefined}
      aria-label={label}
      title={title}
      aria-haspopup="dialog"
      className={className}
      onClick={(e) => useHomeAddPickerStore.getState().setOpen(true, e.currentTarget)}
    />
  )
})

/** The bottom row, with no line over it: the ⌘K field, then the + (`children`). */
export function NavFooterRow({ children }: { children: React.ReactNode }): React.JSX.Element {
  return (
    <div className="relative flex flex-shrink-0 flex-col gap-2 px-3 pb-3 pt-2" data-nav-footer="">
      <div className={`${NAV_FOOTER_ROW_CLASS} items-center gap-2`} data-home-footer-row="">
        <NavPaletteField />
        {children}
      </div>
    </div>
  )
}

export function HomeNavFooterRow(): React.JSX.Element {
  return (
    <NavFooterRow>
      <HomeAddButton place="footer" />
    </NavFooterRow>
  )
}
