// The nav footer's parts: its row, and its plus.

/** The footer row. A container, so what is in it can drop a hint when the nav
 *  is narrow (under 12.5rem, a sidebar narrower than about 225px). */
export const NAV_FOOTER_ROW_CLASS = '@container flex'

/** The footer's plus. */
export function NavFooterPlus(): React.JSX.Element {
  return (
    <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
      <path strokeLinecap="round" strokeLinejoin="round" d="M12 4v16m8-8H4" />
    </svg>
  )
}
