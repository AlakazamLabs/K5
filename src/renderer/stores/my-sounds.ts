// Your own desktop sounds on each server this window is connected to
// (0.47.7): which agents make a sound for you, what for, and which sound.
// The server keeps them with your login (`notify/prefs`, your own record
// only), so they follow you to another computer; this is the copy the chime
// (`lib/completion-sound`) and the bells read, one per server scope.
//
// - Read when a server's first reader attaches, on every app-socket hello,
//   and on `notify_prefs_changed`.
// - The owner at the server's own computer (no login) has one record there
//   too, shared with the logins marked "This is me".
// - A server without `notify-sound-v1` has no copy: its sound stays the
//   shared switch per workspace.
// - A copy is one server's. When the window moves to another server
//   (`resetMySounds`) it goes, and so does any answer still on its way.
// - A read that fails keeps the copy there is and is tried again by itself.
//   With no copy yet, an agent's sound is left out that once: a muted agent
//   that rings is worse than one missed sound.

import { create } from 'zustand'
import { useEffect } from 'react'
import type { ServerScope } from '@/kessel/server-scope'
import { onAppHello, onNotifyPrefsChanged } from '@/stores/session-events'
import { useToastStore } from '@/stores/toast'
import { onSavedHostSessionChange } from '@/lib/connect-host-hooks'
import { errorMessage, httpCodeOf, httpStatusOf } from '@/lib/daemon-http-error'
import { fetchNotifyPrefs, setMyAgent, type NotifyPrefs } from '@/components/Settings/sections/notify-api'

export const NOTIFY_SOUND_FEATURE = 'notify-sound-v1'

interface Entry {
  scope: ServerScope
  refs: number
  unsubs: Array<() => void>
  /** Only the newest read or write lands. */
  generation: number
  reading: Promise<void> | null
  /** Bumped when the window's server changed: whoever waits is let go. */
  server: number
  /** This login can't have choices there (the server said so for good): the
   *  shared default decides, as on an older server. */
  none: boolean
  failures: number
  retry: ReturnType<typeof setTimeout> | null
}

/** A failed read is tried again after 5 s, then 10, 20 … at most a minute. */
export const RETRY_FIRST_MS = 5_000
export const RETRY_MAX_MS = 60_000

const entries = new Map<string, Entry>()

const useStore = create<{ prefs: Readonly<Record<string, NotifyPrefs>> }>(() => ({ prefs: {} }))

function put(scopeId: string, prefs: NotifyPrefs | null): void {
  useStore.setState((s) => {
    const { [scopeId]: _old, ...rest } = s.prefs
    return { prefs: prefs ? { ...rest, [scopeId]: prefs } : rest }
  })
}

function supported(e: Entry): boolean {
  return e.scope.serverSupports(NOTIFY_SOUND_FEATURE)
}

function stopRetry(e: Entry): void {
  if (e.retry) clearTimeout(e.retry)
  e.retry = null
}

/** The server's answer for this person, however it came. */
function landed(e: Entry, prefs: NotifyPrefs): void {
  stopRetry(e)
  e.failures = 0
  put(e.scope.id, prefs)
}

/** The only two refusals that no retry changes, where nobody can have muted
 *  anything: the server itself says it has no such route (a 404 alone may be
 *  the relay's, while the server is away), or the login's name is reserved.
 *  Everything else passes: signed out, signing in again, a timeout, a 5xx. */
function neverAnswers(err: unknown): boolean {
  const status = httpStatusOf(err)
  if (status === 403) return httpCodeOf(err) === 'reserved_login'
  // To the owner and to a login, in that order.
  return status === 404 && /route not found|route_unclassified/.test(errorMessage(err))
}

function read(e: Entry): Promise<void> {
  stopRetry(e)
  e.none = false
  const gen = ++e.generation
  if (!supported(e)) {
    e.reading = null
    if (mySounds(e.scope.id)) put(e.scope.id, null)
    return Promise.resolve()
  }
  const done = fetchNotifyPrefs(e.scope)
    .then(
      (p) => {
        if (gen === e.generation) landed(e, p)
      },
      (err: unknown) => {
        if (gen !== e.generation) return
        if (neverAnswers(err)) {
          e.none = true
          put(e.scope.id, null)
          return
        }
        console.warn('[my-sounds] read failed, trying again:', err)
        e.retry = setTimeout(() => void read(e), Math.min(RETRY_MAX_MS, RETRY_FIRST_MS * 2 ** e.failures))
        e.failures += 1
      },
    )
    .finally(() => {
      if (e.reading === done) e.reading = null
    })
  e.reading = done
  return done
}

/** Keep `scope`'s copy fresh until the returned release runs. */
export function attachMySounds(scope: ServerScope): () => void {
  let e = entries.get(scope.id)
  if (!e) {
    const made: Entry = { scope, refs: 0, unsubs: [], generation: 0, reading: null, server: 0, none: false, failures: 0, retry: null }
    made.unsubs = [onAppHello(scope, () => void read(made)), onNotifyPrefsChanged(scope, () => void read(made))]
    entries.set(scope.id, made)
    e = made
    void read(made)
  } else if (!mySounds(scope.id) && !e.reading && !e.none) {
    // Not read yet: the server's features weren't known, or it failed.
    void read(e)
  }
  const mine = e
  mine.refs += 1
  let released = false
  return () => {
    if (released) return
    released = true
    mine.refs -= 1
    if (mine.refs > 0) return
    mine.generation += 1
    stopRetry(mine)
    for (const off of mine.unsubs) off()
    entries.delete(mine.scope.id)
    // The next login on this server is maybe not this person.
    put(mine.scope.id, null)
  }
}

/** The window moves to another server, signs in again (`active-agents`'
 *  host-switch reset), or a pinned remote host's session changes: drop the
 *  previous login's copy and in-flight answers, then read the new one. */
export function resetMySounds(scope: Pick<ServerScope, 'id'>): void {
  const e = entries.get(scope.id)
  if (!e) return
  e.server += 1
  e.failures = 0
  put(scope.id, null)
  void read(e)
}

/** A pinned remote server signs out, is removed, or holds a restricted
 *  session: drop the prior login's copy and in-flight work without firing a
 *  read that would fail. */
function clearMySounds(scopeId: string): void {
  const e = entries.get(scopeId)
  if (!e) return
  e.server += 1
  e.generation += 1
  e.failures = 0
  e.none = false
  e.reading = null
  stopRetry(e)
  put(scopeId, null)
}

onSavedHostSessionChange(({ hostKey, signedIn }) => {
  const id = `host:${hostKey}`
  if (signedIn) resetMySounds({ id })
  else clearMySounds(id)
})

/** Your choices on a server, or null: an older one, or not read. */
export function mySounds(scopeId: string): NotifyPrefs | null {
  return useStore.getState().prefs[scopeId] ?? null
}

/** Your choices on the window's own server (`primaryScope().id`). */
export function windowSounds(): NotifyPrefs | null {
  return mySounds('primary')
}

/** Run `fn` with your choices on that server: now, or after the read in
 *  flight, so an agent you turned off never rings meanwhile. `null`: there are
 *  none (an older server), so the shared default decides. Not run at all when
 *  they can't be read (the read goes on trying), or when the window has moved
 *  to another server or the room closed meanwhile. */
export function whenMySoundsKnown(scopeId: string, fn: (mine: NotifyPrefs | null) => void): void {
  const e = entries.get(scopeId)
  if (!e || e.none || !supported(e)) return fn(null)
  const known = mySounds(scopeId)
  if (known) return fn(known)
  void waitForRead(e).then((mine) => {
    if (mine !== undefined) fn(mine)
  })
}

/** `undefined`: not known, or no longer asked. */
async function waitForRead(e: Entry): Promise<NotifyPrefs | null | undefined> {
  const server = e.server
  // A newer read (the choices changed meanwhile) replaces the one waited for.
  for (let next: Promise<void> | null = e.reading ?? read(e); next; next = e.reading) {
    await next
    if (entries.get(e.scope.id) !== e || e.server !== server) return undefined
    const now = mySounds(e.scope.id)
    if (now || e.none) return now
  }
  return undefined
}

/** React: your choices on `scope`'s server, kept fresh while mounted. */
export function useMySounds(scope: ServerScope): NotifyPrefs | null {
  useEffect(() => attachMySounds(scope), [scope])
  return useStore((s) => s.prefs[scope.id] ?? null)
}

/** Does this agent make a sound for you there? null: not known (an older
 *  server, or not read yet). An agent the server hasn't listed to us yet
 *  follows your choice for all, else the shared default. */
export function agentSoundOn(prefs: NotifyPrefs | null, projectId: string): boolean | null {
  if (!prefs?.sound) return null
  const row = prefs.workspaces.find((w) => w.projectId === projectId)
  return row?.sound ?? prefs.sound.all ?? prefs.sound.shared.on
}

/** Turn one agent's sound on or off for you. Shows at once; a refusal puts it
 *  back and says why. */
export async function setAgentSound(scope: ServerScope, projectId: string, on: boolean): Promise<void> {
  const before = mySounds(scope.id)
  const e = entries.get(scope.id)
  // A read or retry in flight is older than this choice: stop the retry and
  // drop any read, and read again only if the write fails.
  const unread = !before || e?.reading != null || e?.retry != null
  if (e) stopRetry(e)
  const gen = e ? ++e.generation : 0
  const current = (): boolean => e !== undefined && entries.get(scope.id) === e && e.generation === gen
  if (before) {
    put(scope.id, {
      ...before,
      workspaces: before.workspaces.map((w) => (w.projectId === projectId ? { ...w, sound: on, soundSource: 'user' as const } : w)),
    })
  }
  try {
    const next = await setMyAgent(projectId, { sound: on }, scope)
    if (e && current()) landed(e, next)
  } catch (err) {
    if (e && current()) {
      put(scope.id, before)
      if (unread) void read(e)
    }
    const why = err instanceof Error ? err.message : String(err)
    useToastStore.getState().addToast(`Couldn’t change this agent’s sound: ${why}`, 'error')
  }
}

/** Tests: forget every server. */
export function __resetMySoundsForTests(): void {
  for (const e of entries.values()) {
    stopRetry(e)
    e.generation += 1
    for (const off of e.unsubs) off()
  }
  entries.clear()
  useStore.setState({ prefs: {} })
}
