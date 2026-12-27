// The apps a person pinned in Desktop mode's App Bar.
//
// They belong to who is signed in: one list per server and name, for all of
// that server's workspaces. No server keeps a person's own settings yet, so
// they are kept on this computer, in one entry of its own; a server's field
// can take its place behind `useAppBarPins`, and an account's id the name's
// in `pinsOwner`. Nobody known (a web page that hasn't heard its name): the
// starting set, and nothing is kept.
//
// Whoever changed something has their own list from then on, an empty one
// too. A kind this version doesn't know stays in the list, unseen.

import { useCallback, useEffect, useMemo } from 'react'
import { create } from 'zustand'
import type { ServerScope } from '@/kessel/server-scope'
import { DESKTOP_KIND_ORDER, type DesktopKind } from '@/lib/desktop-mode/dock-model'
import { askSignedInAs, signedInAs, useWhoIsHere } from '@/lib/signed-in-as'
import { useConnectHostStore } from '@/stores/connect-host'

export const APP_BAR_PINS_KEY = 'k2.appBarPins.v1'

/** What is pinned until somebody changes it. */
export const STARTING_PINS: readonly DesktopKind[] = ['chat', 'terminal', 'browser', 'files']

type Lists = Readonly<Record<string, readonly string[]>>

/** Null: there is no storage to read. */
function read(): Lists | null {
  try {
    const raw = JSON.parse(localStorage.getItem(APP_BAR_PINS_KEY) ?? '{}') as unknown
    if (typeof raw !== 'object' || raw === null || Array.isArray(raw)) return {}
    const lists = Object.entries(raw).filter((e): e is [string, string[]] => Array.isArray(e[1]) && e[1].every((k) => typeof k === 'string'))
    return Object.fromEntries(lists.map(([owner, l]) => [owner, [...new Set(l)]]))
  } catch (err) {
    return err instanceof SyntaxError ? {} : null
  }
}

/** What storage had no room for: this window's, over what is stored. */
let unsaved: Lists = {}

export const useAppBarPinsStore = create<{ lists: Lists }>(() => ({ lists: read() ?? {} }))

// Another window changed them.
if (typeof window !== 'undefined') {
  window.addEventListener('storage', (e) => {
    if (e.key === APP_BAR_PINS_KEY || e.key === null) useAppBarPinsStore.setState({ lists: { ...read(), ...unsaved } })
  })
}

/** Whose pins these are, or null while nobody is known. */
export function pinsOwner(scope: Pick<ServerScope, 'isRemote' | 'connectHost' | 'hostKey'>): string | null {
  const name = signedInAs(scope)
  return name === null ? null : `${scope.isRemote ? scope.hostKey : 'local'}\n${name}`
}

/** Can this kind be pinned? Any other file is no app, only what is left. */
export const canPin = (kind: string): kind is DesktopKind => kind !== 'file' && (DESKTOP_KIND_ORDER as readonly string[]).includes(kind)

const listOf = (lists: Lists, owner: string): readonly string[] => (Object.hasOwn(lists, owner) ? lists[owner] : STARTING_PINS)

/** Pins `kind` at the end, or takes it out. */
export function setAppPinned(owner: string, kind: DesktopKind, on: boolean): void {
  // As they are now, another window's change included.
  const lists = { ...(read() ?? useAppBarPinsStore.getState().lists), ...unsaved }
  const rest = listOf(lists, owner).filter((k) => k !== kind)
  const next = { ...lists, [owner]: on ? [...rest, kind] : rest }
  try {
    localStorage.setItem(APP_BAR_PINS_KEY, JSON.stringify(next))
    unsaved = {}
  } catch {
    // No storage, or it is full: this window keeps them.
    unsaved = { ...unsaved, [owner]: next[owner] }
  }
  useAppBarPinsStore.setState({ lists: next })
}

/** The pins of whoever is signed in on `scope`'s server. `setPinned` is null
 *  while that isn't known. */
export function useAppBarPins(scope: ServerScope): { pins: readonly DesktopKind[]; setPinned: ((kind: DesktopKind, on: boolean) => void) | null } {
  const who = useWhoIsHere(scope)
  // The window's own scope is one object whose server changes in place.
  useConnectHostStore((s) => s.activeHost)
  const owner = pinsOwner(scope)
  useEffect(() => {
    if (owner === null) void askSignedInAs(scope)
  }, [scope, owner, who])
  const lists = useAppBarPinsStore((s) => s.lists)
  const pins = useMemo(() => (owner === null ? STARTING_PINS : listOf(lists, owner).filter(canPin)), [lists, owner])
  const set = useCallback((kind: DesktopKind, on: boolean) => owner !== null && setAppPinned(owner, kind, on), [owner])
  return { pins, setPinned: owner === null ? null : set }
}

/** Tests: as after a reload. */
export function reloadAppBarPinsForTests(): void {
  unsaved = {}
  useAppBarPinsStore.setState({ lists: read() ?? {} })
}
