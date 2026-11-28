import { describe, expect, it } from 'vitest'
import { dismissMidTaskConfirm, paneMidTask } from './pane-dismiss'

type R = Parameters<typeof paneMidTask>[0] extends Iterable<infer X> ? X : never
const row = (over: Partial<R>): R => ({ projectId: 'p-1', display: 'working', evidenceSource: 'protocol', lead: { state: 'working' }, ...over })

describe('paneMidTask (S5b dismiss confirm)', () => {
  it('asks only for an agent pane of this workspace that is mid-task', () => {
    expect(paneMidTask([row({})], 'p-1')).toBe(true)
    expect(paneMidTask([row({ display: 'waiting', lead: { state: 'working' } })], 'p-1')).toBe(true)
    expect(paneMidTask([row({ projectId: 'p-2' })], 'p-1')).toBe(false)
    expect(paneMidTask([row({ display: 'idle', lead: { state: 'idle' } })], 'p-1')).toBe(false)
    expect(paneMidTask([row({ evidenceSource: 'hook' })], 'p-1')).toBe(false)
    expect(paneMidTask([], 'p-1')).toBe(false)
  })

  it('words the confirm with keeping it working the default', () => {
    const c = dismissMidTaskConfirm('Sales')
    expect(c.title).toBe('Stop Sales and close?')
    expect(c.message).toBe('It’s in the middle of a turn. Closing stops that turn and ends this session.')
    expect([c.confirmLabel, c.cancelLabel, c.destructive, c.safeDefault]).toEqual(['Stop and close', 'Keep working', true, true])
  })
})
