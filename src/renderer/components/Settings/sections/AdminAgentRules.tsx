// "<agent>'s rules" (Settings → Permission Cards): what the admin agent may
// do without asking. The agent proposes a rule; only an Owner accepts,
// rejects or removes one, with one click. The server's words say what a rule
// allows; how it was written is a quote under them. Each has its number, the
// one the record names ("acted on its rule 3"). The daemon tells the agent
// the outcome.

import { useCallback, useEffect, useRef, useState } from 'react'
import { Button, Tag } from '@/components/ui'
import { daemonErrorText } from '@/lib/daemon-error'
import type { ServerScope } from '@/kessel/server-scope'
import { SettingsGroup, SettingsLoadState } from '../controls/SettingControls'
import { fetchAdminRules, postAdminRule, useStillHere, type AdminRef, type AdminRule, type RuleOp } from './admin-agent-record-api'
import { ADMIN_AGENT_RULES_ROW } from '../open-admin-agent-settings'
import { ADMIN_HINT, AgentWords, When } from './AdminAgentRecordParts'

const AFTER: Record<RuleOp, string> = { accept: 'accepted', reject: 'rejected', remove: 'removed' }
const newestFirst = (a: AdminRule, b: AdminRule): number => b.id - a.id

export function AdminAgentRules({
  agent,
  scope,
  canPress,
  nonce,
}: {
  agent: AdminRef
  scope: ServerScope
  canPress: boolean
  nonce: number
}): React.JSX.Element | null {
  const here = useStillHere(scope)
  const [rules, setRules] = useState<AdminRule[] | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [failed, setFailed] = useState<{ id: number; text: string } | null>(null)
  /** What the last press did; `undo`: the rule it accepted. */
  const [said, setSaid] = useState<{ text: string; done: boolean; undo?: AdminRule } | null>(null)
  const [earlier, setEarlier] = useState(false)

  // The newest read wins; a decision makes the reads before it old.
  const asked = useRef(0)
  const load = useCallback(async (): Promise<void> => {
    const mine = ++asked.current
    const current = (): boolean => mine === asked.current && here()
    try {
      const answer = await fetchAdminRules(scope, agent.id)
      if (!current()) return
      setRules(answer)
      setError(null)
    } catch (e) {
      if (current()) setError(daemonErrorText(e))
    }
  }, [scope, agent.id, here])

  useEffect(() => {
    void load()
  }, [load, nonce])

  // The pressed button goes with its row: what happened takes the
  // keyboard's place.
  const line = useRef<HTMLDivElement>(null)
  useEffect(() => {
    if (said) line.current?.focus()
  }, [said])

  const decide = async (rule: AdminRule, op: RuleOp): Promise<void> => {
    if (busy || !here()) return
    setBusy(true)
    setFailed(null)
    setSaid(null)
    try {
      const changed = await postAdminRule(scope, agent.id, op, rule.id)
      if (!here()) return
      asked.current += 1
      if (changed) setRules((all) => all && all.map((r) => (r.id === rule.id ? { ...r, state: AFTER[op], decidedAt: Math.floor(Date.now() / 1000) } : r)))
      setSaid(
        !changed
          ? { text: 'Someone already decided this rule.', done: false }
          : op === 'accept'
            ? { text: `Rule ${rule.id} accepted. ${agent.name} may act on it from now on.`, done: true, undo: rule }
            : op === 'reject'
              ? { text: `Rule ${rule.id} rejected. ${agent.name} asks you first.`, done: true }
              : { text: `Removed rule ${rule.id} \u2018${rule.words}\u2019. ${agent.name} asks you first from now on.`, done: true },
      )
      await load()
    } catch (e) {
      if (here()) setFailed({ id: rule.id, text: daemonErrorText(e) })
    } finally {
      if (here()) setBusy(false)
    }
  }

  if (!rules && !error) return null
  const of = (state: string): AdminRule[] => (rules ?? []).filter((r) => r.state === state).sort(newestFirst)
  const proposed = of('proposed')
  const accepted = of('accepted')
  const past = (rules ?? []).filter((r) => r.state !== 'proposed' && r.state !== 'accepted').sort(newestFirst)

  const row = (r: AdminRule): React.JSX.Element => {
    const open = r.state === 'proposed'
    const live = r.state === 'accepted'
    const button = (op: RuleOp, label: string): React.JSX.Element => (
      <Button variant={op === 'accept' ? 'accent' : 'quiet'} onClick={() => void decide(r, op)} disabled={busy} aria-label={`${label}: ${r.words}`}>
        {label}
      </Button>
    )
    return (
      <li key={r.id} className="px-4 py-3" data-testid={`admin-agent-rule-${r.id}`} data-state={r.state}>
        <div className="flex items-start justify-between gap-6">
          <div className="flex-1 min-w-0">
            <div className={`type-name break-words ${open || live ? 'text-[var(--color-text-primary)]' : 'text-[var(--color-text-secondary)]'}`}>
              <bdi>{r.words}</bdi>
              {live ? null : (
                <Tag tone={open ? 'warn' : 'muted'} className="ml-2 align-middle">
                  {open ? 'Proposed' : r.state === 'rejected' ? 'Rejected' : 'Removed'}
                </Tag>
              )}
            </div>
            <AgentWords label="As it was written:" text={r.text} agent={agent.id} testId="admin-agent-rule-text" />
            <p className={ADMIN_HINT}>
              Rule {r.id} &middot; {live ? 'Accepted ' : open ? 'Proposed ' : r.state === 'rejected' ? 'Rejected ' : 'Removed '}
              <When at={open ? r.proposedAt : (r.decidedAt ?? r.proposedAt)} />
            </p>
            {failed?.id === r.id ? (
              <p role="alert" className="type-hint text-[var(--color-status-error-soft)] mt-1" data-testid="admin-agent-rule-error">
                Couldn&rsquo;t change this rule: {failed.text}
              </p>
            ) : null}
          </div>
          {canPress && (open || live) ? (
            <div className="flex items-center gap-2 flex-shrink-0">
              {open ? (
                <>
                  {button('reject', 'Reject')}
                  {button('accept', 'Accept')}
                </>
              ) : (
                button('remove', 'Remove')
              )}
            </div>
          ) : null}
        </div>
      </li>
    )
  }

  const current = [...proposed, ...accepted]
  return (
    <SettingsGroup
      title={`${agent.name}’s rules`}
      hint={`What ${agent.name} may do without asking you. It can propose a rule; none counts until an Owner accepts it.`}
      settingId={ADMIN_AGENT_RULES_ROW}
      testId="admin-agent-rules"
      card
      state={
        !rules ? (
          <SettingsLoadState kind="error" title="Couldn’t read its rules" detail={error} action={<Button onClick={() => void load()}>Try again</Button>} testId="admin-agent-rules-error" />
        ) : rules.length === 0 ? (
          <SettingsLoadState kind="empty" title={`${agent.name} has no rules yet.`} testId="admin-agent-rules-empty" />
        ) : undefined
      }
    >
      {said ? (
        <div className="flex items-center justify-between gap-6 px-4 py-3">
          <div ref={line} tabIndex={-1} role="status" className="flex-1 min-w-0 type-hint leading-relaxed break-words text-[var(--color-text-secondary)] outline-none" data-testid="admin-agent-rules-said">
            {said.done ? (
              <span aria-hidden="true" className="mr-1.5 text-[var(--color-status-ok-soft)]">
                &#10003;
              </span>
            ) : null}
            <bdi>{said.text}</bdi>
          </div>
          {said.undo && canPress && accepted.some((r) => r.id === said.undo?.id) ? (
            <Button onClick={() => said.undo && void decide(said.undo, 'remove')} disabled={busy} aria-label={`Undo: ${said.undo.words}`} data-testid="admin-agent-rules-undo">
              Undo
            </Button>
          ) : null}
        </div>
      ) : null}
      {error ? (
        <p role="alert" className="px-4 py-3 type-hint text-[var(--color-status-error-soft)]">
          Couldn&rsquo;t read its rules again: {error}
        </p>
      ) : null}
      {current.length > 0 ? (
        <ul aria-label={`${agent.name}’s rules, proposed ones first`} className="divide-y divide-[var(--color-border)]">
          {current.map(row)}
        </ul>
      ) : (
        <p className={`px-4 py-3 ${ADMIN_HINT}`}>No rules now.</p>
      )}
      {past.length > 0 ? (
        <div className="px-4 py-3">
          <Button onClick={() => setEarlier((v) => !v)} aria-expanded={earlier} data-testid="admin-agent-rules-earlier">
            {earlier ? 'Hide earlier ones' : 'Show earlier ones'}
          </Button>
        </div>
      ) : null}
      {earlier && past.length > 0 ? (
        <ul aria-label="Rejected and removed rules" className="divide-y divide-[var(--color-border)]">
          {past.map(row)}
        </ul>
      ) : null}
    </SettingsGroup>
  )
}
