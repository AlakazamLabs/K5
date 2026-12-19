// Says that the network is there again: the browser's `online`, or the computer woke up. Whoever waits to dial again does
// it now, and a line to a server elsewhere that was being made before that is dead and is made again. A line that is open
// stays, but for one case: after a real sleep one to a server elsewhere may have been given up over there, and nothing
// here would ever say so (`remakeAfterSleep`).
//
// Waking has no event in a webview, but two clocks tell: the one on the wall goes on while the computer sleeps, and the
// page's own (`performance.now`) stands still. A window whose timers are held back (hidden, another app in front, a
// busy computer) is no sleep: both go on. Where the page's clock goes on through a sleep as well (Windows), only
// `online` says it.

import { onDialOrder } from '@/lib/dial-order'

type Listener = (slept: boolean) => void
const listeners = new Set<Listener>()
const BEAT_MS = 5_000
const SLEPT_MS = 30_000
/** Lines that aren't on screen are made anew within this, not all at once. */
export const REMAKE_FROM_MS = 1_000
export const REMAKE_WITHIN_MS = 5_000

/** Told in the order they came: the queue (grid-dial-queue.ts) first, which closes what hangs. */
export function onBackOnline(listener: Listener): () => void {
  listeners.add(listener)
  return () => void listeners.delete(listener)
}

/** `slept`: the computer did, for real. Else only the network was away. */
export function backOnline(slept = false): void {
  for (const listener of [...listeners]) listener(slept)
}

/** After a real sleep `remake` is called for an open line to a server elsewhere: at once for what is on screen, for the
 *  rest within a few seconds, or as it comes on screen. Not for one that was made after the sleep. */
export function remakeAfterSleep(of: {
  line: () => WebSocket | null
  background: () => boolean
  remake: () => void
}): () => void {
  let drop = (): void => {}
  const off = onBackOnline((slept) => {
    const old = of.line()
    if (!slept || !old || old.readyState !== 1) return
    drop()
    const go = (): void => {
      drop()
      if (of.line() === old && old.readyState === 1) of.remake()
    }
    if (!of.background()) return go()
    const timer = setTimeout(go, REMAKE_FROM_MS + Math.random() * (REMAKE_WITHIN_MS - REMAKE_FROM_MS))
    const offOrder = onDialOrder(() => { if (!of.background()) go() })
    drop = () => {
      clearTimeout(timer)
      offOrder()
    }
  })
  return () => {
    off()
    drop()
  }
}

/** Once, as the app starts. Returns the stop. */
export function watchBackOnline(doc: Document = document, win: Window = window): () => void {
  const ahead = (): number => Date.now() - performance.now()
  let last = ahead()
  const slept = (): boolean => {
    const now = ahead()
    const yes = now - last > SLEPT_MS
    last = now
    return yes
  }
  const beat = (): void => { if (slept()) backOnline(true) }
  const online = (): void => backOnline(slept())
  const timer = setInterval(beat, BEAT_MS)
  doc.addEventListener('visibilitychange', beat)
  win.addEventListener('online', online)
  return () => {
    clearInterval(timer)
    doc.removeEventListener('visibilitychange', beat)
    win.removeEventListener('online', online)
  }
}
