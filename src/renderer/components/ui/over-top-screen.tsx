// A question that can't wait for the sign-in screen to go (quitting): while the
// screen stands it is drawn in it, on top, where it can be seen and answered.
// Everything else opened meanwhile waits under it.
//
// When the screen comes or goes the question is drawn anew in its other place.
// That is wanted: opened again it counts as the last one opened, so it is on
// top of a screen that came up after it. The cursor stays on the same button.

import { useEffect, useLayoutEffect, useRef, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { onTopScreen, useTopScreenHost } from '@/lib/top-screen'

const STOPS = 'button, input, select, textarea, a[href]'

export function OverTopScreen({ children }: { children: ReactNode }): React.JSX.Element {
  const host = useTopScreenHost()
  const box = useRef<HTMLDivElement>(null)
  /** Which of its buttons had the cursor as the screen came or went. */
  const at = useRef(-1)
  const stops = (): HTMLElement[] => [...(box.current?.querySelectorAll<HTMLElement>(STOPS) ?? [])]
  useLayoutEffect(
    () =>
      onTopScreen(() => {
        at.current = stops().indexOf(document.activeElement as HTMLElement)
      }),
    [],
  )
  useEffect(() => {
    const was = at.current
    at.current = -1
    if (was < 0) return
    // After the dialog's own first focus.
    const frame = requestAnimationFrame(() => stops()[was]?.focus())
    return () => cancelAnimationFrame(frame)
  }, [host])
  const drawn = (
    <div ref={box} className="contents">
      {children}
    </div>
  )
  return host ? <>{createPortal(drawn, host)}</> : drawn
}
