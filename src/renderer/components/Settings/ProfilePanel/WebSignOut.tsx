// "Sign out" in the hosted web version: the last item of the profile panel's
// list, on its own under a line. The desktop app has no such item.
//
// - Something would be lost (a running call, text not sent, a file's unsaved
//   text): it asks first, in one window with a line for each,
//   with Stay focused (Enter keeps things as they are).
// - It waits for the server's answer to end the page's own session
//   (`endWebSession`), the row saying "Signing out…".
// - Ended (or a second try that finds the session gone): the tab forgets the
//   session, if it still holds that one (a sign-in that came meanwhile stays),
//   clears this server's message-box drafts and loads the page anew.
// - The outcome, when it isn't the new page, in a small dialog like the
//   question's (the list never moves): refused, that they're still signed
//   in; no answer in 10 seconds, that the server hasn't answered and this
//   computer may still be signed in. Both with how to end every session of
//   theirs if it keeps happening (a new password), and "Try again", which
//   asks about the same session. A late answer still counts, open or closed:
//   a yes ends in the new page, a refusal shows the refused dialog. Closing
//   puts the keyboard back on "Sign out"; while it tries again it can't be
//   closed, and the try always ends (no answer at the time limit).

import { useEffect, useId, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { isWebClient } from '@/lib/is-web'
import { Button, DialogFrame, DialogScrim, Spinner } from '@/components/ui'
import { hostBaseUrl, useConnectHostStore } from '@/stores/connect-host'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { primaryScope } from '@/kessel/server-scope'
import { unsentWords, type UnsentWords } from '@/lib/unsent-words'
import { endWebSession, forgetWebSessionIfHeld, readWebSessionToken, type WebSignOutAnswer } from '@/web/session-token'
import { clearServerCopies, signOutPage, signOutStakes, type SignOutStakes } from '@/web/sign-out'
import { NAV_ROW_PAD, NAV_ROW_PLACE } from '../settings-nav-row'
import { drillRowClass } from '../settings-drill'

type Phase = 'idle' | 'asking' | 'retrying' | Exclude<WebSignOutAnswer, 'ended'>

/** Of a file's text. An editor may have kept it in this browser; the usual
 *  viewer hasn't. */
const UNSAVED = 'If you sign out now, it may be lost. Save it first.'

/** How many of the files are named. */
const NAMED = 3

/** The question before signing out: only what applies. */
function question(stakes: SignOutStakes): { title: string; message: string } {
  const texts = stakes.unsent === 1 ? 'A message isn’t sent' : `${stakes.unsent} messages aren’t sent`
  const names = stakes.files.map((f) => f.split('/').pop() || f)
  if (names.length > 0) {
    const files = names.length === 1 ? `“${names[0]}” has text that isn’t saved` : `${names.length} files have text that isn’t saved`
    const more = names.length > NAMED ? `${names.slice(0, NAMED).join('\n')}\nand ${names.length - NAMED} more` : names.join('\n')
    const list = names.length === 1 ? '' : `\n${more}`
    if (!stakes.call && stakes.unsent === 0) return { title: files, message: `${UNSAVED}${list}` }
    return {
      title: 'Sign out?',
      message: [stakes.call && 'Signing out ends the call.', stakes.unsent > 0 && `${texts}. If you sign out now, ${stakes.unsent === 1 ? 'it’s' : 'they’re'} lost.`, `${files}. ${UNSAVED}${list}`].filter(Boolean).join('\n'),
    }
  }
  if (stakes.call && stakes.unsent > 0) return { title: 'You’re in a call', message: 'Signing out ends the call, and what isn’t sent is lost.' }
  if (stakes.call) return { title: 'You’re in a call', message: 'Signing out ends the call.' }
  return { title: texts, message: 'Signing out loses what isn’t sent.' }
}

/** The page's own session: this tab's, else the store's copy (the tab's
 *  storage off, blocked or cleared), else '' (it holds none). */
function pageSession(): string {
  const tab = readWebSessionToken()
  if (tab) return tab
  const active = useConnectHostStore.getState().activeHost
  return active === 'local' ? '' : active.token
}

export function WebSignOut({ serverName, narrow }: { serverName: string; narrow: boolean }): React.JSX.Element | null {
  if (!isWebClient()) return null
  return <WebSignOutItem serverName={serverName} narrow={narrow} />
}

function WebSignOutItem({ serverName, narrow }: { serverName: string; narrow: boolean }): React.JSX.Element {
  const [phase, setPhase] = useState<Phase>('idle')
  // The session asked about: kept for "Try again".
  const asked = useRef<string | null>(null)
  const ended = useRef(false)
  // Whose words go with it: read at the press, while the login is there.
  const words = useRef<UnsentWords | null>(null)
  // The dialog shown before "Try again" (it stays while trying).
  const lastWas = useRef<'refused' | 'no-answer'>('refused')
  const itemRef = useRef<HTMLButtonElement>(null)
  // One start at a time: a double click while the stakes load starts one.
  const starting = useRef(false)
  const refocus = useRef(false)
  const titleId = useId()
  const bodyId = useId()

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
    words.current?.clear()
    void clearServerCopies(useConnectHostStore.getState().activeHost, session).finally(() => signOutPage.reload())
  }

  const ask = async (again: boolean): Promise<void> => {
    const session = asked.current ?? pageSession()
    asked.current = session
    // A page that holds none has nothing to end at the server: it asks nothing.
    if (session === '') return finish(session)
    setPhase(again ? 'retrying' : 'asking')
    const active = useConnectHostStore.getState().activeHost
    // Asking that throws instead of answering counts as no answer: "Trying…"
    // always ends (endWebSession gives up by its own time limit).
    const answer: WebSignOutAnswer = await endWebSession(session, {
      httpBase: active === 'local' ? undefined : hostBaseUrl(active),
      onLate: (late) => {
        if (late === 'ended') finish(session)
        else if (late === 'refused' && !ended.current) {
          lastWas.current = 'refused'
          // A try under way keeps "Trying…"; its own answer comes.
          setPhase((p) => (p === 'retrying' ? p : 'refused'))
        }
      },
    }).catch((): WebSignOutAnswer => 'no-answer')
    if (answer === 'ended') finish(session)
    else if (!ended.current) {
      lastWas.current = answer
      setPhase(answer)
    }
  }

  const start = async (): Promise<void> => {
    if (starting.current || phase === 'asking' || phase === 'retrying') return
    starting.current = true
    try {
      words.current = unsentWords(primaryScope())
      const stakes = await signOutStakes(words.current)
      if (stakes.call || stakes.unsent > 0 || stakes.files.length > 0) {
        const q = question(stakes)
        const go = await useConfirmDialogStore.getState().confirm({ ...q, confirmLabel: 'Sign out', cancelLabel: 'Stay', destructive: true, safeDefault: true })
        if (!go) return
      }
      asked.current = null
      await ask(false)
    } finally {
      starting.current = false
    }
  }

  const dialog = phase === 'refused' || phase === 'no-answer' || phase === 'retrying'
  const refused = phase === 'refused' || (phase === 'retrying' && lastWas.current === 'refused')
  const close = (): void => {
    // Held while it tries again: a closed dialog would come back with the answer.
    if (phase === 'retrying') return
    refocus.current = true
    setPhase('idle')
  }
  useEffect(() => {
    if (dialog || !refocus.current) return
    refocus.current = false
    itemRef.current?.focus({ preventScroll: true })
  }, [dialog])
  return (
    <>
    <div data-web-sign-out="" className="mt-2 pt-1 border-t border-[var(--color-border)]">
      <button
        ref={itemRef}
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
    </div>
    {dialog
      ? createPortal(
          <>
            <DialogScrim />
            {/* The question's own frame and sizes (ConfirmDialog), one answer. */}
            <DialogFrame
              onCancel={close}
              cancelHeld={phase === 'retrying'}
              role="alertdialog"
              aria-modal="true"
              aria-labelledby={titleId}
              aria-describedby={bodyId}
              data-web-sign-out-outcome={refused ? 'refused' : 'no-answer'}
              style={{ minWidth: 340, maxWidth: 480, padding: '20px 24px', fontFamily: 'var(--font-ui)' }}
            >
              <div id={titleId} style={{ fontSize: '14px', fontWeight: 600, color: 'var(--color-text-primary)', marginBottom: 8, paddingRight: 16 }}>
                {refused ? 'You’re still signed in.' : `${serverName} hasn’t answered yet.`}
              </div>
              <div id={bodyId} style={{ fontSize: '12px', color: 'var(--color-text-secondary)', lineHeight: '1.5', marginBottom: 20 }}>
                <p className="m-0">{refused ? `${serverName} didn’t end your session.` : 'You may still be signed in here.'}</p>
                <p className="m-0 mt-1" data-web-sign-out-advice="">
                  If this keeps happening, change your password from your own device. That signs you out of {serverName} everywhere, your phone too.
                </p>
              </div>
              <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
                <Button
                  variant="accent"
                  size="md"
                  className="leading-[1.4] font-medium"
                  autoFocus
                  aria-disabled={phase === 'retrying' ? true : undefined}
                  onClick={() => {
                    if (phase !== 'retrying') void ask(true)
                  }}
                  data-web-sign-out-again=""
                >
                  {phase === 'retrying' ? 'Trying…' : 'Try again'}
                </Button>
              </div>
            </DialogFrame>
          </>,
          document.body,
        )
      : null}
    </>
  )
}
