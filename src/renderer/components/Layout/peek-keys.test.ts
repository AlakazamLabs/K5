// The sidebar's keys over a live Browser page (peek-keys.ts): taken once per
// opening, asked again after it closes, or when the take failed.

import { describe, expect, it, vi } from 'vitest'
import { PeekKeys } from './peek-keys'

const flush = (): Promise<void> => new Promise((r) => setTimeout(r, 0))

describe('PeekKeys', () => {
  it('guard: the first use takes the window keys; more uses in the same opening ask nothing more', async () => {
    const take = vi.fn(async () => true)
    const keys = new PeekKeys(take)
    keys.used()
    keys.used()
    await flush()
    keys.used()
    expect(take).toHaveBeenCalledTimes(1)
  })

  it('guard: after it closes, the next opening asks again', async () => {
    const take = vi.fn(async () => true)
    const keys = new PeekKeys(take)
    keys.used()
    await flush()
    keys.closed()
    keys.used()
    expect(take).toHaveBeenCalledTimes(2)
  })

  it('guard: refused or failed (no native window), the next use asks again', async () => {
    const take = vi.fn().mockResolvedValueOnce(false).mockRejectedValueOnce(new Error('no window')).mockResolvedValue(true)
    const keys = new PeekKeys(take)
    keys.used()
    await flush()
    keys.used()
    await flush()
    keys.used()
    await flush()
    keys.used()
    expect(take).toHaveBeenCalledTimes(3)
  })
})
