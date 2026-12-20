// Desktop mode's narrow fallback, the frame. It measures the desktop; below
// the width where two windows fit side by side it draws the tab strip
// (`DesktopTabStrip`) above the window layer and tells the layer, through
// `DesktopNarrowContext`, to draw only the focused window, filling the area
// (`DesktopWindows`). The window layer is always the same child
// in the same place, so crossing the line either way never remounts a
// window: terminals keep their sessions, pages don't reload.

import { createContext, useContext, useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { nextDesktopNarrow } from '@/lib/desktop-mode/narrow'
import { DesktopTabStrip } from './DesktopTabStrip'

/** True while the desktop shows its windows as tabs. The window layer reads
 *  it. */
export const DesktopNarrowContext = createContext(false)

export function useDesktopNarrow(): boolean {
  return useContext(DesktopNarrowContext)
}

export function DesktopNarrowFrame({ children }: { children: ReactNode }): React.JSX.Element {
  const ref = useRef<HTMLDivElement>(null)
  const [narrow, setNarrow] = useState(false)
  useLayoutEffect(() => {
    const el = ref.current
    if (!el) return
    const measure = (width: number): void => setNarrow((prev) => nextDesktopNarrow(prev, width))
    // CSS px, as the observer's content box (App Zoom scales the rect).
    measure(el.clientWidth)
    if (typeof ResizeObserver === 'undefined') return
    const ro = new ResizeObserver((entries) => {
      const box = entries[entries.length - 1]?.contentRect
      if (box) measure(box.width)
    })
    ro.observe(el)
    return () => ro.disconnect()
  }, [])

  return (
    <div ref={ref} className="absolute inset-0 flex flex-col" data-desktop-narrow-frame="" data-desktop-narrow={narrow ? '' : undefined}>
      {narrow ? <DesktopTabStrip /> : null}
      <div className="relative min-h-0 flex-1" data-desktop-window-area="">
        <DesktopNarrowContext.Provider value={narrow}>{children}</DesktopNarrowContext.Provider>
      </div>
    </div>
  )
}
