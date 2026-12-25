// A picture taken ahead of a drag is used once, only while fresh and of the
// page's size; every picture not handed out is released.
import { describe, expect, it, vi } from 'vitest'
import { STILL_FRESH_MS, StillCache } from './stillCache'
import type { FrozenFrame } from './browserFreeze'

const U = 'https://example.com/a'

function setup(): { cache: StillCache; taken: () => number; released: string[]; clock: { t: number } } {
  const released: string[] = []
  const clock = { t: 1000 }
  let n = 0
  const cache = new StillCache(
    async (): Promise<FrozenFrame> => {
      const name = `p${++n}`
      return { url: `blob:${name}`, width: 600, height: 400, release: () => released.push(name) }
    },
    () => clock.t,
  )
  return { cache, taken: () => n, released, clock }
}

describe('StillCache', () => {
  it('a fresh picture taken ahead is handed to the next freeze, once', async () => {
    const h = setup()
    h.cache.prefetch(U)
    h.cache.prefetch(U)
    expect(h.taken()).toBe(1)
    const f = await h.cache.snapshot({ width: 600, height: 400 }, U)
    expect(f?.url).toBe('blob:p1')
    expect(h.taken()).toBe(1)
    const g = await h.cache.snapshot({ width: 600, height: 400 }, U)
    expect(g?.url).toBe('blob:p2')
    expect(h.released).toEqual([])
  })

  it('too old: released, and a new picture is taken', async () => {
    const h = setup()
    h.cache.prefetch(U)
    h.clock.t += STILL_FRESH_MS
    const f = await h.cache.snapshot({ width: 600, height: 400 }, U)
    expect(f?.url).toBe('blob:p2')
    await Promise.resolve()
    expect(h.released).toEqual(['p1'])
  })

  it('another size (the window was resized): released, and a new picture is taken', async () => {
    const h = setup()
    h.cache.prefetch(U)
    const f = await h.cache.snapshot({ width: 800, height: 400 }, U)
    expect(f?.url).toBe('blob:p2')
    expect(h.released).toEqual(['p1'])
  })

  it('drop releases the held picture', async () => {
    const h = setup()
    h.cache.prefetch(U)
    h.cache.drop()
    await Promise.resolve()
    await Promise.resolve()
    expect(h.released).toEqual(['p1'])
  })

  it('another address (the page navigated): released, and a new picture is taken', async () => {
    const h = setup()
    h.cache.prefetch(U)
    const f = await h.cache.snapshot({ width: 600, height: 400 }, 'https://example.com/b')
    expect(f?.url).toBe('blob:p2')
    await Promise.resolve()
    expect(h.released).toEqual(['p1'])
    // A prefetch for a new address replaces the held one at once.
    h.cache.prefetch(U)
    h.cache.prefetch('https://example.com/b')
    expect(h.taken()).toBe(4)
  })

  it('guard: a picture nobody takes is let go once it is too old to be used', async () => {
    vi.useFakeTimers()
    try {
      const h = setup()
      const settle = async (): Promise<void> => {
        for (let i = 0; i < 6; i++) await Promise.resolve()
      }
      h.cache.prefetch(U)
      await settle()
      vi.advanceTimersByTime(STILL_FRESH_MS - 1)
      await settle()
      expect(h.released).toEqual([])
      vi.advanceTimersByTime(1)
      await settle()
      expect(h.released).toEqual(['p1'])
      // Taken in time: handed out, never let go behind the taker's back.
      h.cache.prefetch(U)
      const f = await h.cache.snapshot({ width: 600, height: 400 }, U)
      expect(f?.url).toBe('blob:p2')
      vi.advanceTimersByTime(STILL_FRESH_MS * 2)
      await settle()
      expect(h.released).toEqual(['p1'])
    } finally {
      vi.useRealTimers()
    }
  })
})
