// Desktop mode's shared-layout rules (the daemon applies the same): ops
// clamp, a bad op is dropped whole, only `place` makes a window, there is no
// stacking anywhere in the state, and the caps hold.

import { describe, expect, it } from 'vitest'
import { applyDesktopOp, applyDesktopOps, cleanDesktopRect, isDesktopWindowId } from './apply-ops'
import { DESKTOP_LIMITS, emptyDesktopState, type DesktopOp, type DesktopState } from './types'

const placed = (): DesktopState => applyDesktopOps(emptyDesktopState(), [{ op: 'place', id: 'tab-1', r: [0.1, 0.1, 0.5, 0.5] }])

describe('desktop ops', () => {
  it('guard: place makes a window; move, slot and min never do', () => {
    const s0 = emptyDesktopState()
    for (const op of [
      { op: 'move', id: 'tab-9', r: [0, 0, 0.5, 0.5] },
      { op: 'slot', id: 'tab-9', slot: 'l' },
      { op: 'min', id: 'tab-9', on: true },
      { op: 'forget', id: 'tab-9' },
    ] as DesktopOp[]) {
      expect(applyDesktopOp(s0, op)).toBe(s0)
    }
    expect(placed().windows['tab-1']).toEqual({ r: [0.1, 0.1, 0.5, 0.5] })
  })

  it('guard: rects clamp into the work area and refuse non-finite or empty sizes', () => {
    expect(cleanDesktopRect([-1, 2, 3, 0.01])).toEqual([0, 1 - DESKTOP_LIMITS.minFraction, 1, DESKTOP_LIMITS.minFraction])
    for (const bad of [[0, 0, 0, 0.5], [0, 0, 0.5, -1], [Number.NaN, 0, 0.5, 0.5], [0, Infinity, 0.5, 0.5], [0, 0, 0.5], 'x', null]) {
      expect(cleanDesktopRect(bad)).toBeNull()
    }
    const s = placed()
    expect(applyDesktopOp(s, { op: 'move', id: 'tab-1', r: [0, 0, Number.NaN, 1] })).toBe(s)
  })

  it('guard: a rect has no -0 and its top-left stays inside the area (as the daemon)', () => {
    const r = cleanDesktopRect([-0, -0, 0.5, 0.5])
    expect(r).not.toBeNull()
    for (const v of r!) expect(Object.is(v, -0)).toBe(false)
    expect(cleanDesktopRect([0.9, 0.9, 0.5, 0.5])).toEqual([0.5, 0.5, 0.5, 0.5])
    expect(cleanDesktopRect([1, 1, 0.3, 0.3])).toEqual([1 - 0.3, 1 - 0.3, 0.3, 0.3])
    expect(cleanDesktopRect([0.2, 0.3, 0.5, 0.5])).toEqual([0.2, 0.3, 0.5, 0.5])
  })

  it('guard: place on a window keeps its snap and minimise (as the daemon)', () => {
    const s = applyDesktopOps(placed(), [
      { op: 'slot', id: 'tab-1', slot: 'l' },
      { op: 'min', id: 'tab-1', on: true },
      { op: 'place', id: 'tab-1', r: [0.2, 0.2, 0.4, 0.4] },
    ])
    expect(s.windows['tab-1']).toEqual({ r: [0.2, 0.2, 0.4, 0.4], slot: 'l', min: true })
  })

  it('guard: snap keeps the free rect; unsnap and move clear the slot; unknown slots are dropped', () => {
    let s = applyDesktopOp(placed(), { op: 'slot', id: 'tab-1', slot: 'l' })
    expect(s.windows['tab-1']).toEqual({ r: [0.1, 0.1, 0.5, 0.5], slot: 'l' })
    expect(applyDesktopOp(s, { op: 'slot', id: 'tab-1', slot: 'middle' as never })).toBe(s)
    expect(applyDesktopOp(s, { op: 'slot', id: 'tab-1', slot: null }).windows['tab-1']).toEqual({ r: [0.1, 0.1, 0.5, 0.5] })
    s = applyDesktopOp(s, { op: 'move', id: 'tab-1', r: [0.2, 0.2, 0.4, 0.4] })
    expect(s.windows['tab-1']).toEqual({ r: [0.2, 0.2, 0.4, 0.4] })
  })

  it('minimise, restore, forget and the pin', () => {
    let s = applyDesktopOp(placed(), { op: 'min', id: 'tab-1', on: true })
    expect(s.windows['tab-1'].min).toBe(true)
    s = applyDesktopOp(s, { op: 'min', id: 'tab-1', on: false })
    expect('min' in s.windows['tab-1']).toBe(false)
    s = applyDesktopOp(s, { op: 'pin', on: true })
    expect(s.dockPinned).toBe(true)
    expect(applyDesktopOp(s, { op: 'pin', on: true })).toBe(s)
    s = applyDesktopOp(s, { op: 'forget', id: 'tab-1' })
    expect(s.windows).toEqual({})
  })

  it('guard: the state holds no stacking: no z, no raise op', () => {
    const s = applyDesktopOps(placed(), [
      { op: 'place', id: 'tab-2', r: [0.3, 0.3, 0.4, 0.4] },
      { op: 'raise', id: 'tab-1' } as unknown as DesktopOp,
    ])
    expect(JSON.stringify(s)).not.toMatch(/"z"/)
    expect(Object.keys(s.windows)).toEqual(['tab-1', 'tab-2'])
    expect(s.windows['tab-1']).toEqual({ r: [0.1, 0.1, 0.5, 0.5] })
  })

  it('guard: ids are non-empty, short and free of control characters', () => {
    expect(isDesktopWindowId('tab-1')).toBe(true)
    expect(isDesktopWindowId('app:files')).toBe(true)
    for (const bad of ['', 'a\nb', 'x'.repeat(DESKTOP_LIMITS.idBytes + 1), 'é'.repeat(65), 7]) {
      expect(isDesktopWindowId(bad)).toBe(false)
    }
    const s0 = emptyDesktopState()
    expect(applyDesktopOp(s0, { op: 'place', id: 'a\u0000', r: [0, 0, 0.5, 0.5] })).toBe(s0)
  })

  it('guard: the window and op caps hold', () => {
    const ops: DesktopOp[] = Array.from({ length: DESKTOP_LIMITS.windows + 5 }, (_, i) => ({ op: 'place', id: `t${i}`, r: [0, 0, 0.5, 0.5] }))
    let s = emptyDesktopState()
    for (let i = 0; i < ops.length; i += DESKTOP_LIMITS.ops) s = applyDesktopOps(s, ops.slice(i, i + DESKTOP_LIMITS.ops))
    expect(Object.keys(s.windows)).toHaveLength(DESKTOP_LIMITS.windows)
    const many: DesktopOp[] = Array.from({ length: DESKTOP_LIMITS.ops + 1 }, (_, i) => ({ op: 'place', id: `u${i}`, r: [0, 0, 0.5, 0.5] }))
    expect(Object.keys(applyDesktopOps(emptyDesktopState(), many).windows)).toHaveLength(DESKTOP_LIMITS.ops)
  })

  it('guard: prototype names are never windows (no own entry, no reserved id)', () => {
    const s0 = emptyDesktopState()
    for (const id of ['toString', 'hasOwnProperty', 'valueOf']) {
      expect(applyDesktopOp(s0, { op: 'move', id, r: [0, 0, 0.5, 0.5] })).toBe(s0)
      expect(applyDesktopOp(s0, { op: 'slot', id, slot: 'l' })).toBe(s0)
      expect(applyDesktopOp(s0, { op: 'min', id, on: true })).toBe(s0)
    }
    for (const id of ['__proto__', 'constructor', 'prototype']) {
      expect(isDesktopWindowId(id)).toBe(false)
      expect(applyDesktopOp(s0, { op: 'place', id, r: [0, 0, 0.5, 0.5] })).toBe(s0)
    }
    const s1 = applyDesktopOp(s0, { op: 'place', id: 'toString', r: [0, 0, 0.5, 0.5] })
    expect(Object.keys(s1.windows)).toEqual(['toString'])
  })
})
