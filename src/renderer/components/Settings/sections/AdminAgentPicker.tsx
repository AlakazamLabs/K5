// Settings → Access → Permission Cards → "Admin Agent": choose the
// agent that manages the others (prd-kessel-checks-on-agents-v1 (a)), on any
// computer, whether the server's switch is on yet or not.
//
// Daemon-first: `GET /cli/admin-agent/list` names every agent the owner can
// choose, in its order (the server's own agent first, `suggested`), each on
// or off. The page shows the suggested one and any that are on; the rest open
// with one click. Nothing is on until an Owner turns it on, with their own
// password: the server's own agent by its setup step (`admin-agent/setup`),
// any other by `admin-agent/switch {server: true}`, which turns the server's
// switch on in the same step. Off is one click and asks nothing.
//
// An Admin sees it read-only; a Member doesn't see it. A server that doesn't
// name choices (before 0.47.7) draws nothing.

import { useCallback, useEffect, useRef, useState } from 'react'
import { Tag, Toggle } from '@/components/ui'
import { daemonErrorText } from '@/lib/daemon-error'
import { daemonCliGet } from '@/lib/daemon-cli'
import type { ServerScope } from '@/kessel/server-scope'
import { scopeHostNow, useScopeHost } from '@/lib/reread-features'
import {
  SETTING_ROW_HINT,
  SETTING_ROW_LABEL,
  SaveNote,
  SettingSwitchRow,
  SettingsGroup,
  useSaveStatus,
} from '../controls/SettingControls'
import { ADMIN_HINT } from './AdminAgentRecordParts'
import { AdminAgentQuestionsRow } from './AdminAgentQuestionsRow'
import { ADMIN_AGENT_LABEL, ADMIN_AGENT_LOCKED_LINE, ADMIN_AGENT_REFRESH, ADMIN_AGENT_SETUP_FEATURE, adminAgentCallerLine, adminAgentOnStep, postAdminAgentStep } from './AgentAdminAgentToggle'

export const ADMIN_AGENT_PICKER_HINT =
  "One agent can manage your other agents' permissions with its own judgement and what you tell it. You're told of every change, and most can be undone. It never changes itself, other admin agents, secrets, logins, roles or billing."
/** What the switch costs, beside it: on takes a check that it's the Owner. */
export const ADMIN_AGENT_SWITCH_HINT = 'Turning it on asks for your password or this computer\u2019s own check. Turning it off is one click.'
export const ADMIN_AGENT_SUGGESTED_HINT = "This server's own agent: the usual choice."

/** `answersQuestions`: the second switch; undefined on a server without it. */
type Choice = { workspace: string; name: string; handle: string; on: boolean; suggested: boolean; answersQuestions?: boolean }
type Listed = { choices: Choice[]; callerLine: string | null }

/** The daemon's list; null for a server that names no choices. Throws on an
 *  answer that isn't in the daemon's form. */
export function parseAdminAgentChoices(body: unknown): Listed | null {
  const o = body as { choices?: unknown; knowsCaller?: unknown } | null
  if (!o || o.choices === undefined) return null
  if (!Array.isArray(o.choices)) throw new Error('admin-agent/list: "choices" is not a list')
  const choices = o.choices.map((raw): Choice => {
    const c = raw as Partial<Choice>
    if (typeof c?.workspace !== 'string' || typeof c.name !== 'string' || typeof c.handle !== 'string' || typeof c.on !== 'boolean' || typeof c.suggested !== 'boolean') {
      throw new Error('admin-agent/list: a choice is not in the form this app knows')
    }
    if (c.answersQuestions !== undefined && typeof c.answersQuestions !== 'boolean') {
      throw new Error('admin-agent/list: a choice is not in the form this app knows')
    }
    return { workspace: c.workspace, name: c.name, handle: c.handle, on: c.on, suggested: c.suggested, answersQuestions: c.answersQuestions }
  })
  return { choices, callerLine: adminAgentCallerLine(o.knowsCaller) }
}

/** The rows shown before "Choose another agent": the suggested one and any
 *  that are on; every agent where that leaves none. */
export function firstAdminAgentRows(choices: Choice[]): Choice[] {
  const first = choices.filter((c) => c.suggested || c.on)
  return first.length > 0 ? first : choices
}

export function AdminAgentPicker({
  scope,
  role,
  nonce = 0,
  onChanged,
}: {
  scope: ServerScope
  role: 'owner' | 'admin' | 'member' | null
  nonce?: number
  /** An agent was turned on or off here. */
  onChanged?: () => void
}): React.JSX.Element | null {
  const shown = scope.serverSupports(ADMIN_AGENT_SETUP_FEATURE) && (role === 'owner' || role === 'admin')
  const [listed, setListed] = useState<Listed | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [all, setAll] = useState(false)
  // The window's scope is one object for every server: its server is this.
  const host = useScopeHost(scope)

  // The newest read wins, and one for another server never lands here.
  const asked = useRef(0)
  const load = useCallback(async (): Promise<void> => {
    const mine = ++asked.current
    const at = scopeHostNow(scope)
    const current = (): boolean => mine === asked.current && scopeHostNow(scope) === at
    try {
      const answer = parseAdminAgentChoices(await daemonCliGet<unknown>(scope, 'admin-agent/list'))
      if (!current()) return
      setListed(answer)
      setError(null)
    } catch (e) {
      if (current()) setError(daemonErrorText(e))
    }
    // `host` is read through `scope`; it is here so a switch reads again.
  }, [scope, host])

  useEffect(() => {
    asked.current += 1
    setListed(null)
    setError(null)
    setAll(false)
  }, [scope, host])

  useEffect(() => {
    if (!shown) return
    void load()
    return () => {
      asked.current += 1
    }
  }, [shown, load, nonce])

  if (!shown || (!listed && !error) || listed?.choices.length === 0) return null
  const choices = listed?.choices ?? []
  const first = firstAdminAgentRows(choices)
  // In the daemon's order either way, so a row never jumps when it turns on.
  const rows = all ? choices : first
  const more = choices.length - first.length
  const note = role === 'owner' ? listed?.callerLine : ADMIN_AGENT_LOCKED_LINE

  return (
    <SettingsGroup title={ADMIN_AGENT_LABEL} hint={ADMIN_AGENT_PICKER_HINT} settingId="permission-cards.admin-agent" card>
      {error ? (
        <p role="alert" className="px-4 py-3 type-hint text-[var(--color-status-error-soft)]" data-testid="admin-agent-picker-error">
          Couldn&rsquo;t read who the Admin Agent is: {error}
        </p>
      ) : null}
      {rows.map((c, i) => (
        <div key={`${host}:${c.workspace}`}>
          <ChoiceRow
            choice={c}
            scope={scope}
            canFlip={role === 'owner'}
            reload={load}
            onChanged={onChanged}
            more={
              i === 0 && more > 0 ? (
                <button
                  type="button"
                  className="type-hint underline text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)] mt-1"
                  onClick={() => setAll((v) => !v)}
                  aria-expanded={all}
                  data-testid="admin-agent-picker-more"
                >
                  {all ? 'Show fewer' : 'Choose another agent'}
                </button>
              ) : null
            }
          />
          {/* Under the agent it goes with: one that is on, or the one to start with. */}
          {c.answersQuestions !== undefined && (c.on || (c.suggested && !choices.some((x) => x.on))) ? (
            <AdminAgentQuestionsRow
              scope={scope}
              workspace={c.workspace}
              name={c.name}
              admin={c.on}
              on={c.answersQuestions}
              canFlip={role === 'owner'}
              onChange={load}
            />
          ) : null}
        </div>
      ))}
      {listed && note ? (
        <p className={`px-4 py-3 ${SETTING_ROW_HINT}`} data-testid="admin-agent-picker-note">
          {note}
        </p>
      ) : null}
    </SettingsGroup>
  )
}

function ChoiceRow({
  choice: c,
  scope,
  canFlip,
  reload,
  onChanged,
  more,
}: {
  choice: Choice
  scope: ServerScope
  canFlip: boolean
  reload: () => Promise<void>
  onChanged?: () => void
  /** The way to the other agents, on the first row. */
  more: React.ReactNode
}): React.JSX.Element {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [refresh, setRefresh] = useState(false)
  const save = useSaveStatus()

  const flip = async (): Promise<void> => {
    if (busy || !canFlip) return
    // Its answer is about the server it was sent to, and only there.
    const at = scopeHostNow(scope)
    setBusy(true)
    setError(null)
    setRefresh(false)
    try {
      const on = adminAgentOnStep(c.workspace, c.suggested)
      const answer = c.on
        ? await postAdminAgentStep(scope, 'admin-agent/switch', { workspace: c.workspace, mode: 'off' })
        : await postAdminAgentStep(scope, on.route, on.body)
      // Cancelled, or the page is on another server now: nothing to report.
      if (!answer || scopeHostNow(scope) !== at) return
      const about = (answer.adminAgent ?? answer) as { refreshNeeded?: unknown }
      setRefresh(!c.on && about.refreshNeeded === true)
      save.saved()
      onChanged?.()
      await reload()
    } catch (e) {
      if (scopeHostNow(scope) !== at) return
      setError(daemonErrorText(e))
      save.reset()
    } finally {
      setBusy(false)
    }
  }

  return (
    <SettingSwitchRow
      testId={`admin-agent-choice-${c.handle}`}
      control={
        <>
          <SaveNote state={save.state} />
          <Toggle
            checked={c.on}
            onChange={() => void flip()}
            disabled={busy || !canFlip}
            aria-label={`${c.name} is this server's ${ADMIN_AGENT_LABEL}`}
            title={canFlip ? undefined : ADMIN_AGENT_LOCKED_LINE}
          />
        </>
      }
    >
      <div className={SETTING_ROW_LABEL}>
        {c.name}
        {c.suggested ? <Tag className="ml-2">Suggested</Tag> : null}
      </div>
      <div className={ADMIN_HINT}>
        <span className="font-mono">{c.handle}</span>
        {c.suggested ? ` · ${ADMIN_AGENT_SUGGESTED_HINT}` : null}
      </div>
      {canFlip ? <div className={ADMIN_HINT}>{ADMIN_AGENT_SWITCH_HINT}</div> : null}
      {refresh && c.on ? <p className={ADMIN_HINT}>{ADMIN_AGENT_REFRESH}</p> : null}
      {more}
      {error ? (
        <div role="alert" className="type-hint text-[var(--color-status-error-soft)] mt-1" data-testid="admin-agent-choice-error">
          {error}
        </div>
      ) : null}
    </SettingSwitchRow>
  )
}
