// The App Bar's right side scrolls when the window is too narrow for it.

/** Scrolls `box` sideways, at once, until `el` is in sight as a whole, with
 *  `room` CSS px beside it (for its focus ring, clear of the soft edge), or
 *  half of what is left where that is less: then it stands in the middle. A
 *  browser's own focus leaves an icon that is half in sight where it is. */
export function keepInSight(box: HTMLElement, el: Element, room = 30): void {
  const a = el.getBoundingClientRect()
  const b = box.getBoundingClientRect()
  // Boxes may come times the app zoom; what scrolls is in CSS px.
  const zoom = box.offsetWidth > 0 ? b.width / box.offsetWidth : 1
  const beside = Math.min(room, Math.max(0, Math.floor((b.width - a.width) / zoom / 2)))
  const right = (a.right - b.right) / zoom + beside
  const left = (b.left - a.left) / zoom + beside
  if (right > 0) box.scrollLeft += right
  else if (left > 0) box.scrollLeft -= left
}

/** Marks at which end `box` scrolls on, for the edge there, and the apps cut
 *  at one: an app with its count, in sight up to the line 6px inside an end
 *  where it goes on (desktop-bar.css). A box that isn't drawn cuts none of its own; what stands in another
 *  box is that one's to mark. */
export function noteScrollsOn(box: HTMLElement): void {
  box.toggleAttribute('data-more-start', box.scrollLeft > 1)
  box.toggleAttribute('data-more-end', box.scrollLeft < box.scrollWidth - box.clientWidth - 1)
  const b = box.getBoundingClientRect()
  if (b.width <= 0) {
    for (const app of box.querySelectorAll(':scope > [data-dock-cut]')) app.removeAttribute('data-dock-cut')
    return
  }
  const line = (6 * b.width) / (box.offsetWidth || b.width)
  const from = b.left + (box.hasAttribute('data-more-start') ? line - 0.5 : -1)
  const to = b.right - (box.hasAttribute('data-more-end') ? line - 0.5 : -1)
  for (const app of box.querySelectorAll('[data-dock-app-wrap]')) {
    const a = app.getBoundingClientRect()
    const count = app.querySelector('[data-dock-badge]')?.getBoundingClientRect()
    app.toggleAttribute('data-dock-cut', a.left < from || Math.max(a.right, count?.right ?? 0) > to)
  }
}

/** While `boxes` change size: the app in front stays in sight, and the soft
 *  edges are right. */
export function watchFrontApp(boxes: HTMLElement[]): () => void {
  if (typeof ResizeObserver === 'undefined') return () => {}
  const ro = new ResizeObserver(() => {
    for (const box of boxes) {
      const front = box.querySelector('[data-cur]')
      if (front) keepInSight(box, front)
      noteScrollsOn(box)
    }
  })
  for (const box of boxes) ro.observe(box)
  return () => ro.disconnect()
}
