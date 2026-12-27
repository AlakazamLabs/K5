// The App Bar's right side scrolls when the window is too narrow for it.

/** Scrolls `box` sideways, at once, until `el` is in sight as a whole, with
 *  `room` CSS px beside it: for its focus ring, clear of the soft edge. A browser's own focus leaves
 *  an icon that is half in sight where it is. */
export function keepInSight(box: HTMLElement, el: Element, room = 20): void {
  const a = el.getBoundingClientRect()
  const b = box.getBoundingClientRect()
  // Boxes may come times the app zoom; what scrolls is in CSS px.
  const zoom = box.offsetWidth > 0 ? b.width / box.offsetWidth : 1
  const right = (a.right - b.right) / zoom + room
  const left = (b.left - a.left) / zoom + room
  if (right > 0) box.scrollLeft += right
  else if (left > 0) box.scrollLeft -= left
}

/** Marks at which end `box` scrolls on, for the soft edge there. */
export function noteScrollsOn(box: HTMLElement): void {
  box.toggleAttribute('data-more-start', box.scrollLeft > 1)
  box.toggleAttribute('data-more-end', box.scrollLeft < box.scrollWidth - box.clientWidth - 1)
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
