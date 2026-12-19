// @vitest-environment jsdom
// The workspace agent's display name, one source for the Thread header and
// the Sessions pane's primary row.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, renderHook, waitFor } from '@testing-library/react'

const names: Record<string, string> = { '/w/website': 'website', '/w/blog': 'Nova', '/w/blank': '' }
const agentDisplayName = vi.fn(async (_scope: unknown, path: string) => names[path] ?? '')
let identity: ((e: unknown) => void) | null = null

vi.mock('@/lib/workspace-agent', () => ({ agentDisplayName: (scope: unknown, path: string) => agentDisplayName(scope, path) }))
vi.mock('@/stores/session-events', () => ({
  onAgentIdentityChanged: (_scope: unknown, cb: (e: unknown) => void) => {
    identity = cb
    return () => {
      identity = null
    }
  },
}))
vi.mock('@/lib/agent-identity', () => ({
  agentIdentityMatchesPath: (e: { path: string }, path: string) => e.path === path,
  agentIdentityDisplayName: (e: { name: string }) => e.name,
}))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }))

import { useAgentDisplayName } from './useAgentDisplayName'

const room = { scope: { id: 'primary' } as never, localCommands: false }

afterEach(() => {
  cleanup()
  agentDisplayName.mockClear()
})

describe('useAgentDisplayName', () => {
  it('guard: no path asks nothing and knows no name', () => {
    const { result } = renderHook(() => useAgentDisplayName(room, null))
    expect(result.current).toBeNull()
    expect(agentDisplayName).not.toHaveBeenCalled()
  })

  it('guard: the server\'s name, never another workspace\'s, and an empty answer stays unknown', async () => {
    const { result, rerender } = renderHook(({ path }) => useAgentDisplayName(room, path), { initialProps: { path: '/w/website' as string | null } })
    await waitFor(() => expect(result.current).toBe('website'))
    rerender({ path: '/w/blog' })
    // Until the new answer lands, the old workspace's name never shows.
    expect(result.current).not.toBe('website')
    await waitFor(() => expect(result.current).toBe('Nova'))
    rerender({ path: '/w/blank' })
    await waitFor(() => expect(agentDisplayName).toHaveBeenLastCalledWith(expect.anything(), '/w/blank'))
    expect(result.current).toBeNull()
  })

  it('guard: the same path on another server never shows the first server\'s name', async () => {
    let answer: (n: string) => void = () => {}
    const { result, rerender } = renderHook(({ r }) => useAgentDisplayName(r, '/w/website'), { initialProps: { r: room } })
    await waitFor(() => expect(result.current).toBe('website'))
    // The other server's answer is still on its way.
    agentDisplayName.mockImplementationOnce(() => new Promise<string>((res) => { answer = res }))
    rerender({ r: { scope: { id: 'remote' } as never, localCommands: false } })
    expect(result.current).toBeNull()
    await act(async () => answer('Remote Bot'))
    expect(result.current).toBe('Remote Bot')
  })

  it('guard: a rename repaints it live', async () => {
    const { result } = renderHook(() => useAgentDisplayName(room, '/w/website'))
    await waitFor(() => expect(result.current).toBe('website'))
    act(() => identity?.({ path: '/w/website', name: 'Website Bot' }))
    expect(result.current).toBe('Website Bot')
    act(() => identity?.({ path: '/w/other', name: 'Other' }))
    expect(result.current).toBe('Website Bot')
  })
})
