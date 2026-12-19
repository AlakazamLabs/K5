// Says that the network is there again: the browser's `online`, or the computer woke up. Lines to a server elsewhere that
// were up or being made before that are dead, and nobody told them: whoever holds one makes a new one now. (A line to
// this computer's own server outlives both.)
//
// Waking has no event in a webview, but two clocks tell: the one on the wall goes on while the computer sleeps, and the
// page's own (`performance.now`) stands still. A window whose timers are held back (hidden, another app in front, a
// busy computer) is no sleep: both go on. Where the page's clock goes on through a sleep as well (Windows), only
// `online` says it.

const listeners = new Set<() => void>()
const BEAT_MS = 5_000
const SLEPT_MS = 30_000

/** In the order they came: the queue (grid-dial-queue.ts) first, which closes what hangs. */
export function onBackOnline(listener: () => void): () => void {
  listeners.add(listener)
  return () => void listeners.delete(listener)
}

export function backOnline(): void {
  for (const listener of [...listeners]) listener()
}

/** Once, as the app starts. Returns the stop. */
export function watchBackOnline(doc: Document = document, win: Window = window): () => void {
  const ahead = (): number => Date.now() - performance.now()
  let last = ahead()
  const beat = (): void => {
    const now = ahead()
    const slept = now - last > SLEPT_MS
    last = now
    if (slept) backOnline()
  }
  const timer = setInterval(beat, BEAT_MS)
  doc.addEventListener('visibilitychange', beat)
  win.addEventListener('online', backOnline)
  return () => {
    clearInterval(timer)
    doc.removeEventListener('visibilitychange', beat)
    win.removeEventListener('online', backOnline)
  }
}
