import { onWhoIsHere } from '@/lib/author'
import { copyToClipboard } from '@/components/common/chat-copy'
import { STAYS, useToastStore } from '@/stores/toast'
import { getFileName } from './file-viewer-parts'
import { LEAVE_KEPT_COPY_LABEL, leaveKeptMessage, type KeptHow } from './textLock'

/** How long the "your edit wasn't written" toast stays: its button is the
 *  way to get the edit back in this viewer. */
const LEAVE_KEPT_TOAST_MS = 30_000

/** A closed tab's edit wasn't written (the file changed or went away outside
 *  K2, or the save failed): say so, with a button that copies the edit
 *  (`text` null: without the button). `theirs`: is it still its writer's to
 *  copy? Once it isn't, the message goes: whoever is there now has no use of it.
 *  `others`: is somebody else there? Then one without a button goes too. */
export function tellLeaveKept(path: string, text: string | null, reason: string | null, how: KeptHow = 'kept', theirs: () => boolean = () => true, others: () => boolean = () => false): void {
  const { addToast, removeToast } = useToastStore.getState()
  const message = leaveKeptMessage(getFileName(path), reason, text !== null, how)
  if (text === null) {
    const id = addToast(message, 'warning', LEAVE_KEPT_TOAST_MS)
    const off = onWhoIsHere(() => void (others() && removeToast(id)))
    setTimeout(off, LEAVE_KEPT_TOAST_MS)
    return
  }
  let done = (): void => {}
  // Kept nowhere else: the only chance, so it stands until it is closed.
  const ms = how === 'lost' || how === 'here' ? STAYS : LEAVE_KEPT_TOAST_MS
  const id = addToast(message, 'warning', ms, {
    label: LEAVE_KEPT_COPY_LABEL,
    onClick: () => {
      if (!theirs()) return done()
      void copyToClipboard(text).catch((err) => console.error('[file-viewer] copy kept edit failed:', err))
    },
  })
  const off = onWhoIsHere(() => void (!theirs() && done()))
  const over = ms === STAYS ? undefined : setTimeout(() => off(), ms)
  done = () => {
    clearTimeout(over)
    off()
    removeToast(id)
  }
}
