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

import { create } from 'zustand'
import { useEffect } from 'react'
import type { ServerScope } from '@/kessel/server-scope'
import { onAppHello, onNotifyPrefsChanged } from '@/stores/session-events'
import { useToastStore } from '@/stores/toast'
import { fetchNotifyPrefs, setMyAgent, type NotifyPrefs } from '@/components/Settings/sections/notify-api'

export const NOTIFY_SOUND_FEATURE = 'notify-sound-v1'

interface Entry {
  scope: ServerScope
  refs: number
  unsubs: Array<() => void>
  /** Only the newest read or write lands. */
  generation: number
  reading: Promise<void> | null
}

const entries = new Map<string, Entry>()

const useStore = create<{ prefs: Readonly<Record<string, NotifyPrefs>> }>(() => ({ prefs: {} }))

function put(scopeId: string, prefs: NotifyPrefs | null): void {
  useStore.setState((s) => {
    const { [scopeId]: _old, ...rest } = s.prefs
    return { prefs: prefs ? { ...rest, [scopeId]: prefs } : rest }
  })
}

function read(e: Entry): Promise<void> {
  if (!e.scope.serverSupports(NOTIFY_SOUND_FEATURE)) return Promise.resolve()
  const gen = ++e.generation
  const done = fetchNotifyPrefs(e.scope)
    .then(
      (p) => {
        if (gen === e.generation) put(e.scope.id, p)
      },
      (err: unknown) => {
        // Kept: the last copy. The next hello or change reads it again.
        console.warn('[my-sounds] read failed:', err)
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
    const made: Entry = { scope, refs: 0, unsubs: [], generation: 0, reading: null }
    made.unsubs = [onAppHello(scope, () => void read(made)), onNotifyPrefsChanged(scope, () => void read(made))]
    entries.set(scope.id, made)
    e = made
    void read(made)
  } else if (!mySounds(scope.id) && !e.reading) {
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
    for (const off of mine.unsubs) off()
    entries.delete(mine.scope.id)
    // The next login on this server is maybe not this person.
    put(mine.scope.id, null)
  }
}

/** Your choices on a server, or null: an older one, or not read. */
export function mySounds(scopeId: string): NotifyPrefs | null {
  return useStore.getState().prefs[scopeId] ?? null
}

/** Your choices on the window's own server (`primaryScope().id`). */
export function windowSounds(): NotifyPrefs | null {
  return mySounds('primary')
}

/** Run `fn` once your choices on that server are known: now, or after the
 *  read in flight, so an agent you turned off never rings meanwhile. A read
 *  that fails still runs it (the shared default then decides). */
export function whenMySoundsKnown(scopeId: string, fn: () => void): void {
  const e = entries.get(scopeId)
  if (!e || mySounds(scopeId) || !e.scope.serverSupports(NOTIFY_SOUND_FEATURE)) {
    fn()
    return
  }
  void (e.reading ?? read(e)).then(fn)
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
    if (current()) put(scope.id, next)
  } catch (err) {
    if (current()) put(scope.id, before)
    const why = err instanceof Error ? err.message : String(err)
    useToastStore.getState().addToast(`Couldn’t change this agent’s sound: ${why}`, 'error')
  }
}

/** Tests: forget every server. */
export function __resetMySoundsForTests(): void {
  for (const e of entries.values()) for (const off of e.unsubs) off()
  entries.clear()
  useStore.setState({ prefs: {} })
}
