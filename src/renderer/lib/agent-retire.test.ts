import { describe, expect, it } from 'vitest'
import {
  errorWords,
  planSentences,
  refusalLine,
  retireAgentMenuItems,
  retiredAgents,
  workingAgents,
  type RetirePlan,
} from './agent-retire'

const info = (at: number) => ({ at, note: '', successor: '' })
const plan = (p: Partial<RetirePlan>): RetirePlan => ({
  sessions: [], legacyTerminals: [], heartbeats: [], jobs: [], computeGrants: [], appsServing: [], ...p,
})

describe('agent-retire', () => {
  it('keeps retired agents out of the working list, latest first in their own', () => {
    const rows = [{ id: 'a' }, { id: 'b', retired: info(1) }, { id: 'c', retired: info(2) }, { id: 'd', retired: null }]
    expect(workingAgents(rows).map((r) => r.id)).toEqual(['a', 'd'])
    expect(retiredAgents(rows).map((r) => r.id)).toEqual(['c', 'b'])
  })

  it('offers the menu row only on a server that has the state', () => {
    expect(retireAgentMenuItems(false, false)).toEqual([])
    expect(retireAgentMenuItems(true, false)).toEqual([{ id: 'retire-agent', label: 'Retire Agent…' }])
    expect(retireAgentMenuItems(true, true)).toEqual([{ id: 'retire-agent', label: 'Bring Back…' }])
  })

  it('says what stops in whole sentences, and nothing about what there is none of', () => {
    expect(planSentences(plan({}))).toEqual(['Turned off: its permissions. They stay off if you bring it back, until you turn them on.'])
    expect(
      planSentences(
        plan({
          sessions: [{}],
          legacyTerminals: [{}],
          heartbeats: [{ name: 'a', kind: 'heartbeat' }, { name: 'b', kind: 'reminder' }, { name: 'c', kind: 'reminder' }],
          jobs: [{ id: 'j', name: 'n' }],
          appsServing: ['crm'],
        }),
      ),
    ).toEqual([
      'Its 2 open sessions close now.',
      'Turned off: 1 heartbeat, 2 reminders, 1 job and its permissions. They stay off if you bring it back, until you turn them on.',
      'Its Apps keep running: crm. To give them to another agent, use Settings → Apps.',
    ])
    expect(planSentences(plan({ sessions: [{}] }))[0]).toBe('Its 1 open session closes now.')
  })

  it('names who still tries, and how often', () => {
    const at = new Date(2026, 11, 18, 12).getTime()
    expect(refusalLine({ sender: 'sales', path: 'msg', count: 3, lastAt: at })).toMatch(/^sales: 3 messages, last /)
    expect(refusalLine({ sender: 'owner', path: 'thread', count: 1, lastAt: at })).toMatch(/^owner: 1 Thread message, last /)
    expect(refusalLine({ sender: 'x', path: 'something-new', count: 2, lastAt: at })).toMatch(/^x: 2 tries, last /)
  })

  it("shows the daemon's own words for a refusal", () => {
    const e = Object.assign(new Error('403'), { body: { error: { code: 'owner_only', hint: 'only the server’s owner unretires an agent' } } })
    expect(errorWords(e)).toBe('only the server’s owner unretires an agent')
    expect(errorWords(new Error('offline'))).toBe('offline')
  })
})
