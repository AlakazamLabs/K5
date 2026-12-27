import { copyToClipboard } from '@/components/common/chat-copy'
import { useToastStore } from '@/stores/toast'
import { getFileName } from './file-viewer-parts'
import { LEAVE_KEPT_COPY_LABEL, leaveKeptMessage } from './textLock'

/** How long the "your edit wasn't written" toast stays: its button is the
 *  way to get the edit back in this viewer. */
const LEAVE_KEPT_TOAST_MS = 30_000

/** A closed tab's edit wasn't written (the file changed or went away outside
 *  K2, or the save failed): say so, with a button that copies the edit. */
export function tellLeaveKept(path: string, text: string, reason: string | null): void {
  useToastStore.getState().addToast(leaveKeptMessage(getFileName(path), reason), 'warning', LEAVE_KEPT_TOAST_MS, {
    label: LEAVE_KEPT_COPY_LABEL,
    onClick: () => {
      void copyToClipboard(text).catch((err) => console.error('[file-viewer] copy kept edit failed:', err))
    },
  })
}
