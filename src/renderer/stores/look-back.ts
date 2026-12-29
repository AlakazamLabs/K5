// "Your 2026": whether to offer it to this person, and whether it's open.
//
// The daemon keeps the one small choice per login (`look-back/choice`): never
// answered, "seen" or "declined". That is all this app asks for before the
// person presses Show me; nothing is counted until then. A server without the
// route (404) offers nothing. The numbers themselves are read by the look back
// when it opens, and never kept here.
//
// It belongs to one login on one server: with every change of either (another
// server, signing out, a session that ran out or was renewed) it closes and
// forgets everything, and what is still on its way lands nowhere.

import { create } from 'zustand'
import { connectedLogin } from '@/lib/connected-login'
import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { httpStatusOf } from '@/lib/daemon-http-error'
import { onTopScreen, topScreenUp } from '@/lib/top-screen'
import type { ServerScope } from '@/kessel/server-scope'
import { useConnectHostStore } from '@/stores/connect-host'
import { onAppHello } from '@/stores/session-events'

export const LOOK_BACK_YEAR = 2026
export const LOOK_BACK_PATH = 'look-back'
export const LOOK_BACK_CHOICE_PATH = 'look-back/choice'

export type LookBackChoice = 'seen' | 'declined'
export interface LookBackOffer {
  /** The server has a look back, and it's the time of year for it. */
  show: boolean
  choice: LookBackChoice | null
  /** False: this app is the server's own computer, and nobody said whose
   *  login that is. */
  known: boolean
}

/** The daemon's answer; anything unknown offers nothing. */
export function parseLookBackOffer(raw: unknown): LookBackOffer | null {
  const o = raw as { schema?: unknown; year?: unknown; show?: unknown; choice?: unknown; who?: unknown } | null
  if (!o || typeof o !== 'object' || o.schema !== 1 || o.year !== LOOK_BACK_YEAR) return null
  const choice = o.choice === 'seen' || o.choice === 'declined' ? o.choice : null
  return { show: o.show === true, choice, known: o.who !== 'not_linked' }
}

interface LookBackStore {
  /** Null until the server answered, or when it has no look back. */
  offer: LookBackOffer | null
  open: boolean
  /** No thanks was pressed in this window just now: the card says where to
   *  find it, then goes. */
  justDeclined: boolean
  /** A choice that couldn't be kept, in words. */
  error: string | null
  load: () => Promise<void>
  /** Show me. */
  showMe: () => void
  /** The person's own year is on screen: kept as "seen", for the login it is. */
  seen: () => Promise<void>
  /** No thanks: gone at once, on every device; back if it couldn't be kept. */
  decline: () => Promise<void>
  close: () => void
  /** The line after No thanks has been there long enough. */
  forgetDeclined: () => void
}

const NOTHING = { offer: null, open: false, justDeclined: false, error: null } as const

/** The window's server, as its host hands it over (LookBackHost): nothing is
 *  asked or kept before that. */
let server: ServerScope | null = null
/** Goes up with every change of server or login: what was asked before lands
 *  nowhere. */
let owner = 0
/** The latest question for the choice; an older one's answer is dropped. */
let asked = 0
/** The person's latest choice, and how many are still being kept: only the
 *  latest one's end counts, and no answer from before it does. */
let chosen = 0
let keeping = 0
/** What the server last said for sure. */
let confirmed: LookBackOffer | null = null

export const useLookBackStore = create<LookBackStore>((set, get) => {
  const keep = async (choice: LookBackChoice): Promise<void> => {
    if (!server) return
    const [mine, turn] = [owner, ++chosen]
    keeping += 1
    set((s) => ({ offer: { show: s.offer?.show ?? true, known: s.offer?.known ?? true, choice }, error: null, justDeclined: choice === 'declined' }))
    const current = (): boolean => mine === owner && turn === chosen
    try {
      const offer = parseLookBackOffer(await daemonCliPost(server, LOOK_BACK_CHOICE_PATH, { year: LOOK_BACK_YEAR, choice }))
      if (current() && offer) {
        confirmed = offer
        set({ offer })
      }
    } catch (e) {
      if (current()) set({ offer: confirmed, justDeclined: false, error: e instanceof Error ? e.message : String(e) })
    } finally {
      if (mine === owner) keeping -= 1
    }
  }
  return {
    ...NOTHING,
    load: async () => {
      if (!server) return
      const [mine, question, choices, early] = [owner, ++asked, chosen, keeping > 0]
      const current = (): boolean => mine === owner && question === asked && choices === chosen && !early
      try {
        const offer = parseLookBackOffer(await daemonCliGet(server, LOOK_BACK_CHOICE_PATH, { year: LOOK_BACK_YEAR }))
        if (!current()) return
        confirmed = offer
        set({ offer })
      } catch (e) {
        // An invitation is never worth an error on Home. A refusal or an older
        // server: nothing to offer. Out of reach: what was there stays.
        if (!current() || httpStatusOf(e) === null) return
        confirmed = null
        set({ offer: null })
      }
    },
    showMe: () => {
      if (connectedLogin(useConnectHostStore.getState()) !== null) set({ open: true })
    },
    seen: async () => {
      const mine = owner
      // Somebody is known now who wasn't when the card was drawn: their own
      // answer first.
      if (get().offer?.known === false) await get().load()
      const offer = get().offer
      if (mine === owner && offer?.known && offer.choice === null) await keep('seen')
    },
    decline: () => keep('declined'),
    close: () => set({ open: false }),
    forgetDeclined: () => set({ justDeclined: false }),
  }
})

let watching = 0

function forget(): void {
  owner += 1
  keeping = 0
  confirmed = null
  useLookBackStore.setState(NOTHING)
}

// The rule the "Needs you" window goes by.
useConnectHostStore.subscribe((s, prev) => {
  if (s.activeHost === prev.activeHost && s.sessionEpoch === prev.sessionEpoch && connectedLogin(s) === connectedLogin(prev)) return
  forget()
  if (watching > 0 && connectedLogin(s) !== null) void useLookBackStore.getState().load()
})
// The sign-in screen came up: nothing of a look back stays under or over it.
onTopScreen(() => {
  if (topScreenUp()) useLookBackStore.getState().close()
})

/** Ask the window's server for the choice, now and when the window comes back
 *  to the front (another device may have answered meanwhile). */
export function watchLookBackOffer(scope: ServerScope): () => void {
  server = scope
  watching += 1
  const load = (): void => {
    if (connectedLogin(useConnectHostStore.getState()) !== null) void useLookBackStore.getState().load()
  }
  const onFront = (): void => {
    if (document.visibilityState === 'visible') load()
  }
  load()
  document.addEventListener('visibilitychange', onFront)
  // The server came (back) within reach.
  const offHello = onAppHello(scope, load)
  return () => {
    watching -= 1
    offHello()
    document.removeEventListener('visibilitychange', onFront)
  }
}

/** Is there a look back to open here (the command palette's entry)? Also
 *  after No thanks: that's the quiet way back. */
export const hasLookBack = (offer: LookBackOffer | null): boolean => offer?.show === true
