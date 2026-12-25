/**
 * The last picture of one Browser page, taken ahead of a drag.
 *
 * Desktop mode asks for one when the pointer comes over a window's title
 * bar or presses it (`BROWSER_PREFETCH`), so a drag that starts has its
 * picture ready (or on the way) and the window moves sooner. The freeze
 * takes it once. It is dropped when the pointer leaves the title bar with
 * no drag or a drag ends without taking it (`BROWSER_PREFETCH_DROP`), on
 * any navigation (an address change inside the page too), and when the
 * page hides; a picture too old, of another size or of another address is never
 * used, and one nobody took is let go once it is too old.
 */
import type { FrozenFrame } from './browserFreeze'

/** Sent to a page's dock (`[data-browser-live]`) to take a picture ahead. */
export const BROWSER_PREFETCH = 'k5:browser-prefetch'
/** Sent to a page's dock to let that picture go. */
export const BROWSER_PREFETCH_DROP = 'k5:browser-prefetch-drop'

/** A picture older than this is not used (the page may have changed). */
export const STILL_FRESH_MS = 1500

interface Held {
  at: number
  key: string
  frame: Promise<FrozenFrame | null>
}

export class StillCache {
  private held: Held | null = null
  /** Lets a picture nobody took go once it is too old to be used. */
  private evict: ReturnType<typeof setTimeout> | null = null

  constructor(
    private readonly take: () => Promise<FrozenFrame | null>,
    private readonly now: () => number = () => performance.now(),
  ) {}

  private fresh(held: Held, key: string): boolean {
    return held.key === key && this.now() - held.at < STILL_FRESH_MS
  }

  /** Take a picture ahead of the page at `key` (its address), unless a
   *  fresh one is held or on the way. */
  prefetch(key: string): void {
    if (this.held && this.fresh(this.held, key)) return
    this.drop()
    this.held = { at: this.now(), key, frame: this.take().catch(() => null) }
    this.evict = setTimeout(() => this.drop(), STILL_FRESH_MS)
  }

  private clearEvict(): void {
    if (this.evict !== null) clearTimeout(this.evict)
    this.evict = null
  }

  /** The held picture if it is fresh, of `key` and of `size`, else a new
   *  one. The caller owns what it gets. */
  snapshot(size: { width: number; height: number } | null, key: string): Promise<FrozenFrame | null> {
    const held = this.held
    this.held = null
    this.clearEvict()
    if (!held || !this.fresh(held, key)) {
      if (held) void held.frame.then((f) => f?.release())
      return this.take()
    }
    return held.frame.then((f) => {
      if (f && size && Math.abs(f.width - size.width) < 1 && Math.abs(f.height - size.height) < 1) return f
      f?.release()
      return this.take()
    })
  }

  /** Let go of the held picture (navigation, hidden, unmount). */
  drop(): void {
    const held = this.held
    this.held = null
    this.clearEvict()
    if (held) void held.frame.then((f) => f?.release())
  }
}
