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
import { openQueuedGridWebSocket } from '@/lib/grid-dial-queue'

/** Longer than this and the spawn is in trouble. */
const KEEP_MS = 8_000
/** The pane acknowledges frames, and nobody does here: the server stops sending long before this. */
const MOST_FRAMES = 200

export interface EarlyGrid {
  /** The spawn named `sessionId`: the open socket and what it has received, or null (dial as always). Once. */
  take(sessionId: string): Promise<{ ws: WebSocket; frames: MessageEvent[] } | null>
  /** Not needed. Harmless after `take`. */
  drop(): void
}

export function openEarlyGrid(scope: ServerScope, sessionId: string, background: () => boolean): EarlyGrid {
  const gone = new AbortController()
  const frames: MessageEvent[] = []
  let socket: WebSocket | null = null
  let taken = false
  const drop = (): void => {
    if (taken || gone.signal.aborted) return
    clearTimeout(tooLong)
    gone.abort()
    if (!socket) return
    socket.onmessage = socket.onerror = socket.onclose = null
    socket.close()
  }
  const tooLong = setTimeout(drop, KEEP_MS)
  const opened = (async (): Promise<boolean> => {
    try {
      const creds = await getDaemonWs(scope)
      const ws = await openQueuedGridWebSocket(scope, `${daemonWsBase(creds)}/cli/sessions/grid?session=${sessionId}&token=${creds.token}&proto=k1`, { signal: gone.signal, background })
      if (gone.signal.aborted) {
        ws.close()
        return false
      }
      socket = ws
      ws.onmessage = (e) => {
        frames.push(e)
        // The server has no such session, or it has just ended.
        if (frames.length > MOST_FRAMES || (typeof e.data === 'string' && /"event":\s*"(error|child_exit)"/.test(e.data.slice(0, 200)))) drop()
      }
      ws.onerror = ws.onclose = drop
      return true
    } catch {
      drop()
      return false
    }
  })()
  return {
    take: async (confirmed) => {
      if (taken || confirmed !== sessionId) {
        drop()
        return null
      }
      if (!(await opened) || gone.signal.aborted || !socket || socket.readyState !== WebSocket.OPEN) {
        drop()
        return null
      }
      taken = true
      clearTimeout(tooLong)
      return { ws: socket, frames }
    },
    drop,
  }
}
