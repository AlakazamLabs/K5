// prd-voice-chat-only-members-v1 §6.3: `WS /cli/voice/events` for a server
// whose login never gets the app socket.

import { afterEach, describe, expect, it, vi } from 'vitest'
import type { ServerScope } from '@/kessel/server-scope'
import { backOnline, REMAKE_WITHIN_MS } from '@/lib/back-online'
import {
  subscribeVoiceEvents,
  voiceRoomsRev,
  VOICE_EVENTS_MAX_DEAD_TRIES,
  VOICE_EVENTS_RETRY_MS,
  VOICE_EVENTS_SLOW_RETRY_MS,
  type VoiceEventsDeps,
} from './voice-events-socket'

class FakeSocket {
  url: string
  closed = false
  readyState = 0
  onopen: (() => void) | null = null
  onmessage: ((ev: { data: unknown }) => void) | null = null
  onclose: ((ev: { code: number }) => void) | null = null
  constructor(url: string) {
    this.url = url
  }
  close(): void {
    this.closed = true
    this.readyState = 3
  }
}

function harness(): { deps: VoiceEventsDeps; sockets: FakeSocket[]; fire: () => void; pending: () => number; pauses: number[]; front: () => void; listening: () => number } {
  const pauses: number[] = []
  const fronts = new Set<() => void>()
  const sockets: FakeSocket[] = []
  let timers: Array<() => void> = []
  return {
    sockets,
    deps: {
      open: (url) => {
        const s = new FakeSocket(url)
        sockets.push(s)
        return s as unknown as WebSocket
      },
      setTimer: (fn, ms) => {
        timers.push(fn)
        pauses.push(ms)
        return timers.length
      },
      clearTimer: () => {
        timers = []
      },
      onFront: (fn) => {
        fronts.add(fn)
        return () => void fronts.delete(fn)
      },
    },
    pauses,
    front: () => fronts.forEach((fn) => fn()),
    listening: () => fronts.size,
    fire: () => {
      const run = timers
      timers = []
      for (const t of run) t()
    },
    pending: () => timers.length,
  }
}

const scope = {
  hostKey: 'review.k2.dev',
  wsBase: async () => 'wss://review.k2.dev',
  creds: async () => ({ token: 'tok-r' }),
} as unknown as ServerScope

async function settle(): Promise<void> {
  for (let i = 0; i < 5; i++) await Promise.resolve()
}

describe('voice events socket', () => {
  it('reads only voice_rooms_changed frames', () => {
    expect(voiceRoomsRev('{"kind":"voice_rooms_changed","rev":7}')).toBe(7)
    expect(voiceRoomsRev('{"kind":"voice_rooms_changed"}')).toBeNull()
    expect(voiceRoomsRev('{"kind":"ping"}')).toBeUndefined()
    expect(voiceRoomsRev('nope')).toBeUndefined()
    expect(voiceRoomsRev(42)).toBeUndefined()
  })

  it('opens /cli/voice/events with the login, hands revs on, and closes on unsubscribe', async () => {
    const hh = harness()
    const revs: Array<number | null> = []
    const stop = subscribeVoiceEvents(scope, (r) => revs.push(r), hh.deps)
    await settle()
    expect(hh.sockets).toHaveLength(1)
    expect(hh.sockets[0].url).toBe('wss://review.k2.dev/cli/voice/events?token=tok-r')
    hh.sockets[0].onopen?.()
    hh.sockets[0].onmessage?.({ data: '{"kind":"voice_rooms_changed","rev":3}' })
    hh.sockets[0].onmessage?.({ data: '{"kind":"ping"}' })
    expect(revs).toEqual([3])
    stop()
    expect(hh.sockets[0].closed).toBe(true)
    expect(hh.pending()).toBe(0)
  })

  /** Down to one try a minute: `n` tries that never opened. */
  async function slowed(hh: ReturnType<typeof harness>, sc = scope): Promise<() => void> {
    const stop = subscribeVoiceEvents(sc, () => {}, hh.deps)
    await settle()
    for (let i = 0; i < VOICE_EVENTS_MAX_DEAD_TRIES; i++) {
      hh.sockets.at(-1)!.onclose?.({ code: 1006 })
      if (i < VOICE_EVENTS_MAX_DEAD_TRIES - 1) hh.fire()
      await settle()
    }
    return stop
  }
  afterEach(() => void vi.useRealTimers())

  it('after a few tries that never opened it asks once a minute, for as long as somebody listens; opened, it is quick again', async () => {
    const hh = harness()
    const stop = await slowed(hh)
    expect(hh.pauses).toEqual([...VOICE_EVENTS_RETRY_MS.slice(0, VOICE_EVENTS_MAX_DEAD_TRIES - 1), VOICE_EVENTS_SLOW_RETRY_MS])
    for (let i = 0; i < 20; i++) {
      expect(hh.pending()).toBe(1)
      hh.fire()
      await settle()
      hh.sockets.at(-1)!.onclose?.({ code: 1006 })
      expect(hh.pauses.at(-1)).toBe(VOICE_EVENTS_SLOW_RETRY_MS)
    }
    hh.fire()
    await settle()
    hh.sockets.at(-1)!.onopen?.()
    hh.sockets.at(-1)!.onclose?.({ code: 1006 })
    expect(hh.pauses.at(-1)).toBe(VOICE_EVENTS_RETRY_MS[0])
    stop()
    expect(hh.pending()).toBe(0)
  })

  it('the network is back: at once, and quick again', async () => {
    const hh = harness()
    const stop = await slowed(hh)
    const before = hh.sockets.length
    backOnline()
    await settle()
    expect(hh.sockets).toHaveLength(before + 1)
    hh.sockets.at(-1)!.onclose?.({ code: 1006 })
    expect(hh.pauses.at(-1)).toBe(VOICE_EVENTS_RETRY_MS[0])
    stop()
    backOnline()
    await settle()
    expect(hh.sockets).toHaveLength(before + 1)
  })

  it('the window comes to the front: one try at once, then a minute again; a try under way or an open line stays', async () => {
    const hh = harness()
    const stop = await slowed(hh)
    const before = hh.sockets.length
    hh.front()
    hh.front()
    await settle()
    expect(hh.sockets).toHaveLength(before + 1)
    hh.sockets.at(-1)!.onclose?.({ code: 1006 })
    expect([hh.pauses.at(-1), hh.pending()]).toEqual([VOICE_EVENTS_SLOW_RETRY_MS, 1])
    hh.fire()
    await settle()
    hh.sockets.at(-1)!.onopen?.()
    hh.front()
    await settle()
    expect(hh.sockets).toHaveLength(before + 2)
    expect(hh.sockets.at(-1)!.closed).toBe(false)
    expect(hh.listening()).toBe(1)
    stop()
    expect(hh.listening()).toBe(0)
    hh.front()
    await settle()
    expect(hh.sockets).toHaveLength(before + 2)
  })

  it('after a sleep an open line to a server elsewhere is made anew', async () => {
    vi.useFakeTimers()
    const hh = harness()
    const stop = subscribeVoiceEvents({ ...scope, isRemote: true } as ServerScope, () => {}, hh.deps)
    await settle()
    const first = hh.sockets[0]
    first.readyState = 1
    first.onopen?.()
    backOnline(true)
    await vi.advanceTimersByTimeAsync(REMAKE_WITHIN_MS)
    expect([first.closed, hh.sockets.length]).toEqual([true, 2])
    stop()
  })
})
