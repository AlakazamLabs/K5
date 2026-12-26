// How the collapsed sidebar is shown, in every view: the one place the shell
// (Layout) asks. Today there is one style:
//
//   - 'hidden': nothing is drawn at the left and the page starts at the
//     window's edge; the open sidebar peeks in from the edge (EdgePeek.tsx,
//     rules in edge-peek.ts), and the bars show "Show sidebar".
//
// A new style is a new value here, and a branch where Layout draws the
// collapsed sidebar; nothing else reads "collapsed means hidden".

export type CollapsedStyle = 'hidden'

/** The collapsed sidebar's style for this window. */
export function useCollapsedStyle(): CollapsedStyle {
  return 'hidden'
}

/** Collapsed in this style, the sidebar draws nothing at the left and peeks
 *  from the edge (the bars' "Show sidebar" shows then). */
export function collapsedHidesSidebar(style: CollapsedStyle): boolean {
  return style === 'hidden'
}
