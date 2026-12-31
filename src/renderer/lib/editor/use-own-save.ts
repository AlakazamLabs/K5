// The save of a small editor in Settings (AGENT.md, PROJECT.md, a context
// file): under the login the file was opened by, on its server, or not at all
// (lib/author.ts). One that fails says so; the text stays in the editor.

import { useCallback, useMemo } from 'react'
import { LOCAL_SCOPE_LABEL, primaryScope, type ServerScope } from '@/kessel/server-scope'
import { isNotTheAuthor, useAuthorScope } from '@/lib/author'
import { daemonCliPost, isHostSwitchedError } from '@/lib/daemon-cli'
import { knownReason } from '@/lib/known-reason'
import { UNEXPECTED } from '@/lib/sign-in-words'
import { useToastStore } from '@/stores/toast'

/** `opened`: the author's scope, where the editor was open before it knew its
 *  file's path. */
export function useOwnSave(filePath: string, opened?: ServerScope): (content: string) => Promise<void> {
  const mine = useAuthorScope(primaryScope(), filePath)
  const scope = opened ?? mine
  // As it was called when the file was opened: the window can be elsewhere by then.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const server = useMemo(() => (primaryScope().label === LOCAL_SCOPE_LABEL ? 'this computer' : primaryScope().label), [opened ? '' : filePath])
  return useCallback(
    async (content) => {
      const name = filePath.split('/').pop()
      const say = (text: string): void => void useToastStore.getState().addToast(text, 'error')
      try {
        await daemonCliPost(scope, 'fs/write-file', { path: filePath, content })
      } catch (err) {
        // The window has left that server, and the editor with it.
        if (isHostSwitchedError(err)) return say(`It isn’t clear whether ${name} was saved: this window went to another server first. Go back to ${server} and check that your last change is there.`)
        const known = knownReason(err)
        if (known === null) console.error(`[own-save] ${filePath}:`, err)
        say(`Couldn’t save ${name}: ${known ?? UNEXPECTED}.${isNotTheAuthor(err) ? ' Your text is still here.' : known === null ? ' Try again.' : ''}`)
      }
    },
    [scope, filePath, server],
  )
}
