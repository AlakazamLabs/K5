// Persist in-memory composer drafts across navigation so leaving a ticket
// (a project chat, a Home chat) and returning does not wipe mid-typed text.
// Module scope survives React unmount; not written to disk (session-local).
// By the box's key (`typedKey`, lib/unsent-words.ts): whose the words are is
// in it, so another login on the same server finds an empty box.

import { alsoUnsent, together } from '@/lib/unsent-words'

type File = { path: string; name: string }

export interface BoxDrafts<T> {
  get: (key: string) => T | undefined
  set: (key: string, v: T) => void
  drop: (key: string) => void
  reset: () => void
}

/** The drafts of one kind of box. `both`: two of one box, the later one below. */
export function boxDrafts<T extends string | readonly File[]>(both: (had: T, more: T) => T): BoxDrafts<T> {
  const kept = new Map<string, T>()
  alsoUnsent({
    // Blanks alone are no words.
    keys: () => [...kept].filter(([, v]) => typeof v !== 'string' || v.trim() !== '').map(([key]) => key),
    move: (from, to) => {
      for (const [key, v] of [...kept]) {
        if (!key.startsWith(from)) continue
        const at = to + key.slice(from.length)
        const had = kept.get(at)
        kept.set(at, had === undefined ? v : both(had, v))
        kept.delete(key)
      }
    },
  })
  return {
    get: (key) => kept.get(key),
    set: (key, v) => {
      if (!key) return
      if (v.length === 0) kept.delete(key)
      else kept.set(key, v)
    },
    drop: (key) => void kept.delete(key),
    reset: () => kept.clear(),
  }
}

const tickets = boxDrafts<string>(together)
const projectChats = boxDrafts<string>(together)
const homeChats = boxDrafts<string>(together)
// 0.46.6 (prd-ticket-attachments-v1 TK20): the files waiting in a ticket's
// message box, beside its text (same lifetime: this session, per ticket).
// Paths on the ticket's server.
const ticketFiles = boxDrafts<readonly File[]>((had, more) => [...had, ...more])

export const getTicketDraft = (key: string): string => tickets.get(key) ?? ''
export const setTicketDraft = (key: string, text: string): void => tickets.set(key, text)
export function clearTicketDraft(key: string): void {
  tickets.drop(key)
  ticketFiles.drop(key)
}

export const getTicketDraftFiles = (key: string): File[] => [...(ticketFiles.get(key) ?? [])]
export const setTicketDraftFiles = (key: string, files: readonly File[]): void => ticketFiles.set(key, files.map((f) => ({ path: f.path, name: f.name })))

export const getProjectChatDraft = (key: string): string => projectChats.get(key) ?? ''
export const setProjectChatDraft = (key: string, text: string): void => projectChats.set(key, text)
export const clearProjectChatDraft = (key: string): void => projectChats.drop(key)

/** `chat`: its server and conversation. `before`: the key it had while the
 *  conversation wasn't known yet. */
export const getHomeChatDraft = (chat: string, before = ''): string => homeChats.get(chat) ?? homeChats.get(before) ?? ''
export function setHomeChatDraft(chat: string, text: string, before = ''): void {
  if (before !== chat) homeChats.drop(before)
  homeChats.set(chat, text)
}

/** Tests: a new start of the app. */
export function resetComposerDraftsForTests(): void {
  for (const d of [tickets, projectChats, homeChats, ticketFiles]) d.reset()
}
