// @vitest-environment jsdom
// A conversation this window keeps belongs to the login it was read under:
// the next login on the same server never sees it.
import { afterAll, afterEach, beforeAll, beforeEach, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))

type Held = { connectHost(): { username?: string } | null }
const env = vi.hoisted(() => ({ answers: true }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: async (scope: Held, route: string): Promise<unknown> => {
    const who = scope.connectHost()?.username
    if (!env.answers) return new Promise(() => {})
    switch (route) {
      case 'home-chat/status':
        return { ok: true, on: true, reason: null, flags: {} }
      case 'home-chat/summary':
        return { ok: true, chat: 'live', convs: [] }
      case 'home-chat/people':
        return { ok: true, me: { ext: `k2:connect:${who}`, memberId: '1' }, people: [] }
      case 'home-chat/channels/members':
        return { ok: true, conv: '600', slug: 'c-0123456789', state: 'active', name: 'design', open: true, creator: 'k2:connect:a', people: [], agents: [] }
      case 'home-chat/messages':
        return {
          ok: true,
          conv: '600',
          page: { items: [{ id: '1', channel_id: '600', author_id: '100', body: `for ${who}`, seq: 1, created_at: '2026-11-14T10:00:00Z', reactions: [] }], has_more: false },
        }
      default:
        throw new Error(`unexpected GET ${route}`)
    }
  },
  daemonCliPost: async () => ({ ok: true }),
  withHostCliSlot: async <T,>(_s: unknown, fn: () => Promise<T>): Promise<T> => fn(),
}))
vi.mock('@/lib/home-chat/events-socket', async (orig) => ({
  ...(await orig<typeof import('@/lib/home-chat/events-socket')>()),
  subscribeHomeChatEvents: () => () => undefined,
}))

import { Profiler } from 'react'
import { act, cleanup, render, screen } from '@testing-library/react'
import HomeChatView from './HomeChatView'
import { resetHomeChatForTests } from '@/stores/home-chat'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { cachedHomeChat, homeChatsOf, resetHomeChatViewCacheForTests } from '@/lib/home-chat/chat'
import type { HomeChatTarget } from '@/lib/home-chat/address'
import { installChatLayout, stubChatFrames, uninstallChatLayout } from '@/test-utils/chat-layout'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const CHANNEL: HomeChatTarget = { kind: 'channel', hostKey: 'studio.example', conv: '600', address: '600::studio.example' }
const HOST: ConnectHost = { id: 'one', label: 'Studio', hostname: 'studio.example', port: 443, secure: true, token: '', remember: false, lastConnectedAt: null }
function signIn(username: string): void {
  const host = { ...HOST, username, token: `${username}-1` }
  useConnectHostStore.setState({ activeHost: host, hosts: [host] })
}

beforeAll(() => installChatLayout({ view: 900, rowPx: () => 30 }))
afterAll(uninstallChatLayout)
beforeEach(() => {
  env.answers = true
  resetHomeChatForTests()
  resetHomeChatViewCacheForTests()
  stubChatFrames()
  signIn('a')
})
afterEach(() => {
  cleanup()
  resetHomeChatForTests()
  vi.unstubAllGlobals()
  useConnectHostStore.setState({ activeHost: 'local', hosts: [] })
})

it('another login signs in while it is open: gone at once, not one frame more, before the server answers', async () => {
  const frames: string[] = []
  render(
    <Profiler id="chat" onRender={() => frames.push(document.body.textContent ?? '')}>
      <HomeChatView target={CHANNEL} />
    </Profiler>,
  )
  await screen.findByText('for a')
  env.answers = false
  frames.length = 0
  act(() => signIn('b'))
  expect(frames.length).toBeGreaterThan(0)
  expect(frames.filter((f) => f.includes('for a'))).toEqual([])
  expect(screen.queryByText('for a')).toBeNull()
})

it('opened again by the next login: nothing kept; by the first: its own', async () => {
  const view = render(<HomeChatView target={CHANNEL} />)
  await screen.findByText('for a')
  view.unmount()
  env.answers = false
  signIn('b')
  const next = render(<HomeChatView target={CHANNEL} />)
  expect(screen.queryByText('for a')).toBeNull()
  next.unmount()
  signIn('a')
  render(<HomeChatView target={CHANNEL} />)
  expect(screen.queryByText('for a')).not.toBeNull()
})

it('signing out forgets it', async () => {
  const view = render(<HomeChatView target={CHANNEL} />)
  await screen.findByText('for a')
  view.unmount()
  expect(cachedHomeChat(homeChatsOf('studio.example', 'as:a'), '600')).toHaveLength(1)
  act(() => useConnectHostStore.getState().dropSessionInMemory('one'))
  expect(cachedHomeChat(homeChatsOf('studio.example', 'as:a'), '600')).toBeNull()
})
