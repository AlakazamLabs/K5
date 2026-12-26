// Home groups: the slim rail of pictures (Layout/PicturesRail.tsx) has no
// room for the current group's name, and two groups can share agents, so
// after each switch there (⌥⌘N, the swipe) the name shows for a moment in a
// small flag beside the rail, level with the group icons, and
// is read out politely. Not on first paint, nor when the rail comes back to
// slim. It wears the bar's name tip (home-groups.css).

import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { clientRectToCss } from '@/lib/app-zoom'
import { useBrowserOverlay } from '@/lib/browser-overlay'
import { useHomesStore, selectedHome } from '@/stores/homes'

export const GROUP_NAME_FLASH_MS = 1500

export default function GroupNameFlash({ id, name }: { id: string; name: string }): React.JSX.Element | null {
  const [shown, setShown] = useState(false)
  const first = useRef(true)
  const ref = useRef<HTMLSpanElement>(null)
  // It sits beside the rail, over the room: claim its box over a live
  // Browser page while it shows.
  // A toast: it says something and holds nothing, so the rail still opens.
  useBrowserOverlay({ active: shown, ref, kind: 'toast' })
  // Level with the group icons, upright in the rail.
  const [top, setTop] = useState<number | null>(null)
  useLayoutEffect(() => {
    const el = ref.current
    const bar = shown ? document.querySelector('[data-rail-foot] [data-home-group-bar]') : null
    if (!el?.offsetParent || !bar) return setTop(null)
    const [b, p] = [clientRectToCss(bar.getBoundingClientRect()), clientRectToCss(el.offsetParent.getBoundingClientRect())]
    setTop(Math.round(b.top + b.height / 2 - p.top - el.offsetHeight / 2))
  }, [shown, id])
  useEffect(() => {
    if (first.current) {
      first.current = false
      return
    }
    setShown(true)
    const t = setTimeout(() => setShown(false), GROUP_NAME_FLASH_MS)
    return () => clearTimeout(t)
  }, [id])
  if (!shown) return null
  return (
    <span
      ref={ref}
      role="status"
      aria-live="polite"
      data-group-name-flash={id}
      data-group-float="tip"
      style={top === null ? undefined : { top }}
      className="pointer-events-none absolute left-full top-1.5 z-10 ml-2.5 whitespace-nowrap px-2 py-1 text-[11px] text-[var(--color-text-primary)]"
    >
      {name}
    </span>
  )
}

/** The same, for Home's current group. */
export function CurrentGroupFlash(): React.JSX.Element {
  const id = useHomesStore((s) => selectedHome(s).id)
  const name = useHomesStore((s) => selectedHome(s).name)
  return <GroupNameFlash id={id} name={name} />
}
