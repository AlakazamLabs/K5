import { beforeEach, expect, it, vi } from 'vitest'
import type { ServerScope } from '@/kessel/server-scope'

const h = vi.hoisted(() => ({ rows: [] as unknown, added: (_: object) => {}, removed: (_: object) => {}, hello: () => {}, hostChanged: () => {}, reads: 0 }))
vi.mock('@/lib/daemon-cli', () => ({ daemonCliGet: async () => { h.reads++; return h.rows } }))
vi.mock('@/stores/connect-host', () => ({ onActiveHostChange: (f: () => void) => { h.hostChanged = f; return () => {} } }))
vi.mock('@/stores/session-events', () => ({
  onAppHello: (_: unknown, f: () => void) => { h.hello = f; return () => {} },
  onSessionAddedApp: (_: unknown, f: (e: object) => void) => { h.added = f; return () => {} },
  onSessionRemovedApp: (_: unknown, f: (e: object) => void) => { h.removed = f; return () => {} },
}))
import { followLiveChatSessions, liveChatSession, noteLiveChatSession } from './live-chat-sessions'

const scope = (isRemote: boolean, windowHost = true, hostKey = 'far'): ServerScope => ({ isRemote, hostKey, isWindowHost: () => windowHost }) as unknown as ServerScope
const turn = (): Promise<void> => new Promise((r) => setTimeout(r, 0))
beforeEach(() => { h.rows = []; h.reads = 0 })

it('what the server says it runs: its list on every connect, sessions that come and go', async () => {
  const far = scope(true)
  h.rows = [{ agentName: 'a', sessionId: 's1' }, null, { agentName: 'b' }]
  followLiveChatSessions(far)
  await turn()
  expect([liveChatSession(far, 'a'), liveChatSession(far, 'b')]).toEqual(['s1', undefined])
  h.added({ agent_name: 'b', session_id: 's2' })
  h.removed({ agent_name: 'a' })
  expect([liveChatSession(far, 'a'), liveChatSession(far, 'b')]).toEqual([undefined, 's2'])
  h.rows = [{ agentName: 'a', sessionId: 's3' }]
  h.hello()
  await turn()
  expect([liveChatSession(far, 'a'), liveChatSession(far, 'b')]).toEqual(['s3', undefined])
  h.hostChanged()
  expect(liveChatSession(far, 'a')).toBeUndefined()
})

it('only for the server the window is on, and only one elsewhere: nothing is even read on this computer', async () => {
  noteLiveChatSession('a', 's1')
  expect([liveChatSession(scope(true), 'a'), liveChatSession(scope(false), 'a'), liveChatSession(scope(true, false), 'a')]).toEqual(['s1', undefined, undefined])
  followLiveChatSessions(scope(false))
  h.hello()
  await turn()
  expect(h.reads).toBe(0)
})
