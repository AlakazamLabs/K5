// A file's tab closes with unsaved text in it (a workspace switch, a sign-in
// and a closed tab all end the same way): the text is saved, checked against
// the disk, and only under the login that typed it. What can't be is kept on
// this computer, and the person is told what is true of it.

import type { useRoom } from '@/components/Room/RoomContext'
import type { Author } from '@/lib/author'
import { WHY_STOPPED } from '@/lib/sign-in-words'
import { isHostSwitchedError } from '@/lib/daemon-cli'
import { clearDraft, putClosed, type DraftHome } from '@/lib/editor/save-model/drafts'
import { failureReason, leaveWrite } from '@/lib/editor/save-model/write'
import { isSecretFile } from '@/lib/secret-file'
import { isNewUntitledFile } from '@/lib/untitled-file'
import { useConnectHostStore } from '@/stores/connect-host'
import { tellLeaveKept } from './leave-kept'
import type { KeptHow } from './textLock'

const SWITCHED = 'the window switched servers'
const SIGNED_IN = 'you signed in again'

/** The window's sign-in: a number that goes up with each, and not when the same
 *  one is renewed by itself. */
export const signInNow = (): number => useConnectHostStore.getState().sessionEpoch

export interface ClosingTab {
  room: Pick<ReturnType<typeof useRoom>, 'scope' | 'tabs'>
  tabId: string
  /** The server the tab was opened on (`connectionKey`). */
  opened: string
  /** The window's sign-in as the tab was opened (`signInNow`). */
  signIn: number
  author: Author
  home: DraftHome
  file: { filePath: string; editedContent: string | null; content: string }
  /** Its first load failed (not "no such file"), or it isn't text. */
  locked: boolean
  /** Deleted or moved outside K2 after it was read. */
  deleted: boolean
  /** The path last read as text. */
  readOk: () => string | null
  /** A new document's first save, while it runs. */
  firstSaving: () => Promise<string> | null
  firstSave: (path: string, text: string) => Promise<string>
  /** What the file holds once a save under way has ended. */
  settled: () => Promise<string | null>
}

export function leaveTab(t: ClosingTab): void {
  const { room, tabId, author, home, deleted } = t
  const { filePath: fp, editedContent: edited, content: onDisk } = t.file
  // Drain the leave guard's per-tab flags whatever happens below.
  const tabsState = room.tabs.getState()
  const discarded = tabsState.consumeDiscardPending(tabId)
  const saveConfirmed = tabsState.consumeSaveConfirmed(tabId)
  // Locked: the buffer is not the file; writing it would destroy it.
  if (t.locked) return
  // Nothing edited, or buffer matches disk — nothing to flush.
  if (edited === null || edited === undefined || edited === onDisk) return
  // User chose Discard for this tab — drop the edit, don't write.
  if (discarded) return
  /** Says where the edit is. `stored`: this computer has it. */
  const tell = (path: string, reason: string | null, stored: boolean): void => {
    // Whoever comes after its writer is told nothing: it is offered to the writer.
    const others = (): boolean => author.here() === 'other'
    if (others()) return
    // Nobody else who signs in there gets a button that copies the words, nor
    // one that stays once somebody does.
    const theirs = author.there()
    // Whoever typed it was never named: no later sign-in can be told to be theirs.
    const how: KeptHow = !stored ? (isSecretFile(path) ? 'here' : 'lost') : !theirs && home.login() === null ? 'nobodys' : 'kept'
    tellLeaveKept(path, theirs ? edited : null, reason, how, author.there, others)
  }
  const keep = (path: string, reason: string | null, base: string | null): void => void putClosed(home, path, edited, base).then((stored) => tell(path, reason, stored))
  // The window switched servers: never the old one's path to the new one.
  // The edit is kept for the server it belongs to. Another login on the
  // same server counts the same; the same login back saves as ever. Not
  // known yet who signed in: the write below asks, right before it leaves.
  const switched = (path = fp, base = t.readOk() === fp ? onDisk : null): boolean => {
    const here = room.scope.connectionKey === t.opened
    if (here && author.here() !== 'other') return false
    keep(path, here ? WHY_STOPPED[author.why()] : SWITCHED, base)
    return true
  }
  if (switched()) return
  // A sign-in builds every tab anew: nobody has left this one. Its text is kept
  // and offered when the file is there again; nothing is written that nobody
  // asked for. A save that was under way may still have landed.
  if (!saveConfirmed && room.scope.isWindowHost() && t.signIn !== signInNow()) {
    const stored = putClosed(home, fp, edited, t.readOk() === fp ? onDisk : null)
    return void t.settled().then(async (holds) => (holds === edited ? void (await clearDraft(home, fp)) : tell(fp, SIGNED_IN, await stored)))
  }
  // The file was deleted or moved outside K2 after it was read: don't
  // recreate it on our own (Save in the leave guard says to). The edit
  // stays on this computer, and the person is told.
  if (deleted && !saveConfirmed) return keep(fp, null, onDisk)
  const flush = async (): Promise<void> => {
    // A first save still running decides where this goes.
    const running = t.firstSaving()
    const target = running ? await running.catch(() => fp) : fp
    if (isNewUntitledFile(target, t.readOk())) {
      await t.firstSave(target, edited)
      return
    }
    // Whichever editor shows the file, the leave write is checked against
    // the disk (`expect`: the text last read, or "absent"). A file deleted,
    // renamed or replaced outside K2 since is refused, never written over;
    // the edit stays as this computer's draft. Save in the leave guard for
    // a file K2 saw deleted writes it back only while it's still missing.
    // A save still on its way lands first; what it wrote is the base then.
    const began = await t.settled()
    if (edited === began || switched(target, began)) return
    const r = await leaveWrite(author.scope, home, target, edited, deleted ? null : began)
    if (r.written) return
    if (r.code !== null) return tell(target, null, r.kept)
    // Kept as a draft of the server it belongs to (leaveWrite).
    if (isHostSwitchedError(r.error)) return tell(target, SWITCHED, r.kept)
    console.error('[file-viewer] autosave-on-leave failed:', r.error)
    tell(target, failureReason(r.error), r.kept)
  }
  void flush().catch((err) => {
    if (isHostSwitchedError(err)) return keep(fp, SWITCHED, null)
    // A new document's first save (a file's own answers above).
    console.error('[file-viewer] autosave-on-leave failed:', err)
    keep(fp, failureReason(err), null)
  })
}
