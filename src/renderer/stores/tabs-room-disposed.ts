// Whether a tabs room is closed, and telling those who wait on it. A pinned
// room is closed once (its `dispose()`); the primary room never is.
//
//   - `onDisposed(fn)` runs `fn` at the START of the dispose, once. A
//     listener added after the room is closed runs at once, so nobody waits
//     on a room that is already gone. The returned function stops it.
//   - A listener that throws doesn't stop the dispose or the other
//     listeners; its error is reported.

export interface RoomDisposal {
  /** The room is closed (its dispose has begun). */
  isDisposed(): boolean
  /** Run `fn` when the room closes, or at once if it already has. */
  onDisposed(fn: () => void): () => void
}

export interface RoomDisposalControl extends RoomDisposal {
  /** Begin the dispose: false if it had begun already. Runs the listeners. */
  begin(): boolean
}

function run(fn: () => void): void {
  try {
    fn()
  } catch (err) {
    console.error('[tabs-room] a listener for the room closing failed', err)
  }
}

export function createRoomDisposal(): RoomDisposalControl {
  let disposed = false
  const listeners = new Set<() => void>()
  return {
    isDisposed: () => disposed,
    onDisposed(fn) {
      if (disposed) {
        run(fn)
        return () => {}
      }
      listeners.add(fn)
      return () => void listeners.delete(fn)
    },
    begin() {
      if (disposed) return false
      disposed = true
      const now = [...listeners]
      listeners.clear()
      for (const fn of now) run(fn)
      return true
    },
  }
}
