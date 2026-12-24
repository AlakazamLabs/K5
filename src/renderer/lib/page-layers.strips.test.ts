// @vitest-environment jsdom
// The resize grips' strips (GapEdge): where the sidebar's or a drawer's edge
// reaches over a Browser page, that part goes into the minus of every page it
// crosses (never a claim, which would hold the page still), so on macOS a
// press there reaches K2. Gone once the grip is.
import { afterEach, describe, expect, it } from 'vitest'
import { buildPageLayers, PageLayersSync, pageLayersSync, pageStrips, setPageStrip, stripOver, type PageEntry, type PageLayers } from './page-layers'

const VIEW: [number, number] = [1200, 800]

function page(windowId: string, order: number, x: number, width = 400): PageEntry {
  return { windowId, order, rect: { x, y: 40, width, height: 760 }, mode: 'live', element: null }
}

afterEach(() => {
  for (const id of ['a', 'b']) setPageStrip(id, null)
})

describe('stripOver', () => {
  it('the part over the page, or null', () => {
    expect(stripOver({ x: 236, y: 0, width: 16, height: 800 }, { x: 248, y: 40, width: 400, height: 760 })).toEqual({ x: 248, y: 40, width: 4, height: 760 })
    expect(stripOver({ x: 100, y: 0, width: 16, height: 800 }, { x: 248, y: 40, width: 400, height: 760 })).toBeNull()
  })
})

describe('guard: a grip over pages is in the minus of each page it crosses', () => {
  it('every page under it, clipped to the page; none for a page clear of it; no claim', () => {
    const set = buildPageLayers({
      parentWindow: 'main',
      epoch: 'e1',
      generation: 1,
      dpr: 1,
      viewport: VIEW,
      // Two Desktop windows under the edge (one above the other), one far away.
      pages: [
        { ...page('top', 1, 244), rect: { x: 244, y: 0, width: 300, height: 300 } },
        { ...page('low', 2, 250), rect: { x: 250, y: 400, width: 300, height: 300 } },
        page('far', 3, 800),
      ],
      claims: [],
      strips: [{ x: 236, y: 0, width: 16, height: 800 }],
    })
    const minus = Object.fromEntries(set.layers.map((l) => [l.windowId, l.minus]))
    expect(minus.top).toEqual([{ x: 244, y: 0, width: 8, height: 300 }])
    expect(minus.low).toEqual([{ x: 250, y: 400, width: 2, height: 300 }])
    expect(minus.far).toEqual([])
    expect(set.claims).toEqual([])
  })

  it('in window px under the app zoom, like the rest of the set', () => {
    const set = buildPageLayers({
      parentWindow: 'main',
      epoch: 'e1',
      generation: 1,
      dpr: 2,
      zoom: 1.25,
      viewport: VIEW,
      pages: [{ ...page('p', 1, 0), rect: { x: 250, y: 50, width: 500, height: 500 } }],
      claims: [],
      strips: [{ x: 245, y: 0, width: 20, height: 1000 }],
    })
    // Measured px = window px: the strip's part over the page stays where it is.
    expect(set.layers[0].minus).toEqual([{ x: 250, y: 50, width: 15, height: 500 }])
  })

  it('the window sends a new set when a strip comes, moves or goes', async () => {
    const sent: PageLayers[] = []
    const frames: Array<() => void> = []
    const sync = new PageLayersSync({
      send: async (l) => {
        sent.push(l)
      },
      active: () => true,
      viewport: () => VIEW,
      zoom: () => 1,
      measuredScale: () => 1,
      dpr: () => 1,
      raf: (fn) => frames.push(fn),
      microtask: (fn) => fn(),
    })
    sync.register({ windowId: 'w', element: () => null, measure: () => ({ x: 248, y: 0, width: 400, height: 800 }), mode: () => 'live' })
    const run = async (): Promise<void> => {
      while (frames.length) frames.shift()!()
      await Promise.resolve()
    }
    await run()
    expect(sent.at(-1)!.layers[0].minus).toEqual([])
    setPageStrip('a', { x: 236, y: 0, width: 16, height: 800 })
    expect(pageStrips()).toEqual([{ x: 236, y: 0, width: 16, height: 800 }])
    await run()
    // The window's own aggregator is told; this one builds the same set now.
    expect(sync.build().layers[0].minus).toEqual([{ x: 248, y: 0, width: 4, height: 800 }])
    setPageStrip('a', null)
    expect(pageStrips()).toEqual([])
    expect(sync.build().layers[0].minus).toEqual([])
  })

  it("setPageStrip makes the window's own aggregator send a new set with the strip", async () => {
    // A frame the earlier tests queued on the module's own clock lands first.
    await new Promise((r) => setTimeout(r, 50))
    const sent: PageLayers[] = []
    const frames: Array<() => void> = []
    pageLayersSync.configure({
      send: async (l) => {
        sent.push(l)
      },
      active: () => true,
      viewport: () => VIEW,
      zoom: () => 1,
      measuredScale: () => 1,
      dpr: () => 1,
      raf: (fn) => frames.push(fn),
      microtask: (fn) => fn(),
    })
    const run = async (): Promise<void> => {
      while (frames.length) frames.shift()!()
      await Promise.resolve()
    }
    const off = pageLayersSync.register({ windowId: 'w2', element: () => null, measure: () => ({ x: 248, y: 0, width: 400, height: 800 }), mode: () => 'live' })
    try {
      await run()
      const before = sent.length
      setPageStrip('b', { x: 236, y: 0, width: 16, height: 800 })
      await run()
      expect(sent.length).toBe(before + 1)
      expect(sent.at(-1)!.layers[0].minus).toEqual([{ x: 248, y: 0, width: 4, height: 800 }])
      setPageStrip('b', null)
      await run()
      expect(sent.length).toBe(before + 2)
      expect(sent.at(-1)!.layers[0].minus).toEqual([])
    } finally {
      off()
      pageLayersSync.configure({ active: () => false })
    }
  })
})
