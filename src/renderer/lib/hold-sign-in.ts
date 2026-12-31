import { activeHostKey, useConnectHostStore } from '@/stores/connect-host'

/** The window's server and who is signed in there, as they are now: the answer
 *  says whether that still holds. What was asked for one sign-in is nothing for
 *  the next, on the same server too. A silent renewal goes on with the same. */
export function holdSignIn(): () => boolean {
  const { activeHost, sessionEpoch } = useConnectHostStore.getState()
  const key = activeHostKey(activeHost)
  return () => {
    const now = useConnectHostStore.getState()
    return activeHostKey(now.activeHost) === key && now.sessionEpoch === sessionEpoch
  }
}
