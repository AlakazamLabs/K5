// The left nav's collapsible-section pieces (the Active and Pinned
// headers), shared so other collapsible sections (the Design notes tray)
// speak the same design language instead of copying the classes.

import type { ReactNode } from 'react'

/** A section header, all of it one button: hover and keyboard focus show on its
 *  caret alone, as the small shape « draws (globals.css, `.k2-section-head`). */
export const NAV_SECTION_HOVER_CLASS = 'k2-section-head outline-none'

/** The section name: small, uppercase, letter-spaced, muted. */
export function NavSectionLabel({ children }: { children: ReactNode }): React.JSX.Element {
  return (
    <span className="text-[10px] font-semibold tracking-wider text-[var(--color-text-muted)] uppercase" data-nav-section-label="">
      {children}
    </span>
  )
}

/** The count tag beside a section name (Active's "3"): the secondary text, as
 *  muted text on the tag's wash is under 4.5:1 on the dark Terminal nav. */
/** `cut`: Terminal's chip cut (Desktop mode's sidebar); without it, today's. */
export function NavCountTag({ count, testId, cut = false }: { count: number; testId?: string; cut?: boolean }): React.JSX.Element {
  return (
    <span
      className="text-[10px] text-[var(--color-text-secondary)] tabular-nums px-1.5 py-0.5 bg-white/[0.06] font-mono"
      data-nav-count-tag=""
      data-k2-chamfer={cut ? 'chip' : undefined}
      data-testid={testId}
    >
      {count}
    </span>
  )
}

/** The collapse chevron: points right when collapsed, down when open, and
 *  turns between the two. Its header's hover and focus shape is drawn round
 *  it (the span), so it takes no room of its own. */
export function NavSectionChevron({ collapsed }: { collapsed: boolean }): React.JSX.Element {
  return (
    <span className="relative isolate flex h-2.5 w-2.5 flex-shrink-0 text-[var(--color-text-muted)]" data-nav-section-caret="">
    <svg
      className="h-2.5 w-2.5"
      style={{ transition: 'transform 0.2s ease', transform: collapsed ? 'rotate(0deg)' : 'rotate(90deg)' }}
      fill="none"
      viewBox="0 0 24 24"
      stroke="currentColor"
      strokeWidth={2.5}
      aria-hidden="true"
      data-nav-section-chevron={collapsed ? 'collapsed' : 'open'}
    >
      <path strokeLinecap="round" strokeLinejoin="round" d="M9 5l7 7-7 7" />
    </svg>
    </span>
  )
}
