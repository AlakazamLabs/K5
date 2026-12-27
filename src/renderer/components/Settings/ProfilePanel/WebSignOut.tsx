// "Sign out" in the hosted web version: the last item of the profile panel's
// list, on its own under a line. The desktop app has no such item.
//
// - Something would be lost (a running call, text not sent): it asks first,
//   with Stay focused (Enter keeps things as they are).
// - It waits for the server's answer to end the page's own session
//   (`endWebSession`), the row saying "Signing out…".
// - Ended (or a second try that finds the session gone): the tab forgets the
//   session, if it still holds that one (a sign-in that came meanwhile stays),
//   clears this server's message-box drafts and loads the page anew.
// - Refused: the person stays and reads that they're still signed in, with
//   "Try again", and how to end every session of theirs if it keeps
//   happening (a new password). No answer in 10 seconds: only that the
//   server hasn't answered, with "Try again"; nobody knows more then. A late
//   yes still ends in the new page. "Try again" asks about the same session.

import { useRef, useState } from 'react'
import { isWebClient } from '@/lib/is-web'
import { Button, Callout, Spinner } from '@/components/ui'
import { hostBaseUrl, useConnectHostStore } from '@/stores/connect-host'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { homeHostKey } from '@/lib/host-key'
import { endWebSession, forgetWebSessionIfHeld, readWebSessionToken, type WebSignOutAnswer } from '@/web/session-token'
import { clearServerComposerDrafts, signOutPage, signOutStakes, type SignOutStakes } from '@/web/sign-out'
import { NAV_ROW_PAD, NAV_ROW_PLACE } from '../settings-nav-row'
import { drillRowClass } from '../settings-drill'

type Phase = 'idle' | 'asking' | 'retrying' | Exclude<WebSignOutAnswer, 'ended'>

/** The question before signing out: only what applies. */
function question(stakes: SignOutStakes): { title: string; message: string } {
  const texts = stakes.unsent === 1 ? 'A message isn’t sent' : `${stakes.unsent} messages aren’t sent`
  if (stakes.call && stakes.unsent > 0) return { title: 'You’re in a call', message: 'Signing out ends the call, and what isn’t sent is lost.' }
  if (stakes.call) return { title: 'You’re in a call', message: 'Signing out ends the call.' }
  return { title: texts, message: 'Signing out loses what isn’t sent.' }
}

/** The page's own session: this tab's, else the store's copy (the tab's
 *  storage off, blocked or cleared), else '' (the cookie alone). */
function pageSession(): string {
  const tab = readWebSessionToken()
  if (tab) return tab
  const active = useConnectHostStore.getState().activeHost
  return active === 'local' ? '' : active.token
}

/** The window's server, as its terminal drafts' keys name it. */
const windowHostKey = (): string => homeHostKey(useConnectHostStore.getState().activeHost)

export function WebSignOut({ serverName, narrow }: { serverName: string; narrow: boolean }): React.JSX.Element | null {
  if (!isWebClient()) return null
  return <WebSignOutItem serverName={serverName} narrow={narrow} />
}

function WebSignOutItem({ serverName, narrow }: { serverName: string; narrow: boolean }): React.JSX.Element {
  const [phase, setPhase] = useState<Phase>('idle')
  // The session asked about: kept for "Try again".
  const asked = useRef<string | null>(null)
  const ended = useRef(false)
  // The notice shown before "Try again" (it stays while trying).
  const lastWas = useRef<'refused' | 'no-answer'>('refused')

  const finish = (session: string): void => {
    if (ended.current) return
    // Still held = the page's session is still the one asked about (this
    // tab's copy, else the store's when the tab keeps none).
    if (!forgetWebSessionIfHeld(session, pageSession())) {
      // A different session, signed in meanwhile in this tab: theirs stays.
      asked.current = null
      setPhase('idle')
      return
    }
    ended.current = true
    clearServerComposerDrafts(windowHostKey())
    signOutPage.reload()
  }

  const ask = async (again: boolean): Promise<void> => {
    const session = asked.current ?? pageSession()
    asked.current = session
    setPhase(again ? 'retrying' : 'asking')
    const active = useConnectHostStore.getState().activeHost
    const answer = await endWebSession(session, {
      httpBase: active === 'local' ? undefined : hostBaseUrl(active),
      onLate: (late) => {
        if (late === 'ended') finish(session)
      },
    })
    if (answer === 'ended') finish(session)
    else if (!ended.current) {
      lastWas.current = answer
      setPhase(answer)
    }
  }

  const start = async (): Promise<void> => {
    if (phase === 'asking' || phase === 'retrying') return
    const stakes = await signOutStakes(windowHostKey())
    if (stakes.call || stakes.unsent > 0) {
      const q = question(stakes)
      const go = await useConfirmDialogStore.getState().confirm({ ...q, confirmLabel: 'Sign out', cancelLabel: 'Stay', destructive: true, safeDefault: true })
      if (!go) return
    }
    asked.current = null
    await ask(false)
  }

  const busy = phase === 'asking' || phase === 'retrying'
  const notice = phase === 'refused' || phase === 'no-answer' || phase === 'retrying'
  return (
    <div data-web-sign-out="" className="mt-2 pt-1 border-t border-[var(--color-border)]">
      <button
        type="button"
        data-web-sign-out-item=""
        data-k2-chamfer="control"
        aria-busy={phase === 'asking' ? true : undefined}
        onClick={() => void start()}
        className={`${NAV_ROW_PLACE} border-transparent rounded-[var(--radius-selector)] text-left flex items-center justify-between ${NAV_ROW_PAD} ${drillRowClass(narrow)} no-drag cursor-pointer transition-colors ${narrow ? 'text-[var(--color-text-primary)]' : 'text-[var(--color-text-secondary)]'} hover:text-[var(--color-text-primary)] hover:bg-[var(--color-bg-elevated)]`}
      >
        {/* The words stay where they are; the spinner sits at the row's end. */}
        <span>{phase === 'asking' ? 'Signing out…' : 'Sign out'}</span>
        {phase === 'asking' ? <Spinner className="w-3.5 h-3.5" /> : null}
      </button>
      {notice ? (
        <Callout tone="info" role="status" data-web-sign-out-notice="" className="mx-4 mt-1 mb-2">
          {phase === 'no-answer' || (phase === 'retrying' && lastWas.current === 'no-answer') ? (
            <div className="font-medium text-[var(--color-text-primary)]">{serverName} hasn’t answered yet.</div>
          ) : (
            <>
              <div className="font-medium text-[var(--color-text-primary)]">You’re still signed in.</div>
              <div className="text-[var(--color-text-primary)]">{serverName} didn’t end your session.</div>
              <div data-web-sign-out-advice="" className="mt-1 text-[var(--color-text-secondary)]">
                If this keeps happening, change your password from your own device. That signs you out of {serverName} everywhere, your phone too.
              </div>
            </>
          )}
          <div className="mt-2">
            <Button variant="quiet" disabled={busy} onClick={() => void ask(true)} data-web-sign-out-again="">
              {phase === 'retrying' ? 'Trying…' : 'Try again'}
            </Button>
          </div>
        </Callout>
      ) : null}
    </div>
  )
}
