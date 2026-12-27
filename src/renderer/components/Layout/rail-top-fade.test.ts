// @vitest-environment jsdom
// The rail's top fade is measured once a frame at most, and only for changes
// that can move the first picture: rows added, removed or moved, a heading or
// banner above them, a scroll. A row's own content (a status glyph, a badge,
// its mark) never wakes it.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { oncePerFrame, outsideRows } from './rail-top-fade'

let frames: Array<() => void>
beforeEach(() => {
  frames = []
  vi.stubGlobal('requestAnimationFrame', (cb: () => void) => frames.push(cb))
  vi.stubGlobal('cancelAnimationFrame', (id: number) => {
    frames[id - 1] = () => {}
  })
})
afterEach(() => {
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

function list(): { rows: HTMLElement; first: HTMLElement; heading: HTMLElement } {
  document.body.innerHTML = `
    <div data-scroll-edges><div data-scroll-edges-list>
      <div data-heading>Needs you</div>
      <div data-rows>
        <button data-agent-row><div data-agent-row-avatar></div><span data-slot="status"><svg></svg></span></button>
        <button data-agent-row><div data-agent-row-avatar></div></button>
      </div>
    </div></div>`
  return { rows: document.querySelector('[data-rows]')!, first: document.querySelector('[data-slot="status"]')!, heading: document.querySelector('[data-heading]')! }
}

/** Feed real mutations through an observer wired as PicturesRail wires it; count measurements. */
async function measuredAfter(change: (l: ReturnType<typeof list>) => void): Promise<number> {
  const l = list()
  let measured = 0
  const next = oncePerFrame(() => measured++)
  const mo = new MutationObserver((records) => outsideRows(records) && next.soon())
  mo.observe(document.body, { childList: true, subtree: true })
  change(l)
  await Promise.resolve()
  mo.disconnect()
  for (const f of frames.splice(0)) f()
  return measured
}

describe('the rail top fade: measured once a frame, never for a change inside a row', () => {
  it('guard: thirty status changes in a row measure nothing', async () => {
    expect(
      await measuredAfter(({ first }) => {
        for (let i = 0; i < 30; i++) first.replaceChildren(document.createElementNS('http://www.w3.org/2000/svg', i % 2 ? 'svg' : 'g'))
      }),
    ).toBe(0)
  })

  it('guard: a row added measures, once', async () => {
    expect(await measuredAfter(({ rows }) => rows.prepend(document.createElement('button')))).toBe(1)
  })

  it('guard: a heading above the rows changing still counts (it can move the first picture)', async () => {
    expect(await measuredAfter(({ heading }) => heading.replaceChildren(document.createElement('span')))).toBe(1)
  })

  it('guard: many asks in one frame run it once; a cancelled frame never runs', () => {
    let runs = 0
    const next = oncePerFrame(() => runs++)
    for (let i = 0; i < 10; i++) next.soon()
    expect(frames).toHaveLength(1)
    frames[0]()
    expect(runs).toBe(1)
    next.soon()
    next.cancel()
    frames[1]()
    expect(runs).toBe(1)
  })
})
