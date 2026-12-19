// Coalesced write of `lastActiveProjectId` / `lastActiveWorkspaceId`
// (agent-switch-hotkey-speed-2026-12-05, fix F1).
//
// Every workspace switch used to POST `settings/update` with the two ids
// at once. On the daemon that write runs the whole settings-update
// pipeline and then emits `sync:settings`, and every local window answers
// `sync:settings` with three settings GETs (settings store, panels,
// sidebar) plus a settings-store re-render. All of it landed in the same
// few hundred ms as the new agent's chat attach (ensure-pinned-chat,
// v2 spawn, grid-WS snapshot), on the same daemon.
//
// The ids only matter for the next launch's restore, so the write now
// trails the LAST switch by `LAST_ACTIVE_PERSIST_DELAY_MS`: hopping
// A → B → C writes C once, after the hops settle, and a hop back to the
// ids already on disk writes nothing. `flushLastActivePersist` sends a
// pending write at once (window close); `cancelLastActivePersist` drops
// it (host switch: the write would land on the NEW host).

import { settingsUpdate } from '@/lib/daemon-settings'
import { activeHostKey, useConnectHostStore } from '@/stores/connect-host'

export const LAST_ACTIVE_PERSIST_DELAY_MS = 1500

interface LastActive {
  projectId: string
  workspaceId: string | null
}

let pending: LastActive | null = null
let timer: ReturnType<typeof setTimeout> | null = null
/** What this window last sent (or null: unknown, e.g. after a host switch). */
let lastSent: LastActive | null = null

function same(a: LastActive | null, b: LastActive | null): boolean {
  return a !== null && b !== null && a.projectId === b.projectId && a.workspaceId === b.workspaceId
}

/** What is on its way. */
let sending: Promise<void> = Promise.resolve()

function send(leaving: boolean): Promise<void> {
  if (timer !== null) {
    clearTimeout(timer)
    timer = null
  }
  const next = pending
  pending = null
  if (next === null || same(next, lastSent)) return sending
  lastSent = next
  // Never to a server this window has moved to meanwhile: a write that has to be tried again asks first.
  const host = activeHostKey(useConnectHostStore.getState().activeHost)
  sending = settingsUpdate(
    { lastActiveProjectId: next.projectId, lastActiveWorkspaceId: next.workspaceId },
    { keepalive: leaving, onlyIf: () => activeHostKey(useConnectHostStore.getState().activeHost) === host },
  ).then(() => undefined, (e: unknown) => {
    // Not sent: forget it so the next switch to these ids tries again.
    if (same(lastSent, next)) lastSent = null
    console.warn('[projects] lastActive persist failed:', e)
  })
  return sending
}

/** Schedule the write for this switch; replaces any write still waiting. */
export function scheduleLastActivePersist(projectId: string, workspaceId: string | null): void {
  pending = { projectId, workspaceId }
  if (timer !== null) clearTimeout(timer)
  timer = setTimeout(() => void send(false), LAST_ACTIVE_PERSIST_DELAY_MS)
}

/** The window is closing: send a waiting write now, in a request that outlives the page. Resolves when it (or one
 *  already on its way) is done, for a close that can wait; never rejects. */
export function flushLastActivePersist(): Promise<void> {
  return send(true)
}

/** For a close or quit that waits: the same, and at most a second (a server that doesn't answer). */
export async function lastActiveWritten(): Promise<void> {
  await Promise.race([flushLastActivePersist(), new Promise((r) => setTimeout(r, 1000))])
}

/** Drop a waiting write and forget what was sent (host switch). */
export function cancelLastActivePersist(): void {
  if (timer !== null) {
    clearTimeout(timer)
    timer = null
  }
  pending = null
  lastSent = null
  // One on its way to the server left behind is not this one's to wait for.
  sending = Promise.resolve()
}
