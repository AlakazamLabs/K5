// A room's closed signal: once, at the start of the dispose; a late
// listener runs at once; a listener that throws stops nothing.

import { describe, expect, it, vi } from 'vitest'
import { createRoomDisposal } from './tabs-room-disposed'

describe('createRoomDisposal', () => {
  it('guard: runs each listener once when the dispose begins, and says closed from then on', () => {
    const d = createRoomDisposal()
    const seen: string[] = []
    d.onDisposed(() => seen.push(`a:${d.isDisposed()}`))
    d.onDisposed(() => seen.push('b'))
    expect(d.isDisposed()).toBe(false)
    expect(d.begin()).toBe(true)
    expect(seen).toEqual(['a:true', 'b'])
    expect(d.begin()).toBe(false)
    expect(seen).toEqual(['a:true', 'b'])
  })

  it('guard: a listener added after the room closed runs at once', () => {
    const d = createRoomDisposal()
    d.begin()
    const late = vi.fn()
    d.onDisposed(late)
    expect(late).toHaveBeenCalledTimes(1)
  })

  it('guard: a stopped listener never runs', () => {
    const d = createRoomDisposal()
    const fn = vi.fn()
    const stop = d.onDisposed(fn)
    stop()
    d.begin()
    expect(fn).not.toHaveBeenCalled()
  })

  it('guard: a listener that throws stops neither the dispose nor the others', () => {
    const err = vi.spyOn(console, 'error').mockImplementation(() => {})
    const d = createRoomDisposal()
    const after = vi.fn()
    d.onDisposed(() => {
      throw new Error('boom')
    })
    d.onDisposed(after)
    expect(d.begin()).toBe(true)
    expect(after).toHaveBeenCalledTimes(1)
    expect(d.isDisposed()).toBe(true)
    expect(err).toHaveBeenCalled()
    err.mockRestore()
  })
})
