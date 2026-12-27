// "Show sidebar" in the bar (the top bar, or Desktop mode's bottom bar):
// only while the collapsed sidebar is hidden (it peeks from the edge,
// EdgePeek.tsx) and only where no input can hover (a tablet in the browser),
// where an edge a few px wide can't be tapped. Followed live. Everywhere
// else the edge's own handle is the way back for the keyboard and screen
// readers, and the edge for the pointer, so the bar has no second » (touch
// laptops with a mouse or trackpad included). A click pins the sidebar open,
// as the collapse shortcut does. Collapsed as pictures, the slim rail has the
// same button at its top (RailPinButton, PicturesRail.tsx).

import { useEffect, useState } from 'react'
import { useSidebarStore } from '@/stores/sidebar'
import { Button } from '@/components/ui'
import { DoubleChevron } from '@/components/Sidebar/SidebarCollapseButton'
import { RailButton } from './RailButton'
import { useRailHidden } from './rail-hidden'
import { SHOW_SIDEBAR_LABEL } from './show-sidebar-label'

export { SHOW_SIDEBAR_LABEL }

/** No input on this device can hover (touch only). */
export const NO_HOVER_QUERY = '(any-hover: none)'

function noHoverNow(): boolean {
  return typeof window !== 'undefined' && typeof window.matchMedia === 'function' && window.matchMedia(NO_HOVER_QUERY).matches
}

/** Touch only, followed live (a keyboard or mouse plugged in, or taken away). */
export function useNoHover(): boolean {
  const [noHover, setNoHover] = useState(noHoverNow)
  useEffect(() => {
    if (typeof window.matchMedia !== 'function') return
    const mq = window.matchMedia(NO_HOVER_QUERY)
    const read = (): void => setNoHover(mq.matches)
    read()
    mq.addEventListener('change', read)
    return () => mq.removeEventListener('change', read)
  }, [])
  return noHover
}

/** The bars' button: only while nothing of the sidebar is drawn, on touch. */
export function ShowSidebarButton(): React.JSX.Element | null {
  const hidden = useRailHidden()
  const noHover = useNoHover()
  return hidden && noHover ? <PinSidebarButton /> : null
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
