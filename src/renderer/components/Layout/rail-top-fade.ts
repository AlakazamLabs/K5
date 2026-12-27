// The pictures rail's list and its top fade (PicturesRail.tsx,
// pictures-rail.css `data-rail-top-shallow`): a list scrolled no further than
// the empty room above its first picture (the very top included) cuts
// nothing seen, so it has no fade over its first row. Measured once a frame
// at most, and only for changes that can move the first picture: rows added,
// removed or moved, a heading or banner above them, a scroll. A row's own
// content changing (a status glyph, a badge, its mark) never moves the
// picture of the first row, so it wakes nothing.

const LIST_ROW = '[data-agent-row], [data-active-row], .dsl-tile'

/** Mark each list's frame: shallow, or not. Reads layout. */
export function markTopShallow(inner: Element, lists: string): void {
  for (const list of Array.from(inner.querySelectorAll<HTMLElement>(lists))) {
    const frame = list.parentElement
    if (!frame) continue
    const pic = list.querySelector('[data-agent-row-avatar], .dsl-pic')
    const room = pic ? pic.getBoundingClientRect().top - list.getBoundingClientRect().top + list.scrollTop : 0
    const shallow = list.scrollTop <= room + 0.5
    if (shallow !== frame.hasAttribute('data-rail-top-shallow')) frame.toggleAttribute('data-rail-top-shallow', shallow)
  }
}

/** Do these mutations reach outside every row (so they may move the first
 *  picture)? A change inside a row never does. */
export function outsideRows(records: readonly Pick<MutationRecord, 'target'>[]): boolean {
  return records.some((r) => {
    const el = r.target instanceof Element ? r.target : r.target.parentElement
    return !el?.closest(LIST_ROW)
  })
}

/** `run` at most once a frame: `soon` asks for it, `cancel` drops a pending one. */
export function oncePerFrame(run: () => void): { soon: () => void; cancel: () => void } {
  let frame = 0
  return {
    soon: () => {
      if (frame !== 0) return
      frame = requestAnimationFrame(() => {
        frame = 0
        run()
      })
    },
    cancel: () => {
      if (frame !== 0) cancelAnimationFrame(frame)
      frame = 0
    },
  }
}
