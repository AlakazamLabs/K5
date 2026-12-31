// Sign-outs a server hasn't heard of yet. This computer has forgotten the
// session by then, in the keychain too; its key is kept here, in memory only,
// for one thing: to end it. Tried again for as long as this window is open.

import { onBackOnline } from '@/lib/back-online'
import { jittered } from '@/lib/backoff'
import { PRODUCT_NAME } from '@/lib/brand'
import { useToastStore } from '@/stores/toast'

/** The pauses between tries; the last one goes on. */
export const OWED_PAUSES_MS: readonly number[] = [5_000, 15_000, 60_000, 300_000]
const SAY_MS = 15_000

/** The server has ended the session, or doesn't know it any more. Anything
 *  else (an error of its own, too many requests) says nothing about it. */
const heard = (status: number): boolean => (status >= 200 && status < 300) || status === 401 || status === 403 || status === 404

/** What is still being tried, each by how to stop it. */
const owed = new Set<() => void>()

/** Ends the session on the server: `send` asks it once. Resolves after the
 *  first try; the others go on by themselves. */
export async function endSession(label: string, send: () => Promise<Response>): Promise<void> {
  const ended = async (): Promise<boolean> => {
    try {
      const { status } = await send()
      if (!heard(status)) console.warn(`[sign-out] ${label} answered ${status}`)
      return heard(status)
    } catch (err) {
      console.warn(`[sign-out] ${label} wasn't reached:`, err)
      return false
    }
  }
  if (await ended()) return
  const say = (text: string, type: 'warning' | 'success'): void => void useToastStore.getState().addToast(text, type, SAY_MS)
  say(`Signed out on this computer. ${label} couldn’t be reached, so your sign-in there hasn’t ended yet. ${PRODUCT_NAME} keeps trying while this window is open.`, 'warning')

  let tries = 0
  let trying = false
  let timer: ReturnType<typeof setTimeout> | undefined
  const again = async (): Promise<void> => {
    if (trying) return
    trying = true
    clearTimeout(timer)
    if (await ended()) {
      stop()
      return say(`${label} has signed you out too.`, 'success')
    }
    trying = false
    if (owed.has(stop)) wait()
  }
  const wait = (): void => {
    timer = setTimeout(() => void again(), jittered(OWED_PAUSES_MS[Math.min(tries++, OWED_PAUSES_MS.length - 1)]))
  }
  const off = onBackOnline(() => void again())
  const stop = (): void => {
    off()
    clearTimeout(timer)
    owed.delete(stop)
  }
  owed.add(stop)
  wait()
}

/** Tests: the window is closed. */
export function resetOwedSignOutsForTests(): void {
  for (const stop of [...owed]) stop()
}
