// Settings → Access → Permission Cards, under "<product> Admin Agent": what
// the admin agent did, its rules and its limits.
//
// Daemon-first: everything is read from the daemon (admin-agent-record-api)
// and read again on a slow poll while the page is visible. An Owner can
// press; an Admin reads; a Member sees nothing. A server without
// `admin-agent-history-v1` gets nothing new.
//
// With more than one agent, one is chosen at the top and the groups under it
// are that one's.
//
// What it did shows while an agent is on, and after that for as long as
// there is something to show. Rules and limits are of the agents that are
// on: an agent that's off uses neither, and its accepted rules come back as
// proposed when it's turned on again.
//
// The page can move to another server under it (the window's scope is one
// object for every server), so all of it is drawn anew for each server and
// an answer that comes late, or a click meant for the last one, is dropped.

import { useCallback, useEffect, useRef, useState } from 'react'
import { Button, Segmented, Tag, type TagTone } from '@/components/ui'
import { daemonErrorText } from '@/lib/daemon-error'
import { daemonCliGet } from '@/lib/daemon-cli'
import type { ServerScope } from '@/kessel/server-scope'
import { useScopeHost, useServerFeatures } from '@/lib/reread-features'
import { SETTING_LIST_ROW_HOVER, SettingsGroup, SettingsLoadState } from '../controls/SettingControls'
import { parseAdminAgentChoices } from './AdminAgentPicker'
import {
  ADMIN_AGENT_HISTORY_FEATURE,
  appendOlder,
  fetchNewestSteps,
  fetchStepsBefore,
  mergeNewest,
  useStillHere,
  type AdminHistory,
  type AdminRef,
  type AdminStep,
} from './admin-agent-record-api'
import { ADMIN_AGENT_HISTORY_ROW } from '../open-admin-agent-settings'
import { AdminAgentRules } from './AdminAgentRules'
import { AdminAgentLimits } from './AdminAgentLimits'
import { ADMIN_HINT, AgentWords, AskedAgain, Command, When } from './AdminAgentRecordParts'

const POLL_MS = 15_000

type Props = {
  scope: ServerScope
  role: 'owner' | 'admin' | 'member' | null
  /** Bumped by the page when something above changed. */
  nonce?: number
}

export function AdminAgentRecord({ scope, role, nonce = 0 }: Props): React.JSX.Element | null {
  useServerFeatures()
  const host = useScopeHost(scope)
  if (!scope.serverSupports(ADMIN_AGENT_HISTORY_FEATURE) || (role !== 'owner' && role !== 'admin')) return null
  return <Groups key={host} scope={scope} canPress={role === 'owner'} nonce={nonce} />
}

/** For an Admin, who reads all of it and changes none. */
export const ADMIN_READS_LINE = 'Only an Owner can change rules and limits.'

const refs = (all: AdminRef[]): AdminRef[] => [...new Map(all.map((a) => [a.id, a])).values()]

function Groups({ scope, canPress, nonce }: { scope: ServerScope; canPress: boolean; nonce: number }): React.JSX.Element {
  const here = useStillHere(scope)
  // Null: not read yet, or it couldn't be.
  const [on, setOn] = useState<AdminRef[] | null>(null)
  // Admin agents that did something and may be off now, from what was read.
  const [seen, setSeen] = useState<AdminRef[]>([])
  const [picked, setPicked] = useState<string | null>(null)
  // What was read, and of whom: null for the first read, of every agent.
  const [read, setRead] = useState<{ of: string | null; history: AdminHistory } | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [polled, setPolled] = useState(0)
  const count = useRef(0)

  const all = refs([...(on ?? []), ...seen])
  // With one agent, everything there is is its own.
  const shown = all.find((a) => a.id === picked) ?? all[0] ?? null
  const only = all.length > 1 ? (shown?.id ?? null) : null
  // Another agent's rows are never this one's, also when the one shown went
  // off by itself.
  const history = read && (read.of === only || read.of === null) ? read.history : null
  const rowsOf = (h: AdminHistory): AdminStep[] => h.steps.filter((s) => only === null || s.admin.id === only)
  count.current = history?.steps.length ?? 0
  const nowOnly = useRef(only)
  nowOnly.current = only

  // The newest read wins; picking another agent makes the reads before it old.
  const asked = useRef(0)
  const load = useCallback(async (): Promise<void> => {
    const mine = ++asked.current
    const current = (): boolean => mine === asked.current && here()
    await Promise.all([
      daemonCliGet<unknown>(scope, 'admin-agent/list')
        .then((body) => {
          const choices = parseAdminAgentChoices(body)?.choices ?? []
          if (current()) setOn(choices.filter((c) => c.on).map((c) => ({ id: c.workspace, name: c.name })))
        })
        // The group above reads the same list and says why it failed.
        .catch((e) => console.warn('[admin-agent] list failed', e)),
      fetchNewestSteps(scope, count.current, only).then(
        (fresh) => {
          if (!current()) return
          setSeen((known) => refs([...known, ...fresh.steps.map((s) => s.admin)]))
          setRead((r) => ({ of: only, history: mergeNewest(fresh, r?.of === only ? r.history : null) }))
          setError(null)
        },
        (e) => {
          if (current()) setError(daemonErrorText(e))
        },
      ),
    ])
  }, [scope, here, only])

  useEffect(() => {
    void load()
  }, [load, nonce])

  useEffect(() => {
    const id = setInterval(() => {
      if (document.visibilityState === 'hidden') return
      void load()
      setPolled((n) => n + 1)
    }, POLL_MS)
    return () => clearInterval(id)
  }, [load])

  const pick = (id: string): void => {
    if (id === shown?.id) return
    asked.current += 1
    setRead(null)
    setError(null)
    setPicked(id)
  }

  // The first read is of every agent; the rows of the others go at once.
  const steps = history ? rowsOf(history) : []
  const older = async (): Promise<void> => {
    const last = steps.at(-1)
    if (!last || !here()) return
    const page = await fetchStepsBefore(scope, last.id, undefined, only)
    if (!here()) return
    // Only under the row it was asked for: another agent may be shown now, or
    // a fresh read may have put other rows there.
    setRead((r) => (r && nowOnly.current === only && rowsOf(r.history).at(-1)?.id === last.id ? { ...r, history: appendOlder(r.history, page) } : r))
  }

  const isOn = on?.some((a) => a.id === shown?.id) ?? false
  return (
    <>
      {!canPress && shown ? (
        <p className={ADMIN_HINT} data-testid="admin-agent-reads">
          {ADMIN_READS_LINE}
        </p>
      ) : null}
      {on && on.length > 1 ? (
        <p className={ADMIN_HINT} data-testid="admin-agents-count">
          {on.length} Admin Agents. Each has its own changes, rules and limits.
        </p>
      ) : null}
      {all.length > 1 && shown ? (
        <Segmented value={shown.id} onChange={pick} options={all.map((a) => ({ value: a.id, label: a.name }))} aria-label="Which Admin Agent" data-testid="admin-agent-which" />
      ) : null}
      <WhatItDid
        key={`did:${only ?? ''}`}
        history={history && { ...history, steps }}
        error={error}
        agent={shown}
        off={on !== null && !isOn}
        here={here}
        onOlder={older}
        onRetry={() => void load()}
      />
      {shown && isOn ? (
        <>
          <AdminAgentRules key={`rules:${shown.id}`} agent={shown} scope={scope} canPress={canPress} nonce={nonce + polled} />
          <AdminAgentLimits key={`limits:${shown.id}`} agent={shown} scope={scope} canPress={canPress} nonce={nonce + polled} />
        </>
      ) : null}
    </>
  )
}

const HISTORY_HINT = 'Everything it did or asked for, newest first.'

function WhatItDid({
  history,
  error,
  agent,
  off,
  here,
  onOlder,
  onRetry,
}: {
  history: AdminHistory | null
  error: string | null
  agent: AdminRef | null
  /** It isn't on now. */
  off: boolean
  here: () => boolean
  onOlder: () => Promise<void>
  onRetry: () => void
}): React.JSX.Element | null {
  const [busy, setBusy] = useState(false)
  const [moreError, setMoreError] = useState<string | null>(null)
  const steps = history?.steps ?? []
  // Nothing before the first answer, and nothing where there never was one.
  if (!history && !error) return null
  if (history && steps.length === 0 && (off || !agent)) return null
  const name = agent?.name ?? 'your Admin Agent'

  const more = async (): Promise<void> => {
    setBusy(true)
    setMoreError(null)
    try {
      await onOlder()
    } catch (e) {
      if (here()) setMoreError(daemonErrorText(e))
    } finally {
      if (here()) setBusy(false)
    }
  }

  return (
    <SettingsGroup
      title={`What ${name} did`}
      hint={off ? `${name} is off. What it did stays here.` : HISTORY_HINT}
      settingId={ADMIN_AGENT_HISTORY_ROW}
      testId="admin-agent-history"
      card
      state={
        !history ? (
          <SettingsLoadState kind="error" title="Couldn’t read what it did" detail={error} action={<Button onClick={onRetry}>Try again</Button>} testId="admin-agent-history-error" />
        ) : steps.length === 0 ? (
          <SettingsLoadState kind="empty" title={`${name} hasn’t done anything yet.`} testId="admin-agent-history-empty" />
        ) : undefined
      }
    >
      <ul aria-label={`What ${name} did, newest first`} className="divide-y divide-[var(--color-border)]">
        {steps.map((s) => (
          <Step key={s.id} step={s} />
        ))}
      </ul>
      {error || moreError ? (
        <p role="alert" className="px-4 py-3 type-hint text-[var(--color-status-error-soft)]" data-testid="admin-agent-history-stale">
          {moreError ? <>Couldn&rsquo;t read more: {moreError}</> : <>Couldn&rsquo;t read the newest: {error}</>}
        </p>
      ) : null}
      {history?.more ? (
        <div className="px-4 py-3">
          <Button onClick={() => void more()} disabled={busy} data-testid="admin-agent-history-more">
            {busy ? 'Loading…' : 'Show more'}
          </Button>
        </div>
      ) : null}
    </SettingsGroup>
  )
}

/** How a step that changed nothing by itself is marked. A refused one asks
 *  nothing of the person, so it is no alarm. */
const OUTCOME_TAG: Record<string, { text: string; tone: TagTone }> = {
  card: { text: 'Asked you', tone: 'warn' },
  refused: { text: 'Refused', tone: 'neutral' },
  note: { text: 'Suggestion', tone: 'muted' },
  already: { text: 'Nothing to do', tone: 'muted' },
}

function Step({ step: s }: { step: AdminStep }): React.JSX.Element {
  const applied = s.outcome === 'applied'
  const tag = s.undone ? { text: 'Undone', tone: 'muted' as const } : applied ? null : (OUTCOME_TAG[s.outcome] ?? { text: 'Not applied', tone: 'muted' as const })

  return (
    <li className={`px-4 py-3 ${SETTING_LIST_ROW_HOVER}`} data-testid={`admin-agent-step-${s.id}`} data-outcome={s.outcome}>
      <div className="flex items-start justify-between gap-6">
        <div className="flex-1 min-w-0">
          <div className={`type-name break-words ${applied && !s.undone ? 'text-[var(--color-text-primary)]' : 'text-[var(--color-text-secondary)]'}`}>
            <bdi>{s.words}</bdi>
            {tag ? (
              <Tag tone={tag.tone} className="ml-2 align-middle">
                {tag.text}
              </Tag>
            ) : null}
          </div>
          {s.command ? (
            <Command text={s.command} />
          ) : null}
          <p className={ADMIN_HINT}>
            {s.lastAt !== null && s.times > 1 ? <AskedAgain times={s.times} first={s.at} last={s.lastAt} /> : <When at={s.at} />}
            {s.from ? (
              <>
                {' '}
                &middot; acted on {s.from}
                {s.selfReported ? ' (self-reported)' : ''}
              </>
            ) : null}
          </p>
          {s.card ? (
            <p className={ADMIN_HINT} data-testid="admin-agent-step-card">
              {s.card}
            </p>
          ) : null}
        </div>
      </div>
      <AgentWords label="Its reason, in its own words:" text={s.why} agent={s.admin.id} testId="admin-agent-step-why" />
      {s.undone ? (
        <p className={ADMIN_HINT} data-testid="admin-agent-step-undone">
          Undone by {s.undone.by} &middot; <When at={s.undone.at} />
        </p>
      ) : null}
    </li>
  )
}

