// @vitest-environment jsdom
// The agent's name is kept with the server it came from: after a server
// switch the same folder shows the fallback until the new server answers,
// never the previous server's name. A primary room follows the window's
// server from the store, even when nothing above it re-renders.
import { describe, expect, it, vi } from 'vitest'
import { act, renderHook } from '@testing-library/react'

const h = vi.hoisted(() => ({
  scope: { connectionKey: 'server-a', isPrimary: false },
  answers: {} as Record<string, Promise<string | null>>,
}))

vi.mock('@/lib/workspace-agent', () => ({
  agentDisplayName: vi.fn((scope: { connectionKey: string; isPrimary: boolean }) =>
    h.answers[scope.isPrimary ? `window:${window.__hostKey ?? 'local'}` : scope.connectionKey] ?? new Promise(() => {})),
}))
vi.mock('@/stores/session-events', () => ({ onAgentIdentityChanged: () => () => {} }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => undefined) }))
vi.mock('@/stores/connect-host', async () => {
  const { create } = await import('zustand')
  const useConnectHostStore = create<{ activeHost: string }>(() => ({ activeHost: 'local' }))
  return { useConnectHostStore, activeHostKey: (a: string) => a }
})

declare global {
  interface Window {
    __hostKey?: string
  }
}

import { useConnectHostStore } from '@/stores/connect-host'
import { useAgentDisplayName } from './useAgentDisplayName'

describe('useAgentDisplayName across a server switch', () => {
  it("a pinned room never shows the previous server's name for the same folder", async () => {
    h.scope = { connectionKey: 'server-a', isPrimary: false }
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

  it('a primary room drops the old name on a switch with no re-render from above', async () => {
    h.scope = { connectionKey: 'unused', isPrimary: true }
    window.__hostKey = 'local'
    h.answers['window:local'] = Promise.resolve('Agent here')
    h.answers['window:host:b'] = new Promise(() => {})
    const { result } = renderHook(() => useAgentDisplayName({ scope: h.scope as never, localCommands: false }, '/w/same') ?? 'Fallback')
    await act(async () => { await h.answers['window:local'] })
    expect(result.current).toBe('Agent here')

    // The window switches server; nothing calls rerender().
    window.__hostKey = 'host:b'
    act(() => { (useConnectHostStore as unknown as { setState: (s: { activeHost: string }) => void }).setState({ activeHost: 'host:b' }) })
    expect(result.current).toBe('Fallback')
  })
})
