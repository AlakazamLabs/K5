// "Show sidebar": while the sidebar is collapsed and hidden, in every view
// (it peeks from the edge, EdgePeek.tsx), the bar (the top bar, or
// Desktop mode's bottom bar) shows this small button. It is the visible way
// back for everyone: the keyboard, VoiceOver, touch, Windows, Linux and the
// browser (where there is no menu with Toggle Sidebar). A click pins the
// sidebar open, as the collapse shortcut does. Nothing at all otherwise:
// collapsed as pictures, the same button sits at the top of the rail
// (PicturesRail.tsx), so there is only ever one.

import { useSidebarStore } from '@/stores/sidebar'
import { Button } from '@/components/ui'
import { DoubleChevron } from '@/components/Sidebar/SidebarCollapseButton'
import { RailButton } from './RailButton'
import { useRailHidden } from './rail-hidden'

export const SHOW_SIDEBAR_LABEL = 'Show sidebar'

/** The bars' button: only while nothing of the sidebar is drawn. */
export function ShowSidebarButton(): React.JSX.Element | null {
  return useRailHidden() ? <PinSidebarButton /> : null
}

/** The same in the pictures rail, as the rail's other controls. */
export function RailPinButton(): React.JSX.Element {
  return (
    <RailButton label={SHOW_SIDEBAR_LABEL} data-show-sidebar="" onClick={() => useSidebarStore.getState().expand()}>
      <DoubleChevron direction="right" className="h-4 w-4" />
    </RailButton>
  )
}

/** The bars' button: a click pins the sidebar open. */
function PinSidebarButton(): React.JSX.Element {
  return (
    <Button
      variant="quiet"
      size="md"
      data-show-sidebar=""
      className="flex h-7 w-7 flex-shrink-0 items-center justify-center p-0!"
      aria-label={SHOW_SIDEBAR_LABEL}
      title={SHOW_SIDEBAR_LABEL}
      onClick={() => useSidebarStore.getState().expand()}
    >
      <DoubleChevron direction="right" className="h-4 w-4" />
    </Button>
  )
}
