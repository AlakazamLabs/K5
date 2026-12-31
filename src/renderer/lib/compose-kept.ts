// What finished uploading for a message box whose place shows another agent by
// then. A box says whose it is (`data-compose-owner`, the key its words are saved
// under). It goes to that owner's box if one is on screen, else to the words and
// files saved for it, which its box loads when it is drawn again. Never into the
// box of the agent shown there now.

import { COMPOSE_BAR_SELECTOR } from '@/lib/compose-surface-drop'
import { buildComposeDropPayload } from '@/lib/drop-payload'
import { dropTextOrToast } from '@/lib/drop-refusal'
import { keyByNow } from '@/lib/unsent-words'
import {
  THREAD_POST_TOO_MANY_FILES,
  isInsideWorkspace,
  mergeThreadComposeFiles,
  readThreadComposeFiles,
  threadComposeFile,
  writeThreadComposeFiles,
} from '@/lib/thread-compose-attachments'
import { useToastStore } from '@/stores/toast'
import type { ComposeInsertDetail } from '@/lib/external-drop-router'

/** The box on screen that is `owner`'s. */
export function boxOf(owner: string, doc: Document = document): HTMLElement | null {
  return [...doc.querySelectorAll<HTMLElement>(COMPOSE_BAR_SELECTOR)].find((bar) => bar.dataset.composeOwner === owner) ?? null
}

/** Behind the words saved under `key`. False: they can't be saved. */
function keepText(key: string, text: string): boolean {
  try {
    const cur = localStorage.getItem(key) ?? ''
    localStorage.setItem(key, `${cur}${cur && !/\s$/.test(cur) ? ' ' : ''}${text.trimEnd()} `)
    return true
  } catch {
    return false
  }
}

/** To the files saved for the box, which keeps them beside its words. */
function keepFiles(owner: string, paths: string[]): boolean {
  const key = `${owner}:files`
  const { files, dropped } = mergeThreadComposeFiles(readThreadComposeFiles(key), paths.map(threadComposeFile))
  writeThreadComposeFiles(key, files)
  if (dropped > 0) useToastStore.getState().addToast(THREAD_POST_TOO_MANY_FILES, 'warning')
  return readThreadComposeFiles(key).length === files.length
}

/** `files`: the box takes files as they are; those outside its workspace, and all
 *  for any other box, go in as text. False: nothing was kept, say so. */
export function toBoxOf(ownerThen: string, detail: ComposeInsertDetail, box: { files: boolean; workspacePath?: string }): boolean {
  // Its login may have been named since the upload began.
  const owner = keyByNow(ownerThen)
  const live = boxOf(owner)
  if (live) return !live.dispatchEvent(new CustomEvent('k2:compose-insert', { detail, cancelable: true }))
  let text: string | null = detail.data
  if (box.files && detail.paths?.length) {
    const inside = detail.paths.filter((p) => isInsideWorkspace(p, box.workspacePath))
    const outside = detail.paths.filter((p) => !inside.includes(p))
    if (inside.length > 0 && !keepFiles(owner, inside)) return false
    text = outside.length > 0 ? dropTextOrToast(buildComposeDropPayload(outside)) : null
  } else if (detail.refusal) {
    useToastStore.getState().addToast(detail.refusal, 'warning')
    return true
  }
  return !text || keepText(owner, text)
}
