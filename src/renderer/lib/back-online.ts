// Says that the network is there again: the browser's `online`, or the computer woke up. Lines that were up or being
// made before that are dead, and nobody told them: whoever holds one makes a new one now.
//
// Waking has no event in a webview. A beat that comes far too late says it: timers stand still while the computer
// sleeps. A hidden window's beats come late as well, so there it waits until the window is seen again.

const listeners = new Set<() => void>()
const BEAT_MS = 5_000
const SLEPT_MS = 60_000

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
  // The wall clock: the other one stands still with the computer.
  let last = Date.now()
  let slept = false
  const tell = (): void => {
    if (!slept || doc.visibilityState !== 'visible') return
    slept = false
    backOnline()
  }
  const beat = (): void => {
    const now = Date.now()
    if (now - last > SLEPT_MS) slept = true
    last = now
    tell()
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
