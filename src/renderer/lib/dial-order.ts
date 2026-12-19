// Says that something came on screen: a socket that waits its turn may be first in line now (grid-dial-queue.ts). On
// its own, so that whoever knows what is on screen needs nothing of the network.

const listeners = new Set<() => void>()

export function onDialOrder(listener: () => void): () => void {
  listeners.add(listener)
  return () => void listeners.delete(listener)
}

export function dialOrderChanged(): void {
  for (const listener of listeners) listener()
}
