// Self-view timing (0.47.8, off by default): how old your own camera's
// picture is when it's shown, so one wave of a hand in a call gives the
// number and the slow hop (src-tauri/src/native_voice/self_view_timing.rs).
//
// Turn it on in a window's console, then reload:
//     localStorage.setItem('k2.perf.selfViewTiming', '1'); location.reload()
// Off again: localStorage.removeItem('k2.perf.selfViewTiming'); location.reload()
//
// With it on, Rust logs the native self-view's line (`host=panel`) every
// 10 s, and this page reports its own tile of your camera (`host=page`):
// the age from capture when a frame's bytes arrive (`received`: encode, the
// plugin's queues and the bridge), when WebCodecs gives the picture
// (`decoded`), when it is on the canvas (`drawn`) and at the next animation
// frame after that (`painted`), plus the decoder's queue peak. Numbers only:
// Rust writes the line. The page's clock is matched to the camera's
// (kessel-video's `capture_us`) by `voice_self_view_timing_sync`, keeping the
// sample with the shortest round trip.

import { invoke } from '@tauri-apps/api/core'
import { isWebClient } from '@/lib/is-web'
import { PRODUCT_NAME } from '@/lib/brand'

export const SELF_VIEW_TIMING_KEY = 'k2.perf.selfViewTiming'
export const TIMING_EVERY_MS = 10_000
/** The most ages one window keeps (10 s at 60 fps is 600). */
export const AGE_SAMPLES = 1024

export interface AgeSummary {
  n: number
  p50: number
  p95: number
  max: number
}

/** One window's ages (µs), summarised by nearest rank as Rust does. */
export class AgeWindow {
  private samples: number[] = []

  push(us: number): void {
    if (!Number.isFinite(us) || us < 0) return
    if (this.samples.length < AGE_SAMPLES) this.samples.push(Math.round(us))
  }

  take(): AgeSummary | null {
    const s = this.samples
    if (s.length === 0) return null
    s.sort((a, b) => a - b)
    const last = s.length - 1
    const at = (q: number): number => s[Math.floor((last * q) / 100)]
    const out = { n: s.length, p50: at(50), p95: at(95), max: s[last] }
    this.samples = []
    return out
  }
}

/** The camera clock against this page's: `offsetUs` + performance.now() µs
 *  is kessel-video's now, good to about half `rttUs`. */
export interface ClockSample {
  offsetUs: number
  rttUs: number
  /** When it was taken (performance.now() ms). */
  atMs: number
}

/** A kept sample older than this gives way to the next one, whatever its
 *  round trip: the two clocks can part across a sleep. */
export const CLOCK_KEEP_MS = 60_000

/** One sync: performance.now() before (`t0Ms`) and after (`t1Ms`) the call
 *  that answered `cameraUs`. */
export function clockSample(t0Ms: number, cameraUs: number, t1Ms: number): ClockSample {
  const midUs = ((t0Ms + t1Ms) / 2) * 1000
  return { offsetUs: cameraUs - midUs, rttUs: Math.max(0, (t1Ms - t0Ms) * 1000), atMs: t1Ms }
}

/** The sample to keep: the one with the shorter round trip, unless the kept
 *  one is older than CLOCK_KEEP_MS. */
export function betterClock(kept: ClockSample | null, next: ClockSample): ClockSample {
  if (kept === null || next.atMs - kept.atMs > CLOCK_KEEP_MS) return next
  return next.rttUs < kept.rttUs ? next : kept
}

/** What a sink tells the timer (lib/voice/video-decoder.ts). */
export interface FrameTimingHook {
  received(captureUs: number): void
  decoded(captureUs: number): void
  drawn(captureUs: number): void
  queue(depth: number): void
  dropped(): void
}

/** What Rust takes (`PageTiming`): numbers only. */
export interface PageTiming {
  received: AgeSummary | null
  decoded: AgeSummary | null
  drawn: AgeSummary | null
  painted: AgeSummary | null
  decodeQueuePeak: number
  dropped: number
  clockRttUs: number
}

export interface TimingDeps {
  /** performance.now() */
  now(): number
  /** Rust: the switch, and the camera clock now (µs). */
  sync(on: boolean): Promise<number>
  report(t: PageTiming): Promise<unknown>
  raf(cb: () => void): void
}

export class SelfViewTimer implements FrameTimingHook {
  private clock: ClockSample | null = null
  private readonly received_ = new AgeWindow()
  private readonly decoded_ = new AgeWindow()
  private readonly drawn_ = new AgeWindow()
  private readonly painted_ = new AgeWindow()
  private queuePeak = 0
  private dropped_ = 0
  /** The newest drawn frame waiting for its animation frame. */
  private paintPending: number | null = null

  constructor(private readonly deps: TimingDeps) {}

  /** µs since capture now, or null before the clock is matched. */
  private age(captureUs: number): number | null {
    if (this.clock === null) return null
    return this.deps.now() * 1000 + this.clock.offsetUs - captureUs
  }

  private add(w: AgeWindow, captureUs: number): void {
    const a = this.age(captureUs)
    if (a !== null) w.push(a)
  }

  received(captureUs: number): void {
    this.add(this.received_, captureUs)
  }

  decoded(captureUs: number): void {
    this.add(this.decoded_, captureUs)
  }

  drawn(captureUs: number): void {
    this.add(this.drawn_, captureUs)
    const waiting = this.paintPending !== null
    this.paintPending = captureUs
    if (waiting) return
    this.deps.raf(() => {
      const ts = this.paintPending
      this.paintPending = null
      if (ts !== null) this.add(this.painted_, ts)
    })
  }

  queue(depth: number): void {
    if (depth > this.queuePeak) this.queuePeak = depth
  }

  dropped(): void {
    this.dropped_ += 1
  }

  /** Match the clocks once more (the shortest round trip wins). */
  async sync(): Promise<void> {
    const t0 = this.deps.now()
    const cameraUs = await this.deps.sync(true)
    const t1 = this.deps.now()
    if (cameraUs > 0) this.clock = betterClock(this.clock, clockSample(t0, cameraUs, t1))
  }

  /** This window's numbers, and a new window. */
  take(): PageTiming {
    const out: PageTiming = {
      received: this.received_.take(),
      decoded: this.decoded_.take(),
      drawn: this.drawn_.take(),
      painted: this.painted_.take(),
      decodeQueuePeak: this.queuePeak,
      dropped: this.dropped_,
      clockRttUs: this.clock === null ? 0 : Math.round(this.clock.rttUs),
    }
    this.queuePeak = 0
    this.dropped_ = 0
    return out
  }

  /** Every TIMING_EVERY_MS: the clock again, then this window to Rust when
   *  the tile showed any frame. */
  async tick(): Promise<void> {
    await this.sync()
    const t = this.take()
    if (t.received === null && t.drawn === null) return
    await this.deps.report(t)
  }
}

export function selfViewTimingOn(storage: Pick<Storage, 'getItem'> | null = typeof localStorage === 'undefined' ? null : localStorage): boolean {
  try {
    return storage?.getItem(SELF_VIEW_TIMING_KEY) === '1'
  } catch {
    // Storage this page can't read: the switch is off.
    return false
  }
}

function inApp(): boolean {
  return !isWebClient() && typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
}

const appDeps: TimingDeps = {
  now: () => performance.now(),
  sync: async (on) => {
    const v = await invoke<unknown>('voice_self_view_timing_sync', { on })
    return typeof v === 'number' ? v : 0
  },
  report: (t) => invoke('voice_self_view_timing_report', { report: t }),
  raf: (cb) => {
    requestAnimationFrame(cb)
  },
}

let timer: SelfViewTimer | null = null
let told = false

/** The page's timer while the switch is on (started on first use: the
 *  clock matched now and every TIMING_EVERY_MS), else null. Also tells Rust
 *  once per page that it is off, so a reload after turning it off stops the
 *  native line too. */
export function selfViewTimer(): SelfViewTimer | null {
  if (!inApp()) return null
  if (!selfViewTimingOn()) {
    if (!told) {
      told = true
      appDeps.sync(false).catch(() => {})
    }
    return null
  }
  if (timer) return timer
  const t = new SelfViewTimer(appDeps)
  timer = t
  const run = (): void => {
    t.tick().catch((err: unknown) => console.warn('[call] self-view timing:', err))
  }
  t.sync().catch((err: unknown) => console.warn('[call] self-view timing clock:', err))
  setInterval(run, TIMING_EVERY_MS)
  console.info(`[call] self-view timing on (${SELF_VIEW_TIMING_KEY}); lines in the ${PRODUCT_NAME} log every 10 s`)
  return t
}
