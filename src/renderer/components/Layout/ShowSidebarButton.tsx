// "Show sidebar": while the sidebar is collapsed it draws no rail, in every
// view (it peeks from the edge, EdgePeek.tsx), and the bar (the top bar, or
// Desktop mode's bottom bar) shows this small button. It is the visible way
// back for everyone: the keyboard, VoiceOver, touch, Windows, Linux and the
// browser (where there is no menu with Toggle Sidebar). A click pins the
// sidebar open, as the collapse shortcut does. Nothing at all otherwise.

import { useSidebarStore } from '@/stores/sidebar'
import { Button } from '@/components/ui'
import { DoubleChevron } from '@/components/Sidebar/SidebarCollapseButton'
import { useRailHidden } from './rail-hidden'

export const SHOW_SIDEBAR_LABEL = 'Show sidebar'

export function ShowSidebarButton(): React.JSX.Element | null {
  const hidden = useRailHidden()
  if (!hidden) return null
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
