// Persist in-memory composer drafts across navigation so leaving a ticket
// (or project chat) and returning does not wipe mid-typed text. Module
// scope survives React unmount; not written to disk (session-local).

const ticketDrafts = new Map<string, string>()
const projectChatDrafts = new Map<string, string>()

export function getTicketDraft(id: string): string {
  return ticketDrafts.get(id) ?? ''
}

export function setTicketDraft(id: string, text: string): void {
  if (!id) return
  if (text.length === 0) ticketDrafts.delete(id)
  else ticketDrafts.set(id, text)
}

export function clearTicketDraft(id: string): void {
  ticketDrafts.delete(id)
  ticketDraftFiles.delete(id)
}

// 0.46.6 (prd-ticket-attachments-v1 TK20): the files waiting in a ticket's
// message box, beside its text (same lifetime: this session, per ticket).
// Paths on the ticket's server.
const ticketDraftFiles = new Map<string, ReadonlyArray<{ path: string; name: string }>>()

export function getTicketDraftFiles(id: string): Array<{ path: string; name: string }> {
  return [...(ticketDraftFiles.get(id) ?? [])]
}

export function setTicketDraftFiles(id: string, files: ReadonlyArray<{ path: string; name: string }>): void {
  if (!id) return
  if (files.length === 0) ticketDraftFiles.delete(id)
  else ticketDraftFiles.set(id, files.map((f) => ({ path: f.path, name: f.name })))
}

export function getProjectChatDraft(groupId: string): string {
  return projectChatDrafts.get(groupId) ?? ''
}

export function setProjectChatDraft(groupId: string, text: string): void {
  if (!groupId) return
  if (text.length === 0) projectChatDrafts.delete(groupId)
  else projectChatDrafts.set(groupId, text)
}

export function clearProjectChatDraft(groupId: string): void {
  projectChatDrafts.delete(groupId)
}

// The message boxes open now that keep their text only in themselves (Home
// chat's): "Sign out" in the web version asks before that text is lost.
const openBoxes = new Set<() => string>()

/** A mounted box says how to read its text. Returns the release. */
export function holdOpenBox(read: () => string): () => void {
  openBoxes.add(read)
  return () => {
    openBoxes.delete(read)
  }
}

/** Typed and not sent, in this page's memory: an open box, a ticket's or a
 *  project chat's draft, a ticket's waiting files. How many. */
export function unsentComposerDrafts(): number {
  let n = 0
  for (const read of openBoxes) if (read().trim().length > 0) n += 1
  for (const text of [...ticketDrafts.values(), ...projectChatDrafts.values()]) if (text.trim().length > 0) n += 1
  for (const files of ticketDraftFiles.values()) if (files.length > 0) n += 1
  return n
}
