// The App Bar's room: what is free between the bottom bar's left group (the
// page tabs, the server picker) and its right one (usage, tools, profile).
// Told to the stylesheet (desktop-bar.css) as how much each side takes; it
// keeps the App Bar in the window's middle, or as near as the room allows,
// and never over a group.
//
// Too little room for the pinned apps, + and one other app at their smallest:
// `data-dock-wide`. The App Bar then has the window's whole width: in a row
// of its own above the groups while it is kept shown, else over them for as
// long as it is called up. `data-dock-tight`: even that is too narrow, and
// all of it scrolls. Both are decided by what is needed and what the groups
// take, never by how it came out, so nothing flips back and forth.

/** Keeps `--dm-room-left` and `--dm-room-right` on `bar`: CSS px from its
 *  edges to where the App Bar may begin, 8 px clear of what is drawn in
 *  `left` and `right`; and the two attributes above. Follows the window, the
 *  zoom, both groups and the apps in the App Bar. Whole in itself: a browser
 *  test runs its source. */
export function watchAppBarRoom(bar: HTMLElement, left: HTMLElement, right: HTMLElement): () => void {
  const GAP = 8
  /** An icon at its smallest, and the divider with its margins (desktop-bar.css). */
  const SMALLEST = 28
  const DIVIDER = 5
  const dock = (): HTMLElement | null => bar.querySelector('[data-desktop-dock]')
  const needed = (nav: HTMLElement): number => {
    const s = getComputedStyle(nav)
    const px = (v: string): number => parseFloat(v) || 0
    const parts = Array.from(nav.querySelector('[data-dock-row]')?.children ?? [], (el): number => (el.matches('[data-dock-app-wrap], [data-dock-plus], [data-dock-temporary]') ? SMALLEST : el.matches('[data-dock-sep]') ? DIVIDER : 0)).filter((w) => w > 0)
    const ends = px(s.paddingLeft) + px(s.paddingRight) + px(s.borderLeftWidth) + px(s.borderRightWidth)
    return ends + parts.reduce((sum, w) => sum + w, 0) + Math.max(0, parts.length - 1) * px(s.columnGap)
  }
  const run = (): void => {
    const b = bar.getBoundingClientRect()
    // No layout (a test DOM): the whole bar.
    if (b.width <= 0 || bar.offsetWidth <= 0) return
    // Boxes may come times the app zoom; the stylesheet's px are CSS px.
    const zoom = b.width / bar.offsetWidth
    const boxes = (el: HTMLElement): DOMRect[] => Array.from(el.children, (c) => c.getBoundingClientRect()).filter((r) => r.width > 0)
    const takenLeft = Math.max(0, ...boxes(left).map((r) => r.right - b.left)) / zoom
    const takenRight = Math.max(0, ...boxes(right).map((r) => b.right - r.left)) / zoom
    const fromLeft = takenLeft > 0 ? Math.ceil(takenLeft) + GAP : 0
    const fromRight = takenRight > 0 ? Math.ceil(takenRight) + GAP : 0
    bar.style.setProperty('--dm-room-left', `${fromLeft}px`)
    bar.style.setProperty('--dm-room-right', `${fromRight}px`)
    const nav = dock()
    const need = nav ? needed(nav) : 0
    bar.toggleAttribute('data-dock-wide', need > bar.offsetWidth - fromLeft - fromRight)
    bar.toggleAttribute('data-dock-tight', need > bar.offsetWidth - 2 * GAP)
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
  // One that comes or goes, in a group or in the App Bar, or the App Bar itself.
  let shown: HTMLElement | null = null
  const watchApps = (): void => {
    const nav = dock()
    const row = nav?.querySelector('[data-dock-row]')
    if (nav && row && nav !== shown) {
      mo.observe(row, { childList: true })
      // Another style has other gaps, and another height.
      ro.observe(nav)
    }
    shown = nav
  }
  const mo = new MutationObserver(() => {
    watch()
    watchApps()
    run()
  })
  mo.observe(bar, { childList: true })
  watchApps()
  mo.observe(left, { childList: true })
  mo.observe(right, { childList: true })
  return () => {
    ro.disconnect()
    mo.disconnect()
  }
}
