// The App Bar's room: what is free between the bottom bar's left group (the
// page tabs, the server picker) and its right one (usage, tools, profile).
// Told to the stylesheet (desktop-bar.css) as how much each side takes; it
// keeps the App Bar in the window's middle, or as near as the room allows,
// and never over a group.

/** Keeps `--dm-room-left` and `--dm-room-right` on `bar`: CSS px from its
 *  edges to where the App Bar may begin, 8 px clear of what is drawn in
 *  `left` and `right`. Follows the window, the zoom and both groups. Whole
 *  in itself: a browser test runs its source. */
export function watchAppBarRoom(bar: HTMLElement, left: HTMLElement, right: HTMLElement): () => void {
  const GAP = 8
  const run = (): void => {
    const b = bar.getBoundingClientRect()
    // No layout (a test DOM): the whole bar.
    if (b.width <= 0 || bar.offsetWidth <= 0) return
    // Boxes may come times the app zoom; the stylesheet's px are CSS px.
    const zoom = b.width / bar.offsetWidth
    const boxes = (el: HTMLElement): DOMRect[] => Array.from(el.children, (c) => c.getBoundingClientRect()).filter((r) => r.width > 0)
    const takenLeft = Math.max(0, ...boxes(left).map((r) => r.right - b.left)) / zoom
    const takenRight = Math.max(0, ...boxes(right).map((r) => b.right - r.left)) / zoom
    bar.style.setProperty('--dm-room-left', `${takenLeft > 0 ? Math.ceil(takenLeft) + GAP : 0}px`)
    bar.style.setProperty('--dm-room-right', `${takenRight > 0 ? Math.ceil(takenRight) + GAP : 0}px`)
  }
  run()
  if (typeof ResizeObserver === 'undefined') return () => {}
  const ro = new ResizeObserver(run)
  const seen = new Set<Element>()
  const watch = (): void => {
    for (const el of [bar, ...Array.from(left.children), ...Array.from(right.children)]) {
      if (seen.has(el)) continue
      seen.add(el)
      ro.observe(el)
    }
  }
  watch()
  // One that comes or goes in a group.
  const mo = new MutationObserver(() => {
    watch()
    run()
  })
  mo.observe(left, { childList: true })
  mo.observe(right, { childList: true })
  return () => {
    ro.disconnect()
    mo.disconnect()
  }
}
