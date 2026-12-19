// Desktop mode: each client's own stacking. Which window is on top and
// which one has focus are never shared (the daemon's layout has no z): each
// window of the app keeps its own order, per server and workspace, in this
// computer's storage so a reload keeps it.
//
//   - Keys are the desktop store's (`${scope.id}|${layoutKey}`). The window's
//     own server is `primary` whichever server it is on, so its stacks are
//     stored under that server's host key, and a host switch drops them.
//
//   - `order` is bottom to top; the last id is on top.
//   - `raise` (a click, a dock click) puts a window on top here only.
//   - `openOnTop` is for a window this person opened: on top, focused.
//   - `arrive` is for a window someone else (another client) placed: just
//     below this client's focused window, so it never covers what this
//     person is working in and never takes their focus.
//   - Ids the layout no longer holds are dropped by `reconcile`.

import { create } from 'zustand'
import { onActiveHostChange, useConnectHostStore } from '@/stores/connect-host'
import { homeHostKey } from '@/lib/host-key'

const STORAGE_PREFIX = 'k2.desktop.stacking.v1:'
/** The window's own server's scope id (`primaryScope().id`). */
const PRIMARY = 'primary|'

/** Where a stack is stored: by server, never by the `primary` alias. */
function storageKey(key: string): string {
  if (!key.startsWith(PRIMARY)) return STORAGE_PREFIX + key
  return `${STORAGE_PREFIX}host:${homeHostKey(useConnectHostStore.getState().activeHost)}|${key.slice(PRIMARY.length)}`
}

export interface Stack {
  order: string[]
  focused: string | null
}

const EMPTY: Stack = { order: [], focused: null }

function read(key: string): Stack {
  try {
    const raw = globalThis.localStorage?.getItem(storageKey(key))
    if (!raw) return EMPTY
    const v = JSON.parse(raw) as Partial<Stack>
    const order = Array.isArray(v.order) ? v.order.filter((x): x is string => typeof x === 'string') : []
    return { order, focused: typeof v.focused === 'string' && order.includes(v.focused) ? v.focused : null }
  } catch {
    return EMPTY
  }
}

function write(key: string, s: Stack): void {
  try {
    globalThis.localStorage?.setItem(storageKey(key), JSON.stringify(s))
  } catch {
    /* blocked storage: this window only */
  }
}

function without(order: readonly string[], id: string): string[] {
  return order.filter((x) => x !== id)
}

/** Put `id` on top and focus it. */
export function raised(s: Stack, id: string): Stack {
  return { order: [...without(s.order, id), id], focused: id }
}

/** `id` just below the focused window (on top when nothing is focused, or
 *  when it is already known); focus doesn't move. */
export function arrived(s: Stack, id: string): Stack {
  if (s.order.includes(id)) return s
  const at = s.focused ? s.order.indexOf(s.focused) : -1
  if (at < 0) return { ...s, order: [...s.order, id] }
  return { ...s, order: [...s.order.slice(0, at), id, ...s.order.slice(at)] }
}

/** Only ids still on the desktop; unknown ones arrive (below focus). */
export function reconciled(s: Stack, live: readonly string[]): Stack {
  const keep = new Set(live)
  let next: Stack = { order: s.order.filter((x) => keep.has(x)), focused: s.focused && keep.has(s.focused) ? s.focused : null }
  for (const id of live) next = arrived(next, id)
  return next
}

function same(a: Stack, b: Stack): boolean {
  return a.focused === b.focused && a.order.length === b.order.length && a.order.every((x, i) => x === b.order[i])
}

interface StackingStore {
  stacks: Record<string, Stack>
  get: (key: string) => Stack
  raise: (key: string, id: string) => void
  openOnTop: (key: string, id: string) => void
  arrive: (key: string, id: string) => void
  reconcile: (key: string, live: readonly string[]) => void
  blur: (key: string) => void
}

export const useDesktopStackingStore = create<StackingStore>((set, get) => {
  const put = (key: string, next: Stack): void => {
    if (get().stacks[key] && same(get().get(key), next)) return
    write(key, next)
    set((s) => ({ stacks: { ...s.stacks, [key]: next } }))
  }
  return {
    stacks: {},
    get: (key) => get().stacks[key] ?? read(key),
    raise: (key, id) => put(key, raised(get().get(key), id)),
    openOnTop: (key, id) => put(key, raised(get().get(key), id)),
    arrive: (key, id) => put(key, arrived(get().get(key), id)),
    reconcile: (key, live) => put(key, reconciled(get().get(key), live)),
    blur: (key) => put(key, { ...get().get(key), focused: null }),
  }
})

/** One workspace's stack on this client (empty until the desktop's first
 *  `reconcile`, which reads this computer's saved order). */
export function useDesktopStack(key: string | null): Stack {
  return useDesktopStackingStore((s) => (key ? s.stacks[key] : undefined)) ?? EMPTY
}

/** The window's own server changed: its stacks were the old server's. Other
 *  servers' rooms keep theirs. */
export function dropWindowServerStacks(): void {
  const stacks = useDesktopStackingStore.getState().stacks
  if (!Object.keys(stacks).some((k) => k.startsWith(PRIMARY))) return
  useDesktopStackingStore.setState({ stacks: Object.fromEntries(Object.entries(stacks).filter(([k]) => !k.startsWith(PRIMARY))) })
}

onActiveHostChange(() => dropWindowServerStacks())
