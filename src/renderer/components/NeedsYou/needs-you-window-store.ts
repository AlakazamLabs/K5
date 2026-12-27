// Whether the "Needs you" window is open (this window only; nothing saved),
// for whom, whether this window has one at all, and the questions this login
// was found unable to open.

import { useEffect } from 'react'
import { create } from 'zustand'
import { useConnectHostStore } from '@/stores/connect-host'
import { connectedLogin } from '@/lib/connected-login'
import { onDaemonConnected } from '@/lib/daemon-reconnect'
import { hostPool } from '@/lib/host-pool-instance'

interface NeedsYouWindowState {
  open: boolean
  /** How it was opened: from the keyboard the cursor starts in the list and
   *  no terminal takes input until the person picks (NeedsYouWindow). */
  by: 'pointer' | 'keyboard'
  /** The login it was opened for (login and session epoch), taken as it
   *  opened; the window draws only for that one. */
  openedFor: string | null
  /** How many windows are mounted here: none (a Focus, Ticket or Call
   *  window), and the triangle isn't drawn. */
  hosts: number
  /** Questions found not opened for this login (`notOpenedKey`), each with
   *  when: they aren't counted while the mark stands (nobody here can clear
   *  them). */
  notOpened: ReadonlyMap<string, number>
}

export const useNeedsYouWindowStore = create<NeedsYouWindowState>(() => ({
  open: false,
  by: 'pointer',
  openedFor: null,
  hosts: 0,
  notOpened: new Map<string, number>(),
}))

/** Who is signed in to this window's server right now (login and session
 *  epoch), or null. */
export function windowLogin(): string | null {
  const s = useConnectHostStore.getState()
  const login = connectedLogin(s)
  return login ? `${login}\n${s.sessionEpoch}` : null
}

export function openNeedsYou(by: 'pointer' | 'keyboard' = 'pointer'): void {
  const who = windowLogin()
  if (!who) return
  // A terminal holding the cursor lets go of it now, before anything is
  // drawn: an Enter already on its way lands nowhere.
  const a = document.activeElement
  if (a instanceof HTMLElement && a.closest('[data-terminal-container]')) a.blur()
  useNeedsYouWindowStore.setState({ open: true, by, openedFor: who })
}

export function closeNeedsYou(): void {
  useNeedsYouWindowStore.setState({ open: false, by: 'pointer', openedFor: null })
}

/** Called by the window's mount: while one is mounted the triangle shows.
 *  It closes when the last one goes (the app mounting anew for another
 *  server or login), and with every change of login or server. */
export function useNeedsYouHost(): void {
  useEffect(() => {
    useNeedsYouWindowStore.setState((s) => ({ hosts: s.hosts + 1 }))
    const off = useConnectHostStore.subscribe((s, prev) => {
      if (s.activeHost !== prev.activeHost || s.sessionEpoch !== prev.sessionEpoch || connectedLogin(s) !== connectedLogin(prev)) {
        closeNeedsYou()
      }
    })
    return () => {
      off()
      useNeedsYouWindowStore.setState((s) => ({ hosts: s.hosts - 1 }))
      if (useNeedsYouWindowStore.getState().hosts <= 0) closeNeedsYou()
    }
  }, [])
}

/** One question of one agent, for one login: a new question is a new key. */
export function notOpenedKey(login: string, agentKey: string, since: number | null): string {
  return `${login}\n${agentKey}\n${since ?? ''}`
}

/** How long a "not opened for you" mark stands without a new look: a
 *  stuck agent missed is worse than one counted too many. */
export const NOT_OPENED_MS = 5 * 60_000
const lapse = new Map<string, ReturnType<typeof setTimeout>>()

export function markNotOpened(key: string): void {
  const s = useNeedsYouWindowStore.getState()
  const next = new Map(s.notOpened)
  next.set(key, Date.now())
  useNeedsYouWindowStore.setState({ notOpened: next })
  clearTimeout(lapse.get(key))
  lapse.set(
    key,
    setTimeout(() => clearNotOpened((k) => k === key), NOT_OPENED_MS),
  )
}

/** Marks that lapse: those `which` picks (all by default). */
export function clearNotOpened(which: (key: string) => boolean = () => true): void {
  const s = useNeedsYouWindowStore.getState()
  const gone = [...s.notOpened.keys()].filter(which)
  if (gone.length === 0) return
  const next = new Map(s.notOpened)
  for (const k of gone) {
    next.delete(k)
    clearTimeout(lapse.get(k))
    lapse.delete(k)
  }
  useNeedsYouWindowStore.setState({ notOpened: next })
}

/** Every mark of one agent for one login (a look found its session running). */
export function clearNotOpenedFor(login: string, agentKey: string): void {
  const prefix = `${login}\n${agentKey}\n`
  clearNotOpened((k) => k.startsWith(prefix))
}

// A reconnect to this computer's server, or any server's session changing:
// every mark lapses (what the server said may have been a restart).
onDaemonConnected(() => clearNotOpened())
hostPool.onSessionChange(() => clearNotOpened())
