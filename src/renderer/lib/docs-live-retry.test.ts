// @vitest-environment jsdom
// "Retry now" in a live document, from the button to the socket: the real editor, transport and dial queue.
import '../../../vendor/k2-mpc-base/client/test/jsdom-shims'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

vi.mock('@/kessel/daemon-ws', async (original) => ({
  ...(await original<typeof import('@/kessel/daemon-ws')>()),
  getDaemonWs: async () => ({ host: 'far.example', port: 443, secure: true, token: 'key' }),
}))
vi.mock('@/lib/daemon-cli', () => ({ daemonCliGetText: async () => 'ok' }))

import { mountLiveEditor, type LiveEditorHandle } from '@/components/LiveEditor'
import type { ServerScope } from '@/kessel/server-scope'
import { LiveSocket } from '@/test-utils/live-socket'
import { createDaemonLiveTransport } from './docs-live-daemon'
import { tapTransport } from './editor/live/transport-tap'
import { noteGridDialFailure, resetGridDialQueueForTests } from './grid-dial-queue'

const far = { hostKey: 'far', isRemote: true } as unknown as ServerScope
const real = globalThis.WebSocket
let ed: LiveEditorHandle

beforeEach(() => {
  resetGridDialQueueForTests()
  LiveSocket.made = []
  globalThis.WebSocket = LiveSocket as unknown as typeof WebSocket
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date', 'performance'] })
})
afterEach(() => {
  ed.destroy()
  document.body.replaceChildren()
  vi.useRealTimers()
  globalThis.WebSocket = real
})

it.each([
  ['an attempt waits out the pause after failures', 2_000],
  ['the editor rests before its own next attempt', 100],
])('the first press dials now: %s', async (_, after) => {
  const el = document.createElement('div')
  document.body.append(el)
  ed = mountLiveEditor(el, { transport: tapTransport(createDaemonLiveTransport(far, { path: '/work/a.md' })).transport as never, mode: 'plain' })
  await vi.advanceTimersByTimeAsync(0)
  const first = LiveSocket.made[0]!
  first.open()
  ;(first as unknown as { onmessage(ev: { data: string }): void }).onmessage({ data: JSON.stringify({ type: 'welcome', root: 'source', version: 1, text: 'hello', client: 1, self: 'person:owner', rights: 'edit' }) })
  await vi.advanceTimersByTimeAsync(0)
  expect(ed.state).toBe('live')

  for (let i = 0; i < 3; i++) noteGridDialFailure(far)
  first.close()
  await vi.advanceTimersByTimeAsync(after)
  expect([ed.state, LiveSocket.made.length]).toEqual(['reconnecting', 1])
  ;[...el.querySelectorAll('button')].find((b) => b.textContent === 'Retry now')!.click()
  await vi.advanceTimersByTimeAsync(0)
  expect(LiveSocket.made).toHaveLength(2)
})
