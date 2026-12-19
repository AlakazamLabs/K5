import { useCallback, useEffect, useRef, useState } from 'react'
import { useOnScreenRef } from '@/contexts/TabVisibilityContext'
import { daemonCliGet } from '@/lib/daemon-cli'
import { getDaemonWs, daemonWsBase } from '@/kessel/daemon-ws'
import {
  applyChatterFrame,
  chatterItemsFromSnapshot,
  mergeOlderOverlayItems,
  movedConversation,
  OVERLAY_PAGE_SIZE,
  OVERLAY_SEARCH_PAGE_SIZE,
  releaseOverlayWebSocket,
  type OverlayThreadItem,
  type OverlayWsFrame,
} from './overlayThread'
import type { ServerScope } from '@/kessel/server-scope'
import { openQueuedWebSocket } from '@/lib/grid-dial-queue'
import { jittered } from '@/lib/backoff'
import { onBackOnline, remakeAfterSleep } from '@/lib/back-online'
import { liveReplay } from '@/lib/live-replay'

/** Dialed again after this, doubling up to the most. */
const RECONNECT_MS = 1_000
const RECONNECT_MOST_MS = 30_000

export function useOverlayChatter(opts: {
  /** The server this room lives on (Home M1). */
  scope: ServerScope
  addr: string
  conversationId: string | null
  enabled: boolean
}): {
  items: OverlayThreadItem[]
  conversationId: string
  error: string | null
  hasMore: boolean
  loadOlder: () => Promise<void>
  /** Every older page, for the Chatter view's search (as the Thread's). */
  loadAll: () => Promise<void>
  loadingOlder: boolean
  /** The first page hasn't answered yet (the Thread view's Chatter panel). */
  loading: boolean
} {
  const { scope, addr, conversationId, enabled } = opts
  const [items, setItems] = useState<OverlayThreadItem[]>([])
  const [resolvedConv, setResolvedConv] = useState(conversationId ?? '')
  const [error, setError] = useState<string | null>(null)
  const [hasMore, setHasMore] = useState(false)
  const [loadingOlder, setLoadingOlder] = useState(false)
  // Waiting from the first render, so no "nothing yet" shows before the first page.
  const [loading, setLoading] = useState(() => enabled && !!addr.trim())
  const snapshotSeqRef = useRef(0)
  /** Bumped when the Thread moved to another conversation key (Codex/Hermes
   *  adoption): re-read and re-subscribe on the new one. */
  const [epoch, setEpoch] = useState(0)
  /** Of one Chatter (another one starts empty): how often in a row it was lost
   *  or didn't start, and how far a read of the server has brought it. What
   *  comes live may have others missing before it. */
  const lineRef = useRef({ of: '', lost: 0, readTo: null as number | null })
  const itemsRef = useRef(items)
  const hasMoreRef = useRef(false)
  const loadingOlderRef = useRef(false)
  const addrRef = useRef(addr)
  const onScreenRef = useOnScreenRef()
  itemsRef.current = items
  hasMoreRef.current = hasMore
  loadingOlderRef.current = loadingOlder
  addrRef.current = addr

  useEffect(() => {
    if (!enabled || !addr.trim()) {
      setItems([])
      setError(null)
      setHasMore(false)
      setLoadingOlder(false)
      setLoading(false)
      // Opened again it starts empty, as another one does.
      lineRef.current = { of: '', lost: 0, readTo: null }
      return
    }
    let cancelled = false
    const gone = new AbortController()
    let ws: WebSocket | null = null
    let retry: ReturnType<typeof setTimeout> | null = null
    const of = `${scope.hostKey} ${addr} ${conversationId ?? ''}`
    if (lineRef.current.of !== of) lineRef.current = { of, lost: 0, readTo: null }
    const line = lineRef.current
    const live = liveReplay<OverlayThreadItem>()
    /** All over: read, dial, and read again as it opens. What is here stays. */
    const again = (ms: number): void => {
      if (cancelled || retry !== null) return
      retry = setTimeout(() => setEpoch((e) => e + 1), ms)
    }
    const lost = (): void => {
      // `error` and `close` of one line are one loss.
      if (cancelled || retry !== null) return
      again(jittered(Math.min(RECONNECT_MS * 2 ** line.lost, RECONNECT_MOST_MS)))
      line.lost += 1
    }
    /** The same now, whatever it waits for. */
    const restart = (): void => {
      if (retry !== null) clearTimeout(retry)
      retry = null
      line.lost = 0
      again(0)
    }

    /** The newest page, into what is here, unless so much was missed that it
     *  doesn't reach back to the last one. */
    async function read(): Promise<string | null> {
      const since = live.read()
      try {
        const raw = await daemonCliGet<unknown>(scope, 'chatter', { addr, limit: OVERLAY_PAGE_SIZE })
        if (cancelled) return null
        const snap = chatterItemsFromSnapshot(raw)
        const now = since()
        const seqs = snap.items.map((it) => it.seq)
        const meets = line.readTo !== null && (!snap.has_more || Math.min(...seqs) <= line.readTo)
        line.readTo = Math.max(0, ...seqs)
        // One that came live meanwhile may be newer (read whole, the rows may
        // have been numbered again).
        snapshotSeqRef.current = meets ? Math.max(snapshotSeqRef.current, line.readTo) : line.readTo
        setItems((prev) => now(meets ? snap.items.reduce((list, it) => applyChatterFrame(list, { ...it, collection: 'chatter' }, Number.NEGATIVE_INFINITY), prev) : snap.items))
        if (!meets) setHasMore(snap.has_more)
        setError(null)
        setLoading(false)
        return snap.conversation_id || conversationId || ''
      } finally {
        since()
      }
    }

    async function boot(): Promise<void> {
      if (line.readTo === null) setLoading(true)
      try {
        const conv = await read()
        if (conv === null) return
        setResolvedConv(conv)
        if (!conv) return

        const creds = await getDaemonWs(scope)
        if (cancelled) return
        const url = `${daemonWsBase(creds)}/cli/overlay/events?conversation=${encodeURIComponent(conv)}&token=${encodeURIComponent(creds.token)}`
        // MS70: through the per-server dial queue.
        ws = await openQueuedWebSocket(scope, url, { signal: gone.signal, background: () => !onScreenRef.current })
        if (cancelled) {
          releaseOverlayWebSocket(ws)
          ws = null
          return
        }
        const opened = (): void => {
          // Written between the read and now: nobody sent it here.
          read().then(
            () => { line.lost = 0 },
            (e: unknown) => {
              console.warn('[chatter] read on open:', e)
              lost()
            },
          )
        }
        if (ws.readyState === 1) opened()
        else ws.onopen = opened
        ws.onclose = lost
        // WebKit can fire error without a following close.
        ws.onerror = lost
        ws.onmessage = (ev) => {
          const rawFrame = typeof ev.data === 'string' ? ev.data : null
          if (!rawFrame) return
          let frame: OverlayWsFrame
          try {
            frame = JSON.parse(rawFrame) as OverlayWsFrame
          } catch {
            return
          }
          if (movedConversation(frame)) {
            // Its rows were numbered again: read whole.
            line.readTo = null
            restart()
            return
          }
          const floor = snapshotSeqRef.current
          const change = (list: OverlayThreadItem[]): OverlayThreadItem[] => applyChatterFrame(list, frame, floor)
          live.note(change)
          setItems(change)
          if (frame.collection === 'chatter' && typeof frame.seq === 'number' && Number.isFinite(frame.seq)) {
            snapshotSeqRef.current = Math.max(snapshotSeqRef.current, frame.seq)
          }
        }
      } catch (e) {
        if (cancelled) return
        // What is here stays; only a Chatter that never loaded says why.
        if (line.readTo === null) {
          setError(e instanceof Error ? e.message : String(e))
          setLoading(false)
        }
        lost()
      }
    }

    void boot()
    // The computer woke up, or is online again: nobody waits out a pause, a
    // line that is closing (the queue gave it up just now), or an answer that
    // was on its way before.
    const offBackOnline = onBackOnline(() => {
      if (retry !== null || (ws ? ws.readyState > 1 : scope.isRemote)) restart()
    })
    const offRemake = remakeAfterSleep({ line: () => (scope.isRemote ? ws : null), background: () => !onScreenRef.current, remake: restart })
    return () => {
      cancelled = true
      offBackOnline()
      offRemake()
      gone.abort()
      if (retry !== null) clearTimeout(retry)
      if (ws) {
        ws.onclose = null
        releaseOverlayWebSocket(ws)
      }
    }
  }, [scope, addr, conversationId, enabled, epoch])

  const loadOlder = useCallback(async () => {
    if (!addr.trim() || !hasMoreRef.current || loadingOlderRef.current) return
    const current = itemsRef.current
    if (current.length === 0) return
    const minSeq = current.reduce((m, it) => (it.seq < m ? it.seq : m), Number.POSITIVE_INFINITY)
    if (!Number.isFinite(minSeq)) return
    const requestedAddr = addr
    loadingOlderRef.current = true
    setLoadingOlder(true)
    try {
      const raw = await daemonCliGet<unknown>(scope, 'chatter', {
        addr,
        limit: OVERLAY_PAGE_SIZE,
        before_seq: minSeq,
      })
      if (addrRef.current !== requestedAddr) return
      const snap = chatterItemsFromSnapshot(raw)
      setHasMore(snap.has_more)
      setItems((prev) => mergeOlderOverlayItems(prev, snap.items))
    } catch (e) {
      if (addrRef.current === requestedAddr) {
        setError(e instanceof Error ? e.message : String(e))
      }
    } finally {
      loadingOlderRef.current = false
      setLoadingOlder(false)
    }
  }, [scope, addr])

  // Search reads the whole mailbox once (useThreadSearchPane), in big pages.
  const loadAll = useCallback(async () => {
    if (!addr.trim() || !hasMoreRef.current || loadingOlderRef.current) return
    const first = itemsRef.current
    if (first.length === 0) return
    let before = first.reduce((m, it) => (it.seq < m ? it.seq : m), Number.POSITIVE_INFINITY)
    if (!Number.isFinite(before)) return
    const requestedAddr = addr
    loadingOlderRef.current = true
    setLoadingOlder(true)
    try {
      while (addrRef.current === requestedAddr && hasMoreRef.current) {
        const raw = await daemonCliGet<unknown>(scope, 'chatter', {
          addr,
          limit: OVERLAY_SEARCH_PAGE_SIZE,
          before_seq: before,
        })
        if (addrRef.current !== requestedAddr) return
        const snap = chatterItemsFromSnapshot(raw)
        hasMoreRef.current = snap.has_more
        setHasMore(snap.has_more)
        setItems((prev) => mergeOlderOverlayItems(prev, snap.items))
        const next = snap.items.reduce((m, it) => (it.seq < m ? it.seq : m), Number.POSITIVE_INFINITY)
        if (!Number.isFinite(next) || next >= before) break
        before = next
      }
    } catch (e) {
      if (addrRef.current === requestedAddr) {
        setError(e instanceof Error ? e.message : String(e))
      }
    } finally {
      loadingOlderRef.current = false
      setLoadingOlder(false)
    }
  }, [scope, addr])

  return { items, conversationId: resolvedConv, error, hasMore, loadOlder, loadAll, loadingOlder, loading }
}
