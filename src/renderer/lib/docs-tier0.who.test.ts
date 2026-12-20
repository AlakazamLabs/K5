// `docs/who` roster entries keep what the held-docs list needs: whether the
// person is held in the doc (an agent's `doc open`), their role, and when
// they joined.
import { describe, expect, it } from 'vitest'
import { parseTier0Who } from './docs-tier0'

const entry = (extra: Record<string, unknown>) => ({ pid: 'p-quill', name: 'Quill', colour: '#7c3aed', kind: 'agent', region: null, away: false, ...extra })

describe('parseTier0Who', () => {
  it('guard: keeps held, role and openedAt', () => {
    const [held, plain] = parseTier0Who({
      roster: [entry({ held: true, role: 'viewer', openedAt: 1_765_000_000_000, lastEditMs: null }), entry({ pid: 'p-ana', name: 'Ana', kind: 'person', held: false, role: 'editor' })],
    })
    expect(held).toMatchObject({ pid: 'p-quill', held: true, role: 'viewer', openedAt: 1_765_000_000_000 })
    expect(plain).toMatchObject({ pid: 'p-ana', held: false, role: 'editor', openedAt: null })
  })
})
