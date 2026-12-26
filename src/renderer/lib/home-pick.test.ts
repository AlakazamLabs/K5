// A pick in Home, as what goes on a pick hears it: said by the opening, and
// what Home has open as one string (a change of any part is a change).

import { describe, expect, it, vi } from 'vitest'
import { announceHomePick, homeOpenTargetKey, onHomePick } from './home-pick'

describe('a pick in Home', () => {
  it('guard: every listener hears each pick until it lets go', () => {
    const a = vi.fn()
    const b = vi.fn()
    const offA = onHomePick(a)
    const offB = onHomePick(b)
    announceHomePick()
    offA()
    announceHomePick()
    offB()
    announceHomePick()
    expect(a).toHaveBeenCalledTimes(1)
    expect(b).toHaveBeenCalledTimes(2)
  })

  it('guard: what Home has open: each part changes the key; a Grok Bot\'s id in any case is one', () => {
    const base = { activeWorkspaceId: 'w1', shown: null, chat: null, grok: null }
    const key = homeOpenTargetKey(base)
    expect(homeOpenTargetKey({ ...base })).toBe(key)
    for (const change of [{ activeWorkspaceId: 'w2' }, { shown: 'bee::b.k2.dev' }, { chat: 'k2:connect:maya::b.k2.dev' }, { grok: { hostKey: 'local', agentId: 'helper' } }]) {
      expect(homeOpenTargetKey({ ...base, ...change }), JSON.stringify(change)).not.toBe(key)
    }
    expect(homeOpenTargetKey({ ...base, grok: { hostKey: 'local', agentId: 'Helper' } })).toBe(homeOpenTargetKey({ ...base, grok: { hostKey: 'local', agentId: 'helper' } }))
  })
})
