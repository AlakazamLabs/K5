import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import {
  BACKOFF_MS,
  HANDSHAKE_TIMEOUT_MS,
  UNANSWERED_MS,
  UNANSWERED_ON_SCREEN_MS,
  gridDialBackoffRemainingMs,
  localSlowHandshake,
  noteGridDialFailure,
  openQueuedGridWebSocket,
  openQueuedWebSocket,
  resetGridDialQueueForTests,
  setGridDialMaxForTests,
} from './grid-dial-queue'

import { dialOrderChanged } from './dial-order'
import { LiveSocket } from '@/test-utils/live-socket'
import * as daemonWs from '@/kessel/daemon-ws'
import { primaryScope, type ServerScope } from '@/kessel/server-scope'
/** A caller that never takes its dial back. */
const kept = { signal: new AbortController().signal }

class FakeWebSocket {
  static pending: FakeWebSocket[] = []
  static throwOnConstruct = false
  readyState = 0
  binaryType = ''
  onopen: ((ev?: Event) => void) | null = null
  onerror: ((ev?: Event) => void) | null = null
  onclose: ((ev?: CloseEvent) => void) | null = null

  constructor(public url: string) {
    if (FakeWebSocket.throwOnConstruct) {
      throw new Error('Insufficient resources')
    }
    FakeWebSocket.pending.push(this)
  }

  open(): void {
    this.readyState = 1
    this.onopen?.(new Event('open'))
  }

  fail(): void {
    this.readyState = 3
    this.onerror?.(new Event('error'))
  }

  close(): void {
    this.readyState = 3
  }
}

describe('grid-dial-queue', () => {
  beforeEach(() => {
    resetGridDialQueueForTests()
    FakeWebSocket.pending = []
    FakeWebSocket.throwOnConstruct = false
  })

  it('does not back off after one or two failures', () => {
    const t0 = 1_000_000
    noteGridDialFailure(primaryScope(), t0)
    noteGridDialFailure(primaryScope(), t0 + 100)
    expect(gridDialBackoffRemainingMs(primaryScope(), t0 + 200)).toBe(0)
  })

  it('backs off all panes after a burst of failed dials', () => {
    const t0 = 2_000_000
    noteGridDialFailure(primaryScope(), t0)
    noteGridDialFailure(primaryScope(), t0 + 50)
    noteGridDialFailure(primaryScope(), t0 + 100)
    const remain = gridDialBackoffRemainingMs(primaryScope(), t0 + 200)
    expect(remain).toBeGreaterThan(5_000)
    expect(remain).toBeLessThanOrEqual(BACKOFF_MS)
  })

  it('does not count failures outside the burst window', () => {
    const t0 = 3_000_000
    noteGridDialFailure(primaryScope(), t0)
    noteGridDialFailure(primaryScope(), t0 + 50)
    noteGridDialFailure(primaryScope(), t0 + 3_100)
    expect(gridDialBackoffRemainingMs(primaryScope(), t0 + 3_200)).toBe(0)
  })

  it('constructs at most one WebSocket until a handshake settles', async () => {
    setGridDialMaxForTests(1)
    const prev = globalThis.WebSocket
    globalThis.WebSocket = FakeWebSocket as unknown as typeof WebSocket
    try {
      const p1 = openQueuedGridWebSocket(primaryScope(), 'wss://a/grid', kept)
      const p2 = openQueuedGridWebSocket(primaryScope(), 'wss://b/grid', kept)
      const p3 = openQueuedGridWebSocket(primaryScope(), 'wss://c/grid', kept)
      await Promise.resolve()
      expect(FakeWebSocket.pending).toHaveLength(1)

      FakeWebSocket.pending[0]!.open()
      await expect(p1).resolves.toBe(FakeWebSocket.pending[0])
      await Promise.resolve()
      expect(FakeWebSocket.pending).toHaveLength(2)

      FakeWebSocket.pending[1]!.open()
      await expect(p2).resolves.toBe(FakeWebSocket.pending[1])
      await Promise.resolve()
      expect(FakeWebSocket.pending).toHaveLength(3)

      FakeWebSocket.pending[2]!.open()
      await expect(p3).resolves.toBe(FakeWebSocket.pending[2])
    } finally {
      globalThis.WebSocket = prev
    }
  })

  it('remote cap of 2 starts two handshakes at once', async () => {
    setGridDialMaxForTests(2)
    const prev = globalThis.WebSocket
    globalThis.WebSocket = FakeWebSocket as unknown as typeof WebSocket
    try {
      const p1 = openQueuedGridWebSocket(primaryScope(), 'wss://a/grid', kept)
      const p2 = openQueuedGridWebSocket(primaryScope(), 'wss://b/grid', kept)
      const p3 = openQueuedGridWebSocket(primaryScope(), 'wss://c/grid', kept)
      await Promise.resolve()
      expect(FakeWebSocket.pending).toHaveLength(2)
      FakeWebSocket.pending[0]!.open()
      await expect(p1).resolves.toBe(FakeWebSocket.pending[0])
      await Promise.resolve()
      expect(FakeWebSocket.pending).toHaveLength(3)
      FakeWebSocket.pending[1]!.open()
      FakeWebSocket.pending[2]!.open()
      await expect(p2).resolves.toBe(FakeWebSocket.pending[1])
      await expect(p3).resolves.toBe(FakeWebSocket.pending[2])
    } finally {
      globalThis.WebSocket = prev
    }
  })

  it('counts a failed handshake toward the global backoff', async () => {
    vi.useFakeTimers()
    const prev = globalThis.WebSocket
    globalThis.WebSocket = FakeWebSocket as unknown as typeof WebSocket
    try {
      const now = 4_000_000
      vi.setSystemTime(now)

      const first = openQueuedGridWebSocket(primaryScope(), 'wss://a/grid', kept)
      await Promise.resolve()
      expect(FakeWebSocket.pending).toHaveLength(1)
      FakeWebSocket.pending[0]!.fail()
      await expect(first).rejects.toThrow('grid-dial-failed')

      const second = openQueuedGridWebSocket(primaryScope(), 'wss://b/grid', kept)
      await Promise.resolve()
      expect(FakeWebSocket.pending).toHaveLength(2)
      FakeWebSocket.pending[1]!.fail()
      await expect(second).rejects.toThrow('grid-dial-failed')

      const third = openQueuedGridWebSocket(primaryScope(), 'wss://c/grid', kept)
      await Promise.resolve()
      expect(FakeWebSocket.pending).toHaveLength(3)
      FakeWebSocket.pending[2]!.fail()
      await expect(third).rejects.toThrow('grid-dial-failed')
      expect(gridDialBackoffRemainingMs(primaryScope(), now)).toBe(BACKOFF_MS)
    } finally {
      globalThis.WebSocket = prev
      vi.useRealTimers()
    }
  })

  it('counts a constructor throw toward the global backoff', async () => {
    vi.useFakeTimers()
    const prev = globalThis.WebSocket
    globalThis.WebSocket = FakeWebSocket as unknown as typeof WebSocket
    FakeWebSocket.throwOnConstruct = true
    try {
      const now = 5_000_000
      vi.setSystemTime(now)
      await expect(openQueuedGridWebSocket(primaryScope(), 'wss://a/grid', kept)).rejects.toThrow(
        'grid-dial-failed',
      )
      await expect(openQueuedGridWebSocket(primaryScope(), 'wss://b/grid', kept)).rejects.toThrow(
        'grid-dial-failed',
      )
      await expect(openQueuedGridWebSocket(primaryScope(), 'wss://c/grid', kept)).rejects.toThrow(
        'grid-dial-failed',
      )
      expect(gridDialBackoffRemainingMs(primaryScope(), now)).toBe(BACKOFF_MS)
      expect(FakeWebSocket.pending).toHaveLength(0)
    } finally {
      globalThis.WebSocket = prev
      vi.useRealTimers()
    }
  })

  it('times out a hung handshake and releases the slot', async () => {
    setGridDialMaxForTests(1)
    vi.useFakeTimers()
    const prev = globalThis.WebSocket
    globalThis.WebSocket = FakeWebSocket as unknown as typeof WebSocket
    try {
      const hung = openQueuedGridWebSocket(primaryScope(), 'wss://a/grid', kept)
      await Promise.resolve()
      expect(FakeWebSocket.pending).toHaveLength(1)

      const waiter = openQueuedGridWebSocket(primaryScope(), 'wss://b/grid', kept)
      await Promise.resolve()
      expect(FakeWebSocket.pending).toHaveLength(1)

      // Attach before advancing — the timeout rejects `hung` synchronously
      // with fake timers, which Vitest otherwise flags as unhandled.
      const hungAssert = expect(hung).rejects.toThrow('grid-dial-failed')
      await vi.advanceTimersByTimeAsync(HANDSHAKE_TIMEOUT_MS)
      await hungAssert
      await Promise.resolve()
      expect(FakeWebSocket.pending).toHaveLength(2)

      FakeWebSocket.pending[1]!.open()
      await expect(waiter).resolves.toBe(FakeWebSocket.pending[1])
    } finally {
      globalThis.WebSocket = prev
      vi.useRealTimers()
    }
  })

  it('does not construct a waiter while global backoff is armed', async () => {
    vi.useFakeTimers()
    const prev = globalThis.WebSocket
    globalThis.WebSocket = FakeWebSocket as unknown as typeof WebSocket
    try {
      const now = 6_000_000
      vi.setSystemTime(now)
      for (let i = 0; i < 3; i++) {
        const p = openQueuedGridWebSocket(primaryScope(), `wss://${i}/grid`, kept)
        await Promise.resolve()
        FakeWebSocket.pending[i]!.fail()
        await expect(p).rejects.toThrow('grid-dial-failed')
      }
      expect(gridDialBackoffRemainingMs(primaryScope(), now)).toBe(BACKOFF_MS)

      const blocked = openQueuedGridWebSocket(primaryScope(), 'wss://blocked/grid', kept)
      await Promise.resolve()
      expect(FakeWebSocket.pending).toHaveLength(3)

      await vi.advanceTimersByTimeAsync(BACKOFF_MS)
      await Promise.resolve()
      expect(FakeWebSocket.pending).toHaveLength(4)
      FakeWebSocket.pending[3]!.open()
      await expect(blocked).resolves.toBe(FakeWebSocket.pending[3])
    } finally {
      globalThis.WebSocket = prev
      vi.useRealTimers()
    }
  })

  it('skips construct when cancelled after the slot is granted', async () => {
    const prev = globalThis.WebSocket
    globalThis.WebSocket = FakeWebSocket as unknown as typeof WebSocket
    try {
      await expect(
        openQueuedGridWebSocket(primaryScope(), 'wss://a/grid', { ...kept, isCancelled: () => true }),
      ).rejects.toThrow('grid-dial-aborted')
      expect(FakeWebSocket.pending).toHaveLength(0)
      expect(gridDialBackoffRemainingMs(primaryScope())).toBe(0)
    } finally {
      globalThis.WebSocket = prev
    }
  })

  it('aborts a queued waiter without constructing or counting a failure', async () => {
    setGridDialMaxForTests(1)
    const prev = globalThis.WebSocket
    globalThis.WebSocket = FakeWebSocket as unknown as typeof WebSocket
    try {
      const held = openQueuedGridWebSocket(primaryScope(), 'wss://a/grid', kept)
      await Promise.resolve()
      expect(FakeWebSocket.pending).toHaveLength(1)

      const ac = new AbortController()
      const queued = openQueuedGridWebSocket(primaryScope(), 'wss://b/grid', { signal: ac.signal })
      await Promise.resolve()
      expect(FakeWebSocket.pending).toHaveLength(1)

      ac.abort()
      await expect(queued).rejects.toThrow('grid-dial-aborted')
      expect(FakeWebSocket.pending).toHaveLength(1)
      expect(gridDialBackoffRemainingMs(primaryScope())).toBe(0)

      FakeWebSocket.pending[0]!.open()
      await expect(held).resolves.toBe(FakeWebSocket.pending[0])
    } finally {
      globalThis.WebSocket = prev
    }
  })

  it('runs beforeDial after the slot and before construct', async () => {
    const prev = globalThis.WebSocket
    globalThis.WebSocket = FakeWebSocket as unknown as typeof WebSocket
    try {
      const order: string[] = []
      const p = openQueuedGridWebSocket(primaryScope(), 'wss://a/grid', {
        ...kept,
        beforeDial: () => {
          order.push('before')
          expect(FakeWebSocket.pending).toHaveLength(0)
        },
      })
      await Promise.resolve()
      expect(order).toEqual(['before'])
      expect(FakeWebSocket.pending).toHaveLength(1)
      FakeWebSocket.pending[0]!.open()
      await expect(p).resolves.toBe(FakeWebSocket.pending[0])
    } finally {
      globalThis.WebSocket = prev
    }
  })

  // 0.46.18: this computer's daemon under load answers a grid upgrade after
  // 5-15 s. Those timeouts used to arm the 8 s burst backoff for every local
  // socket (events and overlay too), so a 12 s stall read as ~20 s offline.
  describe('slow local handshakes (0.46.18)', () => {
    const remoteB = { hostKey: 'b.k2.dev', isRemote: true } as unknown as ServerScope

    it('only a local timeout is a slow handshake', () => {
      expect(localSlowHandshake(primaryScope(), 'timeout')).toBe(true)
      expect(localSlowHandshake(primaryScope(), 'failed')).toBe(false)
      expect(localSlowHandshake(remoteB, 'timeout')).toBe(false)
    })

    it('three local handshake timeouts in a row arm no backoff', async () => {
      vi.useFakeTimers()
      const prev = globalThis.WebSocket
      globalThis.WebSocket = FakeWebSocket as unknown as typeof WebSocket
      try {
        vi.setSystemTime(7_000_000)
        // Three panes' handshakes hang at once and time out together (the
        // burst the old rule counted).
        const failed = [0, 1, 2].map((i) =>
          expect(openQueuedGridWebSocket(primaryScope(), `ws://127.0.0.1/grid${i}`, kept)).rejects.toThrow('grid-dial-failed'),
        )
        await vi.advanceTimersByTimeAsync(HANDSHAKE_TIMEOUT_MS)
        await Promise.all(failed)
        expect(FakeWebSocket.pending).toHaveLength(3)
        expect(gridDialBackoffRemainingMs(primaryScope())).toBe(0)
        // The next local socket (an events socket) dials at once.
        const events = await openQueuedWebSocket(primaryScope(), 'ws://127.0.0.1/cli/sessions/events', kept)
        expect(events).toBe(FakeWebSocket.pending[3])
      } finally {
        globalThis.WebSocket = prev
        vi.useRealTimers()
      }
    })

    it('three remote handshake timeouts back off that server only, never the local one', async () => {
      vi.useFakeTimers()
      const prev = globalThis.WebSocket
      globalThis.WebSocket = FakeWebSocket as unknown as typeof WebSocket
      try {
        vi.setSystemTime(8_000_000)
        setGridDialMaxForTests(3)
        // Three of B's handshakes hang at once and time out together.
        const failed = [0, 1, 2].map((i) =>
          expect(openQueuedGridWebSocket(remoteB, `wss://b.k2.dev/grid${i}`, kept)).rejects.toThrow('grid-dial-failed'),
        )
        await vi.advanceTimersByTimeAsync(HANDSHAKE_TIMEOUT_MS)
        await Promise.all(failed)
        expect(FakeWebSocket.pending).toHaveLength(3)
        expect(gridDialBackoffRemainingMs(remoteB)).toBeGreaterThan(0)
        expect(gridDialBackoffRemainingMs(primaryScope())).toBe(0)
        const local = await openQueuedWebSocket(primaryScope(), 'ws://127.0.0.1/cli/sessions/events', kept)
        expect(local).toBe(FakeWebSocket.pending[3])
      } finally {
        globalThis.WebSocket = prev
        vi.useRealTimers()
      }
    })
  })
})

describe('the chat on screen and the chats kept out of sight (0.47.7)', () => {
  const remote = { hostKey: 'far', isRemote: true } as unknown as ServerScope
  const urls = (): string[] => LiveSocket.made.map((s) => s.url)
  const made = (url: string): LiveSocket => LiveSocket.made.find((s) => s.url === url)!
  const turn = async (): Promise<void> => { for (let i = 0; i < 8; i++) await Promise.resolve() }
  const real = globalThis.WebSocket
  beforeEach(() => {
    resetGridDialQueueForTests()
    LiveSocket.made = []
    globalThis.WebSocket = LiveSocket as unknown as typeof WebSocket
  })
  afterEach(() => { globalThis.WebSocket = real; vi.useRealTimers() })

  it('quick hops: a socket the app itself closes while it connects is no failure of the server', async () => {
    for (let i = 0; i < 6; i++) {
      const ws = await openQueuedWebSocket(remote, `hop-${i}`, kept)
      ws.close()
      await turn()
    }
    expect(gridDialBackoffRemainingMs(remote)).toBe(0)
    void openQueuedWebSocket(remote, 'the one on screen', kept)
    await turn()
    expect(urls()).toContain('the one on screen')
  })

  it('a server that refuses still counts', async () => {
    for (let i = 0; i < 3; i++) {
      await openQueuedWebSocket(remote, `no-${i}`, kept)
      made(`no-${i}`).refuse()
    }
    expect(gridDialBackoffRemainingMs(remote)).toBeGreaterThan(0)
  })

  it('a server comes back and 27 sockets of kept chats ask at once: the chat on screen does not wait for one of them', async () => {
    for (let i = 0; i < 27; i++) void openQueuedWebSocket(remote, `kept-${i}`, { ...kept, background: () => true })
    await turn()
    // They never hold every place.
    expect(urls()).toEqual(['kept-0'])
    void openQueuedGridWebSocket(remote, 'shown', kept)
    await turn()
    expect(urls()).toEqual(['kept-0', 'shown'])
    // Its other two are next in line, before the 26.
    void openQueuedWebSocket(remote, 'shown: thread', kept)
    void openQueuedWebSocket(remote, 'shown: events', kept)
    await turn()
    made('kept-0').open()
    await turn()
    expect(urls().slice(2)).toEqual(['shown: thread'])
    made('shown').open()
    await turn()
    expect(urls().slice(2)).toEqual(['shown: thread', 'shown: events'])
    made('shown: thread').open(); made('shown: events').open()
    await turn()
    expect(urls().slice(4)).toEqual(['kept-1'])
  })

  it('taken back while it connects: the socket is closed, its place is free at once, and it is no failure', async () => {
    const gone = new AbortController()
    for (let i = 0; i < 2; i++) void openQueuedWebSocket(remote, `gone-${i}`, { signal: gone.signal })
    void openQueuedWebSocket(remote, 'shown', kept)
    await turn()
    expect(urls()).toEqual(['gone-0', 'gone-1'])
    gone.abort()
    await turn()
    expect([made('gone-0').readyState, made('gone-1').readyState]).toEqual([3, 3])
    expect(urls()).toEqual(['gone-0', 'gone-1', 'shown'])
    for (let i = 0; i < 4; i++) {
      const hop = new AbortController()
      void openQueuedWebSocket(remote, `hop-${i}`, { signal: hop.signal })
      const grid = openQueuedGridWebSocket(remote, `grid-${i}`, { signal: hop.signal }).catch((e: Error) => e.message)
      await turn()
      hop.abort()
      expect(await grid).toBe('grid-dial-aborted')
    }
    expect(gridDialBackoffRemainingMs(remote)).toBe(0)
  })

  it('taken back in the queue: it never dials', async () => {
    const gone = new AbortController()
    for (const id of ['one', 'two']) void openQueuedWebSocket(remote, id, kept)
    const third = openQueuedWebSocket(remote, 'three', { signal: gone.signal }).catch((e: Error) => e.message)
    await turn()
    gone.abort()
    expect(await third).toBe('grid-dial-aborted')
    made('one').open()
    await turn()
    expect(urls()).toEqual(['one', 'two'])
  })

  it('once open, the socket is the caller’s: the signal has no say in it', async () => {
    const gone = new AbortController()
    const ws = await openQueuedWebSocket(remote, 'open', { signal: gone.signal })
    made('open').open()
    gone.abort()
    expect(ws.readyState).toBe(1)
  })

  it('a handshake nobody answers: its place is free after 4 s, and it is closed for its owner to dial again', async () => {
    vi.useFakeTimers()
    const closed: string[] = []
    const ask = async (id: string, background = false): Promise<void> => {
      ;(await openQueuedWebSocket(remote, id, { ...kept, background: () => background })).onclose = () => closed.push(id)
    }
    void ask('shown')
    await turn()
    void ask('shown too')
    void ask('kept', true)
    await vi.advanceTimersByTimeAsync(HANDSHAKE_TIMEOUT_MS)
    expect(urls()).toEqual(['shown', 'shown too', 'kept'])
    // What is on screen is told first.
    await vi.advanceTimersByTimeAsync(UNANSWERED_ON_SCREEN_MS - HANDSHAKE_TIMEOUT_MS)
    expect(closed).toEqual(['shown', 'shown too'])
    await vi.advanceTimersByTimeAsync(UNANSWERED_MS)
    expect(closed).toEqual(['shown', 'shown too', 'kept'])
    expect(gridDialBackoffRemainingMs(remote)).toBe(0)
  })

  it('a server that is slow, not dead, gets through: the next try has twice the time, and once it is fast again the first limit holds', async () => {
    vi.useFakeTimers()
    const ask = (id: string): Promise<WebSocket> => openQueuedWebSocket(remote, id, kept)
    await ask('first')
    await vi.advanceTimersByTimeAsync(UNANSWERED_ON_SCREEN_MS)
    expect(made('first').readyState).toBe(3)
    await ask('second')
    await vi.advanceTimersByTimeAsync(UNANSWERED_MS - 1000)
    made('second').open()
    await vi.advanceTimersByTimeAsync(60_000)
    expect(made('second').readyState).toBe(1)
    await ask('third')
    await vi.advanceTimersByTimeAsync(UNANSWERED_ON_SCREEN_MS)
    expect(made('third').readyState).toBe(3)
  })

  it('a slow one can still be taken back after its place was given on', async () => {
    vi.useFakeTimers()
    const gone = new AbortController()
    await openQueuedWebSocket(remote, 'slow', { signal: gone.signal })
    await vi.advanceTimersByTimeAsync(HANDSHAKE_TIMEOUT_MS + 1)
    gone.abort()
    expect(made('slow').readyState).toBe(3)
  })

  it('on this computer, a socket the app takes back says nothing about the token', async () => {
    const stale = vi.spyOn(daemonWs, 'markLocalDaemonCredsStale')
    const here = { hostKey: 'here', isRemote: false } as unknown as ServerScope
    const gone = new AbortController()
    await openQueuedWebSocket(here, 'events', { signal: gone.signal })
    const grid = openQueuedGridWebSocket(here, 'grid', { signal: gone.signal }).catch(() => undefined)
    await turn()
    gone.abort()
    await grid
    await turn()
    expect(stale).not.toHaveBeenCalled()
    await openQueuedWebSocket(here, 'refused', kept)
    made('refused').refuse()
    expect(stale).toHaveBeenCalled()
  })

  it('nor does one that timed out when nobody wanted it any more', async () => {
    vi.useFakeTimers()
    const stale = vi.spyOn(daemonWs, 'markLocalDaemonCredsStale').mockClear()
    const here = { hostKey: 'here', isRemote: false } as unknown as ServerScope
    let cancelled = false
    const grid = openQueuedGridWebSocket(here, 'grid', { ...kept, isCancelled: () => cancelled }).catch((e: Error) => e.message)
    await turn()
    cancelled = true
    await vi.advanceTimersByTimeAsync(HANDSHAKE_TIMEOUT_MS)
    expect(await grid).toBe('grid-dial-aborted')
    await turn()
    expect(stale).not.toHaveBeenCalled()
  })

  it('a newcomer gets behind the chat on screen that waits, also in the moment its backoff is over', async () => {
    vi.useFakeTimers()
    for (let i = 0; i < 3; i++) noteGridDialFailure(remote)
    void openQueuedWebSocket(remote, 'shown', kept)
    await turn()
    // The clock is there; the timer hasn't run yet.
    vi.setSystemTime(Date.now() + BACKOFF_MS + 1)
    void openQueuedWebSocket(remote, 'newcomer', { ...kept, background: () => true })
    await turn()
    expect(urls()[0]).toBe('shown')
  })

  it('who is on screen is asked when a place comes free: a kept chat that was switched to goes first', async () => {
    let onScreen = 'a'
    const ask = (id: string): void => void openQueuedWebSocket(remote, id, { ...kept, background: () => onScreen !== id })
    for (const id of ['a', 'b', 'c', 'd']) ask(id)
    await turn()
    expect(urls()).toEqual(['a'])
    onScreen = 'd'
    made('a').open()
    await turn()
    expect(urls()).toEqual(['a', 'd'])
  })

  it('a switch to a kept chat whose dial waits: it goes at once, also while the kept ones are held up', async () => {
    let onScreen = ''
    const ask = (id: string): void => void openQueuedWebSocket(remote, id, { ...kept, background: () => onScreen !== id })
    for (const id of ['a', 'b', 'c']) ask(id)
    await turn()
    expect(urls()).toEqual(['a'])
    for (let i = 0; i < 3; i++) noteGridDialFailure(remote, Date.now(), true)
    onScreen = 'c'
    dialOrderChanged()
    await turn()
    expect(urls()).toEqual(['a', 'c'])
  })

  it('what waits for a backoff goes when it is over, by itself', async () => {
    vi.useFakeTimers()
    for (let i = 0; i < 3; i++) noteGridDialFailure(remote)
    void openQueuedWebSocket(remote, 'shown', kept)
    await vi.advanceTimersByTimeAsync(BACKOFF_MS - 1)
    expect(urls()).toEqual([])
    await vi.advanceTimersByTimeAsync(1)
    expect(urls()).toEqual(['shown'])
  })

  it('kept chats that fail do not shut the door on the chat on screen; its own failures do, for all', async () => {
    for (let i = 0; i < 3; i++) {
      await openQueuedWebSocket(remote, `kept-${i}`, { ...kept, background: () => true })
      made(`kept-${i}`).refuse()
    }
    void openQueuedWebSocket(remote, 'kept, later', { ...kept, background: () => true })
    void openQueuedWebSocket(remote, 'shown', kept)
    await turn()
    expect(urls().slice(3)).toEqual(['shown'])
    made('shown').refuse()
    for (let i = 0; i < 2; i++) { await openQueuedWebSocket(remote, `shown-${i}`, kept); made(`shown-${i}`).refuse() }
    void openQueuedWebSocket(remote, 'shown again', kept)
    await turn()
    expect(urls()).not.toContain('shown again')
  })

  it('one that gives up just as its turn comes passes the turn on', async () => {
    void openQueuedWebSocket(remote, 'one', kept)
    void openQueuedWebSocket(remote, 'two', kept)
    const gone = new AbortController()
    const third = openQueuedWebSocket(remote, 'three', { signal: gone.signal }).catch((e: Error) => e.message)
    void openQueuedWebSocket(remote, 'four', kept)
    await turn()
    made('one').open()
    gone.abort()
    expect(await third).toBe('grid-dial-aborted')
    await turn()
    expect(urls()).toEqual(['one', 'two', 'four'])
  })
})
