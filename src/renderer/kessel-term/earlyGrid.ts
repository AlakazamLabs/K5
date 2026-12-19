// A head start for a chat that opens on a server elsewhere. Its terminal needs three trips one after the other: the
// ensure, the spawn, the socket. The socket can be dialed beside the first two, to the session the server last said it
// runs for that agent (stores/live-chat-sessions.ts).
//
// Until the spawn has answered, nobody knows that this is the agent's session. So the socket is nobody's: it only
// collects what comes. The pane doesn't show it, takes no key for it, and doesn't know its phase. The spawn named the
// same session: the pane takes it, and reads what was collected. Anything else (another session, a refusal, an error,
// the pane gone, too long): closed, and the pane goes on as if this had never been.
//
// Connecting starts nothing on the server and keeps nothing awake.
import type { ServerScope } from '@/kessel/server-scope'
import { daemonWsBase, getDaemonWs } from '@/kessel/daemon-ws'
import { onBackOnline } from '@/lib/back-online'
import { openQueuedGridWebSocket } from '@/lib/grid-dial-queue'

/** Longer than this and the spawn is in trouble. */
const KEEP_MS = 8_000
/** The pane acknowledges frames, and nobody does here: the server stops sending long before this. */
const MOST_FRAMES = 200
/** The server has no such session, or it has just ended. From the start: a title can hold the same words. */
const ENDED = /^\s*\{\s*"event"\s*:\s*"(error|child_exit)"/

export interface EarlyGrid {
  /** The spawn named `sessionId`: the open socket, its handlers gone, and what it has received; or null (dial as
   *  always). To one dial only: one that was taken back meanwhile (`signal`) leaves it to the next. */
  take(sessionId: string, signal: AbortSignal): Promise<{ ws: WebSocket; frames: MessageEvent[] } | null>
  /** Not needed. Harmless after `take`. */
  drop(): void
}

/** `over`: taken or dropped, and nothing of it is kept here; whoever holds it can forget it. */
export function openEarlyGrid(scope: ServerScope, sessionId: string, background: () => boolean, over: () => void): EarlyGrid {
  const gone = new AbortController()
  const frames: MessageEvent[] = []
  let socket: WebSocket | null = null
  let done = false
  /** The socket is nobody's again, and the caller's. */
  const finish = (): WebSocket | null => {
    done = true
    clearTimeout(tooLong)
    offBackOnline()
    const ws = socket
    socket = null
    if (ws) ws.onmessage = ws.onerror = ws.onclose = null
    over()
    return ws
  }
  const drop = (): void => {
    if (done) return
    const ws = finish()
    frames.length = 0
    gone.abort()
    ws?.close()
  }
  const tooLong = setTimeout(drop, KEEP_MS)
  // The timer stands still while the computer sleeps, and the line may be dead after it.
  const offBackOnline = onBackOnline((slept) => { if (slept) drop() })
  const opened = (async (): Promise<void> => {
    try {
      const creds = await getDaemonWs(scope)
      const ws = await openQueuedGridWebSocket(scope, `${daemonWsBase(creds)}/cli/sessions/grid?session=${sessionId}&token=${creds.token}&proto=k1`, { signal: gone.signal, background })
      if (done) {
        ws.close()
        return
      }
      socket = ws
      ws.onmessage = (e) => {
        frames.push(e)
        if (frames.length > MOST_FRAMES || (typeof e.data === 'string' && ENDED.test(e.data.slice(0, 200)))) drop()
      }
      ws.onerror = ws.onclose = drop
    } catch {
      drop()
    }
  })()
  return {
    take: async (confirmed, signal) => {
      if (confirmed === sessionId) await opened
      if (done || signal.aborted) return null
      if (confirmed !== sessionId || socket?.readyState !== WebSocket.OPEN) {
        drop()
        return null
      }
      return { ws: finish()!, frames: frames.splice(0) }
    },
    drop,
  }
}
