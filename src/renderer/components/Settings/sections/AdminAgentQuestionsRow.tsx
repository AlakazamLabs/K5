// The Admin Agent's second switch, "Answer other agents' questions for me",
// nested under the first wherever that one is drawn (the Permission Cards
// page and an agent's Permissions).
//
// Always there once the server knows it, so a person sees what comes with
// the Admin Agent: dimmed and off, with "Turn on Admin Agent first", while
// the first switch is off. Off until the Owner turns it on with their own
// check; off again is one click. The daemon turns it off with the first.

import { useEffect, useRef, useState } from 'react'
import { Toggle } from '@/components/ui'
import { CLI_NAME, SERVER_AGENT_NAME } from '@/lib/brand'
import { daemonErrorText } from '@/lib/daemon-error'
import { homeHostKey } from '@/lib/host-key'
import { reportedSupports, type ServerScope } from '@/kessel/server-scope'
import { useConnectHostStore } from '@/stores/connect-host'
import { SETTING_ROW_HINT, SETTING_ROW_LABEL, SaveNote, useSaveStatus } from '../controls/SettingControls'
import { scopeHostNow } from '@/lib/reread-features'
import type { SettingEntry } from '../searchManifest'
import { ADMIN_AGENT_LOCKED_LINE, postAdminAgentStep } from './AgentAdminAgentToggle'

export const QUESTIONS_LABEL = 'Answer other agents\u2019 questions for me'
export const QUESTIONS_FIRST = 'Turn on Admin Agent first'
/** The row's search and deep-link id: the needs-you card's link opens it. */
export const QUESTIONS_SETTING_ID = 'permission-cards.admin-agent-questions'

/** The server has the switch (in `/boot-status` from the build that can
 *  answer questions); its list then says it per agent. */
export const ADMIN_AGENT_QUESTIONS_FEATURE = 'admin-agent-questions-v1' as const

/** Settings search's entry, only where the window's server has the switch. */
export const ADMIN_AGENT_QUESTIONS_MANIFEST: SettingEntry[] = [
  {
    id: QUESTIONS_SETTING_ID,
    section: 'permission-cards',
    label: QUESTIONS_LABEL,
    description: 'The Admin Agent looks after your other agents: it may read and type in their terminals, to answer what they ask or to help one that is stuck. You still see every question and can answer first. It is told to leave password, key and sign-in prompts to you. Owner only; off until you turn it on',
    keywords: ['admin agent', 'needs you', 'stuck', 'answer questions', 'go ahead', SERVER_AGENT_NAME.toLowerCase(), `${CLI_NAME} admin-agent questions`],
  },
]

/** Whether the window's server said it has the switch. */
export function adminAgentQuestionsShown(): boolean {
  try {
    return reportedSupports(homeHostKey(useConnectHostStore.getState().activeHost), ADMIN_AGENT_QUESTIONS_FEATURE)
  } catch {
    return false
  }
}

export function questionsHint(name: string): string {
  return `${name} looks after your other agents: it may read and type in their terminals, to answer what they ask or to help one that is stuck. You still see every question and can answer first. What it typed is in its record. It is told to leave password, key and sign-in prompts to you.`
}

export function AdminAgentQuestionsRow({
  scope,
  workspace,
  name,
  admin,
  on,
  canFlip,
  compact = false,
  onChange,
}: {
  scope: ServerScope
  workspace: string
  /** The admin agent's own name. */
  name: string
  /** The first switch is on. */
  admin: boolean
  on: boolean
  canFlip: boolean
  compact?: boolean
  onChange: (on: boolean) => void | Promise<void>
}): React.JSX.Element {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const save = useSaveStatus()
  // The first switch now: off, it takes this one with it, whatever comes.
  const first = useRef(admin)
  first.current = admin
  useEffect(() => {
    if (!admin) setError(null)
  }, [admin])
  // An answer lands only while this row still shows the same agent.
  const shown = useRef(true)
  useEffect(() => {
    shown.current = true
    return () => {
      shown.current = false
    }
  }, [])

  const flip = async (): Promise<void> => {
    if (busy || !canFlip || !admin) return
    const at = scopeHostNow(scope)
    const here = (): boolean => shown.current && first.current && scopeHostNow(scope) === at
    setBusy(true)
    setError(null)
    try {
      const answer = await postAdminAgentStep(scope, 'admin-agent/questions', { workspace, mode: on ? 'off' : 'on' })
      // Cancelled, or another server or agent is shown now.
      if (!answer || !here()) return
      save.saved()
      await onChange(answer.on === true)
    } catch (e) {
      if (!here()) return
      setError(daemonErrorText(e))
      save.reset()
    } finally {
      if (shown.current) setBusy(false)
    }
  }

  return (
    <div
      className={compact ? 'pl-9 pr-3 py-1.5' : 'pl-9 pr-4 pb-3 pt-1'}
      data-testid="admin-agent-questions"
      data-settings-id={compact ? undefined : QUESTIONS_SETTING_ID}
    >
      <div className="flex items-start justify-between gap-6">
        <div className={`min-w-0 ${admin ? '' : 'opacity-60'}`}>
          <div className={SETTING_ROW_LABEL}>{QUESTIONS_LABEL}</div>
          <div className={compact ? 'type-hint text-[var(--color-text-secondary)]' : SETTING_ROW_HINT}>{questionsHint(name)}</div>
        </div>
        <div className="flex items-center gap-2 shrink-0">
          <SaveNote state={save.state} />
          <Toggle
            size="sm"
            checked={admin && on}
            onChange={() => void flip()}
            disabled={busy || !canFlip || !admin}
            aria-label={`${name}: ${QUESTIONS_LABEL}`}
            title={!admin ? QUESTIONS_FIRST : canFlip ? undefined : ADMIN_AGENT_LOCKED_LINE}
          />
        </div>
      </div>
      {admin ? null : (
        <p className="type-hint text-[var(--color-text-secondary)]" data-testid="admin-agent-questions-first">
          {QUESTIONS_FIRST}
        </p>
      )}
      {error ? (
        <div role="alert" className="type-hint text-[var(--color-status-error-soft)] mt-1" data-testid="admin-agent-questions-error">
          {error}
        </div>
      ) : null}
    </div>
  )
}
