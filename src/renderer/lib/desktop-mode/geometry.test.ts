// Desktop mode geometry: slots, the smallest size, fractions both ways, a
// drag that keeps the title bar reachable, a resize that never shrinks past
// the smallest window, and a new window's spot beside the focused one,
// never on top of it.

import { readFileSync } from 'fs'
import { join } from 'path'
import { describe, expect, it } from 'vitest'
import { cascadePx, coveredBy, DESKTOP_CASCADE_PX, movedPx, overlaps, pxToRect, rectPx, resizedPx, slotPx, windowPx } from './geometry'
import { DESKTOP_MIN_WINDOW_PX } from './types'

const W = 1200
const H = 800

describe('desktop geometry', () => {
  it('slots split the area with a gap and fill it whole', () => {
    expect(slotPx('max', W, H)).toEqual({ x: 0, y: 0, w: W, h: H })
    const l = slotPx('l', W, H)
    const r = slotPx('r', W, H)
    expect(l.x + l.w < r.x).toBe(true)
    expect(r.x + r.w).toBe(W)
    const br = slotPx('br', W, H)
    expect([br.x + br.w, br.y + br.h]).toEqual([W, H])
    expect(windowPx({ r: [0, 0, 0.1, 0.1], slot: 'max' }, W, H)).toEqual({ x: 0, y: 0, w: W, h: H })
  })

  it('guard: a free rect keeps the smallest window size and stays inside', () => {
    const p = rectPx([0.95, 0.95, 0.05, 0.05], W, H)
    expect([p.w, p.h]).toEqual([DESKTOP_MIN_WINDOW_PX.w, DESKTOP_MIN_WINDOW_PX.h])
    expect(p.x + p.w).toBe(W)
    expect(p.y + p.h).toBe(H)
    expect(rectPx([0, 0, 1, 1], 200, 100)).toEqual({ x: 0, y: 0, w: 200, h: 100 })
  })

  it('pixels and fractions round-trip', () => {
    const p = { x: 120, y: 80, w: 600, h: 400 }
    expect(rectPx(pxToRect(p, W, H), W, H)).toEqual(p)
  })

  it('guard: a drag never loses the title bar', () => {
    const start = { x: 100, y: 100, w: 400, h: 300 }
    expect(movedPx(start, -5000, -5000, W, H).y).toBe(0)
    expect(movedPx(start, -5000, 0, W, H).x + start.w).toBeGreaterThanOrEqual(80)
    expect(movedPx(start, 5000, 5000, W, H).x).toBeLessThanOrEqual(W - 80)
  })

  it('guard: a resize stops at the smallest size and at the edges', () => {
    const start = { x: 100, y: 100, w: 400, h: 300 }
    const small = resizedPx(start, 'se', -1000, -1000, W, H)
    expect([small.w, small.h]).toEqual([DESKTOP_MIN_WINDOW_PX.w, DESKTOP_MIN_WINDOW_PX.h])
    const nw = resizedPx(start, 'nw', -1000, -1000, W, H)
    expect(nw).toEqual({ x: 0, y: 0, w: 500, h: 400 })
    const e = resizedPx(start, 'e', 5000, 0, W, H)
    expect(e.x + e.w).toBe(W)
  })

  it('guard: a new window lands beside the focused one, never on top of it', () => {
    const focused = { x: 100, y: 100, w: 500, h: 400 }
    expect(cascadePx(focused, W, H)).toEqual({ x: 100 + DESKTOP_CASCADE_PX, y: 100 + DESKTOP_CASCADE_PX, w: 500, h: 400 })
    const atEdge = { x: W - 500, y: H - 400, w: 500, h: 400 }
    const next = cascadePx(atEdge, W, H)
    expect([next.x, next.y]).not.toEqual([atEdge.x, atEdge.y])
    expect(next.x + next.w <= W && next.y + next.h <= H).toBe(true)
    const first = cascadePx(null, W, H)
    expect(first.w).toBeGreaterThanOrEqual(DESKTOP_MIN_WINDOW_PX.w)
  })

  it('covered: wholly inside one window above', () => {
    expect(coveredBy({ x: 10, y: 10, w: 50, h: 50 }, [{ x: 0, y: 0, w: 100, h: 100 }])).toBe(true)
    expect(coveredBy({ x: 10, y: 10, w: 150, h: 50 }, [{ x: 0, y: 0, w: 100, h: 100 }])).toBe(false)
  })

  it('overlap: any shared area; touching edges is not', () => {
    expect(overlaps({ x: 0, y: 0, w: 10, h: 10 }, { x: 9, y: 9, w: 5, h: 5 })).toBe(true)
    expect(overlaps({ x: 0, y: 0, w: 10, h: 10 }, { x: 10, y: 0, w: 5, h: 5 })).toBe(false)
  })

  it('guard: what is covered or overlapped is worked out from the layout\'s rects and the stacking only (no layout reads per window)', () => {
    // The helpers are pure: rects in, an answer out.
    const behind = { x: 10, y: 10, w: 50, h: 50 }
    const above = { x: 0, y: 0, w: 100, h: 100 }
    expect(coveredBy(behind, [above])).toBe(true)
    expect(overlaps(behind, above)).toBe(true)
    const code = (f: string): string => readFileSync(f, 'utf8').replace(/\/\*[\s\S]*?\*\//g, '').replace(/\/\/.*$/gm, '')
    expect(code(join(__dirname, 'geometry.ts'))).not.toMatch(/\bdocument\.|\bwindow\.|getBoundingClientRect|offset(Width|Height|Top|Left)|client(Width|Height)/)
    // The windows layer measures one thing, its own area; never each window's box.
    const layer = code(join(__dirname, '..', '..', 'components', 'DesktopMode', 'DesktopWindows.tsx'))
    expect(layer).not.toMatch(/getBoundingClientRect|offset(Width|Height|Top|Left)/)
    expect(layer.match(/client(Width|Height)/g)?.length).toBe(2)
  })

  it('guard: a drag on a narrow area never turns its range over (the window can still move)', () => {
    const small = { x: 10, y: 0, w: 40, h: 40 }
    expect(movedPx(small, 30, 0, 100, 100).x).toBe(40)
    expect(movedPx(small, -500, 0, 100, 100).x).toBe(0)
    expect(movedPx(small, 500, 0, 100, 100).x).toBe(60)
    // Wide areas: all but 80px may leave sideways.
    expect(movedPx({ x: 0, y: 0, w: 480, h: 300 }, -1000, 0, W, H).x).toBe(80 - 480)
    expect(movedPx({ x: 0, y: 0, w: 480, h: 300 }, 5000, 0, W, H).x).toBe(W - 80)
  })

  it('guard: an unknown slot draws the whole area, never nothing', () => {
    expect(slotPx('zz' as unknown as Parameters<typeof slotPx>[0], W, H)).toEqual({ x: 0, y: 0, w: W, h: H })
  })
})
