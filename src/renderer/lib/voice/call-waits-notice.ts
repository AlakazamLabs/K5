// A call the person was in waits for their answer to the recording notice: it
// joined again by itself and was asked. The notice shows only in K5's main
// windows: with none of them in front, one system notification says so, the
// way a new ticket does. The system decides whether it shows (notifications
// off, do not disturb); it names no room and nobody, and asks for no sound. It
// can't be taken back, so its words stay true when it is read later.

import { getAllWindows } from '@tauri-apps/api/window'
import { PRODUCT_NAME } from '@/lib/brand'
import { isCallWindow } from './call-view'

export const CALL_WAITS_TEXT = `Your call paused with a question about recording. Open ${PRODUCT_NAME} to answer.`

const CLAIM = 'k2.voice.callWaits'
/** Every window hears of the same wait within this time. */
export const CLAIM_MS = 5_000

/** The call's own window doesn't show the notice, so it doesn't count. */
async function mainWindowInFront(): Promise<boolean> {
  for (const w of await getAllWindows()) {
    if (!isCallWindow('', w.label) && (await w.isFocused())) return true
  }
  return false
}

/** Where the web view has no locks: the time of the last one, shared by the
 *  windows. Rarely two of them say it, never none. */
function claimByTime(): boolean {
  try {
    const since = Date.now() - Number(localStorage.getItem(CLAIM) ?? 0)
    if (since >= 0 && since < CLAIM_MS) return false
    localStorage.setItem(CLAIM, String(Date.now()))
  } catch {
    // No storage: this window says it.
  }
  return true
}

/** Called in every window that has the call: the first one says it. */
export async function tellCallWaits(notify: (title: string, body: string) => Promise<void>): Promise<void> {
  try {
    if (!navigator.locks) {
      if (!(await mainWindowInFront()) && claimByTime()) await notify(PRODUCT_NAME, CALL_WAITS_TEXT)
      return
    }
    await navigator.locks.request(CLAIM, { ifAvailable: true }, async (mine) => {
      if (!mine || (await mainWindowInFront())) return
      await notify(PRODUCT_NAME, CALL_WAITS_TEXT)
      await new Promise((resolve) => setTimeout(resolve, CLAIM_MS))
    })
  } catch (err) {
    console.warn('[voice] saying that the call waits failed:', err)
  }
}
