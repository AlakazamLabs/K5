// Where a Settings nav row sits in its column: the cog's list (Settings.tsx)
// and the profile panel's (ProfilePanel.tsx) share these, so the two can't
// drift apart.
//
// The rows take the app's own keyboard ring (k2-focus): outside Terminal a
// 2px ring in the accent as text, the same in every engine (the system's own
// ring was too faint on the panel and on the selected row). Here it is drawn
// just inside the row's edge (2px in, where the house rule puts it 2px out),
// so it never lies on the next row's fill, the header's divider or the scroll
// bar. The class is !important: the house rule is unlayered and would win
// over a plain utility. Terminal's cut ring, drawn by data-k2-chamfer, reaches
// 1px out and is unchanged.
//
// The column (.settings-nav-scroll) scrolls, keeps a 6px lane for its bar on
// the right, and clips everything past its edges. So:
// - The row stops short of the lane: 2px outside Terminal (the ring is inside
//   the row), 4px in Terminal (its ring reaches 1px out, and keeps 3px).
// - Its left margin is that plus the lane's 6px, so the selected and hover
//   highlight sits as far from both sides of the column: 8px, 10px in Terminal.
// - Its padding makes up the rest, so the labels line up with the header's
//   title (16px in, 28px in a group, like a SOON row) and a badge, tag or
//   chevron with the header's search button (16px from the right), in every
//   look. Outside Terminal that leaves 6px between the ring and the text.
// The Terminal values are spelled out with their variant in full: Tailwind
// finds class names in the source text.

/** The scrolling list the rows sit in. */
export const NAV_LIST = 'settings-nav-scroll flex-1 py-1 overflow-y-scroll overflow-x-hidden'

/** The row's keyboard ring, margins and width. */
export const NAV_ROW_PLACE =
  'k2-focus focus-visible:outline-offset-[-2px]! ml-2 mr-0.5 w-[calc(100%-10px)] ' +
  '[html[data-style=terminal]_&]:ml-2.5 [html[data-style=terminal]_&]:mr-1 [html[data-style=terminal]_&]:w-[calc(100%-14px)]'

/** A top-level row's padding. */
export const NAV_ROW_PAD = 'px-2 [html[data-style=terminal]_&]:px-1.5'

/** A row inside a group: its label 12px further in. */
export const NAV_ROW_PAD_NESTED = 'pl-5 pr-2 [html[data-style=terminal]_&]:pl-[18px] [html[data-style=terminal]_&]:pr-1.5'
