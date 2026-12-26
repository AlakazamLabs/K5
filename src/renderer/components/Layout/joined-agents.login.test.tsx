// @vitest-environment jsdom
//
// Who has joined "Needs you" belongs to one login (joined-agents.ts): when it
// ends nothing of it is left for the next one on the same server, whether the
// agent only lingered, was held by a sidebar in use, or was the open one. A
// token refreshed for the same person is the same login, and the ordinary
// linger stays.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
const { wanted } = vi.hoisted(() => ({ wanted: { ids: [] as string[] } }))
vi.mock('./edge-peek-needs-you', async () => {
  const { useConnectHostStore } = await import('@/stores/connect-host')
  const { connectedLoginHeld } = await import('@/lib/connected-login')
  const { create } = await import('zustand')
  const store = create(() => ({ ids: '' }))
  return {
    useIdsNeedingYou: (): string => {
      const ids = store((s) => s.ids)
      return useConnectHostStore(connectedLoginHeld) ? ids : ''
    },
    ask: (ids: string[]): void => store.setState({ ids: ids.join('\n') }),
  }
})
vi.mock('@/components/Sidebar/ActiveBar', () => ({ useActiveBarFold: () => false, useActiveBarItems: () => wanted.ids }))

import * as edge from './edge-peek-needs-you'
import { useJoinedAgents, type JoinedNow } from './joined-agents'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { useProjectsStore } from '@/stores/projects'
import { useFocusGroupsStore } from '@/stores/focus-groups'

const ask = (...ids: string[]): void => (edge as unknown as { ask: (ids: string[]) => void }).ask(ids)
const box = (username: string, token: string): ConnectHost => ({ id: 'b', label: 'Box B', hostname: 'b.example.k2.dev', port: 443, secure: true, username, token, remember: false, lastConnectedAt: null }) as ConnectHost
const login = (username: string, token: string): void => act(() => useConnectHostStore.setState({ activeHost: box(username, token), hosts: [box(username, token)] } as never))
const agents = (ids: string[]): void =>
  act(() => useProjectsStore.setState({ projects: ids.map((id, i) => ({ id, name: id, path: `/w/${id}`, tabOrder: i, pinned: 0, focusGroupId: 'other', workspaces: [] })) } as never))

let now: JoinedNow
const seen: string[][] = []
function Form({ busy = false }: { busy?: boolean }): null {
  now = useJoinedAgents({ on: true, busy, still: true, linger: 1000 })
  seen.push([...now.ids])
  return null
}
const wait = (ms: number): void => act(() => void vi.advanceTimersByTime(ms))

beforeEach(() => {
  vi.useFakeTimers()
  useFocusGroupsStore.setState({ focusGroupsEnabled: true, activeFocusGroupId: 'shown' } as never)
  useProjectsStore.setState({ activeProjectId: null } as never)
  login('alice', 'tok-1')
  agents(['docs', 'shop'])
  act(() => ask('docs'))
})
afterEach(() => {
  cleanup()
  vi.useRealTimers()
})

describe('who has joined ends with the login', () => {
  for (const [how, busy, open] of [
    ['it only lingers', false, null],
    ['the sidebar is in use', true, null],
    ['it is the open agent', false, 'docs'],
  ] as const)
    it(`guard: Alice's waiting agent, ${how}; her session ends, and Bob's list with that agent is there within 200 ms: never his`, () => {
      const view = render(<Form busy={busy} />)
      expect(now.ids).toEqual(['docs'])
      act(() => useProjectsStore.setState({ activeProjectId: open } as never))
      login('alice', '')
      expect(now).toMatchObject({ ids: [], leaving: [], asking: false, quiet: false })
      act(() => ask())
      agents([])
      wait(150)
      seen.length = 0
      login('bob', 'tok-2')
      agents(['docs', 'shop'])
      wait(50)
      // Another form of the sidebar takes over: nothing is handed on either.
      view.rerender(<Form key="slid out" busy={busy} />)
      wait(3000)
      expect(seen.flat()).toEqual([])
      // His own answer counts.
      act(() => ask('shop'))
      view.rerender(<Form key="kept open" />)
      expect(now.ids).toEqual(['shop'])
    })

  it('guard: straight from one name to another, with no moment in between: the same', () => {
    render(<Form busy />)
    act(() => {
      ask()
      useConnectHostStore.setState({ activeHost: box('bob', 'tok-2'), hosts: [box('bob', 'tok-2')] } as never)
    })
    expect(now.ids).toEqual([])
  })

  it('guard: the ordinary linger stays: one agent, answered elsewhere, is there for its second, then goes', () => {
    render(<Form />)
    act(() => ask())
    wait(900)
    expect(now).toMatchObject({ ids: ['docs'], asking: true })
    wait(200)
    expect(now.ids).toEqual([])
  })

  it('guard: a token refreshed for the same person is the same login: the open agent keeps its row', () => {
    render(<Form />)
    act(() => useProjectsStore.setState({ activeProjectId: 'docs' } as never))
    act(() => ask())
    wait(3000)
    login('alice', 'tok-9')
    wait(3000)
    expect(now.ids).toEqual(['docs'])
  })
})
