// Self-view timing: the page's ages for its own tile of your camera, the
// clock matched to the camera's, the report (numbers only), and the sink's
// hooks at each step.

import { beforeEach, describe, expect, it } from 'vitest'
import { AGE_SAMPLES, AgeWindow, betterClock, CLOCK_KEEP_MS, clockSample, SelfViewTimer, selfViewTimingOn, SELF_VIEW_TIMING_KEY, type PageTiming, type TimingDeps } from './self-view-timing'
import { SinkDecoder } from './video-decoder'
import { encodeFrame } from './video-frame'
import { FakeVideoDecoder, fakeWebCodecs, RecordingSurface } from './fake-webcodecs'

beforeEach(() => FakeVideoDecoder.reset())

describe('the age window', () => {
  it('summarises by nearest rank as Rust does, and starts over', () => {
    const w = new AgeWindow()
    expect(w.take()).toBeNull()
    for (const us of [40_000, 10_000, 30_000, 20_000, 50_000]) w.push(us)
    expect(w.take()).toEqual({ n: 5, p50: 30_000, p95: 40_000, max: 50_000 })
    expect(w.take()).toBeNull()
  })

  it('keeps its first samples and leaves out ages that are not real', () => {
    const w = new AgeWindow()
    for (let i = 0; i < AGE_SAMPLES + 10; i++) w.push(1_000)
    w.push(-5)
    w.push(Number.NaN)
    expect(w.take()).toEqual({ n: AGE_SAMPLES, p50: 1_000, p95: 1_000, max: 1_000 })
  })
})

describe('the clock', () => {
  it('reads the camera clock at the round trip\u2019s middle and keeps the shortest round trip', () => {
    const a = clockSample(100, 5_000_000, 104)
    expect(a).toEqual({ offsetUs: 5_000_000 - 102_000, rttUs: 4_000, atMs: 104 })
    const b = clockSample(200, 5_100_000, 201)
    expect(betterClock(a, b)).toBe(b)
    expect(betterClock(b, clockSample(300, 5_200_000, 304))).toBe(b)
    expect(betterClock(null, a)).toBe(a)
  })

  it('a kept sample older than a minute gives way, so a sleep can\u2019t leave the ages wrong', () => {
    const kept = clockSample(100, 5_000_000, 101)
    const later = clockSample(100 + CLOCK_KEEP_MS + 10, 9_000_000, 100 + CLOCK_KEEP_MS + 20)
    expect(betterClock(kept, later)).toBe(later)
  })
})

function harness() {
  let nowMs = 0
  const reports: PageTiming[] = []
  const frames: Array<() => void> = []
  const syncs: boolean[] = []
  // The camera clock runs 1 000 000 µs ahead of this page's.
  const deps: TimingDeps = {
    now: () => nowMs,
    sync: async (on) => {
      syncs.push(on)
      return nowMs * 1000 + 1_000_000
    },
    report: async (t) => {
      reports.push(t)
    },
    raf: (cb) => {
      frames.push(cb)
    },
  }
  return {
    timer: new SelfViewTimer(deps),
    at: (ms: number) => (nowMs = ms),
    reports,
    syncs,
    nextFrame: () => frames.splice(0).forEach((f) => f()),
  }
}

describe('the timer', () => {
  it('counts nothing before the clock is matched', () => {
    const h = harness()
    h.at(10)
    h.timer.received(1_000)
    expect(h.timer.take().received).toBeNull()
  })

  it('ages each step from capture, and the paint at the next animation frame', async () => {
    const h = harness()
    await h.timer.sync()
    expect(h.syncs).toEqual([true])
    // Captured at camera time 1 000 000 + 0 µs = page time 0 ms.
    const captured = 1_000_000
    h.at(60)
    h.timer.received(captured)
    h.at(75)
    h.timer.decoded(captured)
    h.at(80)
    h.timer.drawn(captured)
    h.at(96)
    h.nextFrame()
    h.timer.queue(2)
    h.timer.queue(3)
    h.timer.queue(1)
    h.timer.dropped()
    const t = h.timer.take()
    expect(t).toEqual({
      received: { n: 1, p50: 60_000, p95: 60_000, max: 60_000 },
      decoded: { n: 1, p50: 75_000, p95: 75_000, max: 75_000 },
      drawn: { n: 1, p50: 80_000, p95: 80_000, max: 80_000 },
      painted: { n: 1, p50: 96_000, p95: 96_000, max: 96_000 },
      decodeQueuePeak: 3,
      dropped: 1,
      clockRttUs: 0,
    })
    expect(h.timer.take()).toEqual({ received: null, decoded: null, drawn: null, painted: null, decodeQueuePeak: 0, dropped: 0, clockRttUs: 0 })
  })

  it('two frames drawn before one animation frame paint as the newer one', async () => {
    const h = harness()
    await h.timer.sync()
    h.at(50)
    h.timer.drawn(1_000_000)
    h.timer.drawn(1_020_000)
    h.at(60)
    h.nextFrame()
    expect(h.timer.take().painted).toEqual({ n: 1, p50: 40_000, p95: 40_000, max: 40_000 })
  })

  it('reports a window only when the tile showed a frame', async () => {
    const h = harness()
    await h.timer.tick()
    expect(h.reports).toEqual([])
    h.at(30)
    h.timer.received(1_000_000)
    await h.timer.tick()
    expect(h.reports).toHaveLength(1)
    expect(h.reports[0].received?.p50).toBe(30_000)
  })
})

describe('the switch', () => {
  it('is on only for the exact value 1', () => {
    const store = (v: string | null) => ({ getItem: (k: string) => (k === SELF_VIEW_TIMING_KEY ? v : null) })
    expect(selfViewTimingOn(store('1'))).toBe(true)
    expect(selfViewTimingOn(store('true'))).toBe(false)
    expect(selfViewTimingOn(store(null))).toBe(false)
    expect(selfViewTimingOn(null)).toBe(false)
    const broken = {
      getItem: () => {
        throw new Error('no storage')
      },
    }
    expect(selfViewTimingOn(broken)).toBe(false)
  })
})

describe("the sink's hooks", () => {
  it('give each frame\u2019s capture time when it arrives, is decoded and is drawn, and the queue and drops', () => {
    const seen: string[] = []
    const surface = new RecordingSurface()
    const d = new SinkDecoder({
      env: fakeWebCodecs(),
      surface: () => surface,
      requestKeyframe: () => {},
      now: () => 0,
      timing: {
        received: (ts) => seen.push(`received ${ts}`),
        decoded: (ts) => seen.push(`decoded ${ts}`),
        drawn: (ts) => seen.push(`drawn ${ts}`),
        queue: (n) => seen.push(`queue ${n}`),
        dropped: () => seen.push('dropped'),
      },
    })
    // A delta before any keyframe is dropped.
    d.push(encodeFrame({ kind: 'encoded', codec: 'vp8', timestampUs: 5 }, new Uint8Array([1])))
    d.push(encodeFrame({ kind: 'encoded', codec: 'vp8', keyframe: true, width: 640, height: 360, timestampUs: 7 }, new Uint8Array([0x9d, 0x01, 0x2a])))
    d.push(encodeFrame({ kind: 'reset' }, new Uint8Array(0)))
    expect(seen).toEqual(['received 5', 'dropped', 'received 7', 'decoded 7', 'drawn 7', 'queue 0'])
  })

  it('without a hook the sink runs as before', () => {
    const surface = new RecordingSurface()
    const d = new SinkDecoder({ env: fakeWebCodecs(), surface: () => surface, requestKeyframe: () => {}, now: () => 0 })
    d.push(encodeFrame({ kind: 'encoded', codec: 'vp8', keyframe: true, width: 640, height: 360, timestampUs: 7 }, new Uint8Array([0x9d, 0x01, 0x2a])))
    expect(surface.drawn).toEqual([{ kind: 'frame', width: 640, height: 360 }])
  })
})

describe('a timing hook that throws', () => {
  it('never stops the picture', () => {
    const surface = new RecordingSurface()
    const d = new SinkDecoder({
      env: fakeWebCodecs(),
      surface: () => surface,
      requestKeyframe: () => {},
      now: () => 0,
      timing: {
        received: () => {
          throw new Error('timing broke')
        },
        decoded: () => {
          throw new Error('timing broke')
        },
        drawn: () => {
          throw new Error('timing broke')
        },
        queue: () => {
          throw new Error('timing broke')
        },
        dropped: () => {},
      },
    })
    d.push(encodeFrame({ kind: 'encoded', codec: 'vp8', keyframe: true, width: 640, height: 360, timestampUs: 7 }, new Uint8Array([0x9d, 0x01, 0x2a])))
    d.push(encodeFrame({ kind: 'encoded', codec: 'vp8', width: 640, height: 360, timestampUs: 8 }, new Uint8Array([1])))
    expect(surface.drawn).toHaveLength(2)
    expect(d.stats.dropped).toBe(0)
  })
})
