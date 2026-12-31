// "Sign out" in the hosted web client (the last item of the profile panel's
// list): what it asks about first, and what it clears once the server has
// ended the session.
//
// - Asked about first: a running call, files with unsaved text (the reload
//   takes it), and text typed and not sent. In this
//   page's memory (Zen and the agent's Thread, Home chat, project chat, a
//   ticket's box and its waiting files) any server's is lost by the reload;
//   in this browser's storage (an agent's or a terminal's box) only this
//   login's on the server signed out of is cleared, so only its own counts.
// - Cleared after "ended": this login's boxes on that server, the copies of
//   its Threads and the server's stored agents list, nothing else. Saved drafts (the stash) stay, what the new
//   editors keep of a document, and another login's words.

import { forgetThreadViewsForHost } from '@/components/SessionView/threadViewCache'
import { homeHostKey } from '@/lib/host-key'
import { forgetProjectsListsForHost } from '@/lib/projects-list-cache'
import { nameOfSession } from '@/lib/signed-in-as'
import { activeHostKey, type ActiveHost } from '@/stores/connect-host'
import type { UnsentWords } from '@/lib/unsent-words'
import { unsavedFiles } from '@/lib/unsaved-viewers'

export interface SignOutStakes {
  call: boolean
  /** Places with text not sent. */
  unsent: number
  /** Files with unsaved text. */
  files: string[]
}

/** What would be lost by signing out now, `words` being this login's
 *  (`unsentWords`). The call store is read only here, when asked: loading it
 *  starts the voice side. */
export async function signOutStakes(words: UnsentWords): Promise<SignOutStakes> {
  const { voice } = await import('@/stores/voice')
  return { call: voice.store.getState().call !== null, unsent: words.boxes(), files: unsavedFiles() }
}

/** How long the page waits for this browser to forget, before it goes on. */
const FORGET_WAIT_MS = 1_000

/** After "ended": forget the server's stored agents list and the copies of the
 *  Threads that `session`'s login read there. Resolves once both are off the
 *  disk, or after FORGET_WAIT_MS: the page loads anew after it. */
export async function clearServerCopies(host: ActiveHost, session: string): Promise<void> {
  // Kept by the name the server gave; one it never named has none.
  const login = nameOfSession(session)
  let timer: ReturnType<typeof setTimeout> | undefined
  const waited = new Promise<void>((resolve) => {
    timer = setTimeout(resolve, FORGET_WAIT_MS)
  })
  const gone = [forgetProjectsListsForHost(activeHostKey(host)), ...(login === null ? [] : [forgetThreadViewsForHost(homeHostKey(host), login)])]
  await Promise.race([Promise.allSettled(gone), waited])
  clearTimeout(timer)
}

/** Loading the page anew after "ended" (a seam for tests). */
export const signOutPage = {
  reload: (): void => window.location.reload(),
}
