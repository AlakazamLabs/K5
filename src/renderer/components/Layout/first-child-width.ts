// The width the row's first child is drawn at (the collapsed rail: the
// window buttons' 48px, or the tiles rail's wider column), followed live:
// a rail swapped for another (Home and Server view, tiles on or off) or
// resized is heard, so the pages beside it are placed again
// (sidebar-moves-pages).

import { useLayoutEffect, useState } from 'react'

export function useFirstChildWidth(row: React.RefObject<HTMLElement | null>, on: boolean): number {
  const [width, setWidth] = useState(0)
  useLayoutEffect(() => {
    const el = row.current
    if (!el || !on) return
    let ro: ResizeObserver | null = null
    let child: HTMLElement | null = null
    const read = (): void => {
      if (child) setWidth(Math.round(child.getBoundingClientRect().width * 100) / 100)
    }
    const attach = (): void => {
      const next = el.firstElementChild as HTMLElement | null
      if (next === child) return
      ro?.disconnect()
      child = next
      read()
      if (child && typeof ResizeObserver !== 'undefined') {
        ro = new ResizeObserver(read)
        ro.observe(child)
      }
    }
    attach()
    const mo = typeof MutationObserver !== 'undefined' ? new MutationObserver(attach) : null
    mo?.observe(el, { childList: true })
    return () => {
      ro?.disconnect()
      mo?.disconnect()
    }
  }, [row, on])
  return width
}
