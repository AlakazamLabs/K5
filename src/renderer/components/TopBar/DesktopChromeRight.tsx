import type { ReactNode } from 'react'
import WindowControls from './WindowControls'
import { getDesktopChrome } from '@/lib/desktop-chrome'

interface DesktopChromeRightProps {
  /** Page-level affordances (Esc, toggles) rendered left of window controls. */
  children?: ReactNode
  /** False: no min/max/close here (Desktop mode's bottom bar; they keep the
   *  top right in a strip of their own). */
  windowControls?: boolean
}

/** Right chrome: optional page controls, then min/max/close on Win/Linux. */
export default function DesktopChromeRight({
  children,
  windowControls = true,
}: DesktopChromeRightProps): React.JSX.Element | null {
  const chrome = getDesktopChrome()
  const controls = windowControls && chrome.windowControls
  if (!children && !controls) return null
  return (
    <div className="flex items-center gap-1 flex-shrink-0 self-stretch h-full">
      {children}
      {controls ? <WindowControls /> : null}
    </div>
  )
}
