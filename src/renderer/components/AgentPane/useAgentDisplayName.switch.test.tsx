// @vitest-environment jsdom
// The agent's name is kept with the server it came from: after a server
// switch (the primary scope is the same object, its connection key
// changes) the same folder shows the fallback until the new server answers,
// never the previous server's name.
import { describe, expect, it, vi } from 'vitest'
import { act, renderHook } from '@testing-library/react'

const h = vi.hoisted(() => ({
  scope: { connectionKey: 'server-a' },
  answers: {} as Record<string, Promise<string | null>>,
}))

vi.mock('@/lib/workspace-agent', () => ({
  agentDisplayName: vi.fn((scope: { connectionKey: string }) => h.answers[scope.connectionKey] ?? new Promise(() => {})),
}))
vi.mock('@/stores/session-events', () => ({ onAgentIdentityChanged: () => () => {} }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => undefined) }))

import { useAgentDisplayName } from './useAgentDisplayName'

describe('useAgentDisplayName across a server switch', () => {
  it("never shows the previous server's name for the same folder", async () => {
    h.answers['server-a'] = Promise.resolve('Agent on A')
    let answerB: (n: string) => void = () => {}
    h.answers['server-b'] = new Promise((resolve) => { answerB = resolve })
    const { result, rerender } = renderHook(() => useAgentDisplayName({ scope: h.scope as never, localCommands: false }, '/w/same') ?? 'Fallback')
    await act(async () => { await h.answers['server-a'] })
    expect(result.current).toBe('Agent on A')

    h.scope.connectionKey = 'server-b'
    rerender()
    expect(result.current).toBe('Fallback')

    await act(async () => {
      answerB('Agent on B')
      await h.answers['server-b']
    })
    expect(result.current).toBe('Agent on B')
  })
})
