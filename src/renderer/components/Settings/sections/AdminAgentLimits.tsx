// "<agent>'s limits" (Settings → Permission Cards): how much the admin agent
// may do per hour or per day, and how much of that is used. An Owner sets
// each from 0 (never) to the server's own maximum, which is also what each
// one starts at. A changed row saves by itself.

import { useCallback, useEffect, useRef, useState } from 'react'
import { Button, Input } from '@/components/ui'
import { daemonErrorText } from '@/lib/daemon-error'
import type { ServerScope } from '@/kessel/server-scope'
import { SaveError, SaveNote, SettingRow, SettingsGroup, SettingsLoadState, useSaveStatus } from '../controls/SettingControls'
import { fetchAdminCaps, postAdminCaps, useStillHere, type AdminCap, type AdminRef } from './admin-agent-record-api'
import { ADMIN_AGENT_LIMITS_ROW } from '../open-admin-agent-settings'

/** What a cap's number counts, by the end of its key (the daemon counts the
 *  last hour, day or minute from now). */
export function usedWords(c: AdminCap): string {
  // Of 0 there is nothing to use: the row says never.
  const n = c.value === 0 ? `${c.used}` : `${c.used} of ${c.value}`
  if (c.key.endsWith('Open')) return `${n} waiting now.`
  const when = c.key.endsWith('Hour') ? 'this hour' : c.key.endsWith('Day') ? 'in the last 24 hours' : c.key.endsWith('Minute') ? 'this minute' : 'now'
  return `${n} used ${when}${c.key.includes('PerTarget') ? ', on the agent with the most' : ''}.`
}

export function AdminAgentLimits({
  agent,
  scope,
  canPress,
  nonce,
}: {
  agent: AdminRef
  scope: ServerScope
  canPress: boolean
  nonce: number
}): React.JSX.Element {
  const here = useStillHere(scope)
  const [caps, setCaps] = useState<AdminCap[] | null>(null)
  const [error, setError] = useState<string | null>(null)

  // The newest read wins; a change makes the reads before it old.
  const asked = useRef(0)
  const load = useCallback(async (): Promise<void> => {
    const mine = ++asked.current
    const current = (): boolean => mine === asked.current && here()
    try {
      const answer = await fetchAdminCaps(scope, agent.id)
      if (!current()) return
      setCaps(answer)
      setError(null)
    } catch (e) {
      if (current()) setError(daemonErrorText(e))
    }
  }, [scope, agent.id, here])

  useEffect(() => {
    void load()
  }, [load, nonce])

  const stored = useCallback((answer: AdminCap[]): void => {
    asked.current += 1
    setCaps(answer)
  }, [])

  // Every cap starts at its maximum.
  const [busy, setBusy] = useState(false)
  // One change at a time, of a row or of all: each answer is the whole list.
  // Taken at the press, before anything is drawn again.
  const taken = useRef(false)
  const change = useCallback(
    async (caps: Record<string, number>): Promise<AdminCap[] | null> => {
      if (taken.current || !here()) return null
      taken.current = true
      setBusy(true)
      try {
        const answer = await postAdminCaps(scope, agent.id, caps)
        return here() ? answer : null
      } finally {
        taken.current = false
        if (here()) setBusy(false)
      }
    },
    [scope, agent.id, here],
  )
  // Goes up when all went back: what was typed and not saved goes with it.
  const [round, setRound] = useState(0)
  const back = useSaveStatus()
  const lowered = (caps ?? []).filter((c) => c.value !== c.max)
  const backToDefaults = async (): Promise<void> => {
    if (busy || lowered.length === 0) return
    back.reset()
    try {
      const answer = await change(Object.fromEntries(lowered.map((c) => [c.key, c.max])))
      if (!answer) return
      stored(answer)
      setRound((n) => n + 1)
      back.saved()
    } catch (e) {
      if (here()) back.failed(new Error(daemonErrorText(e)))
    }
  }

  return (
    <SettingsGroup
      title={`${agent.name}’s limits`}
      hint={`How much ${agent.name} may do per hour or per day. Past a limit it has to wait or ask you.`}
      settingId={ADMIN_AGENT_LIMITS_ROW}
      testId="admin-agent-limits"
      action={
        canPress && caps ? (
          <div className="flex items-center gap-2">
            <SaveNote state={back.state} />
            {lowered.length > 0 ? (
              <Button variant="quiet" onClick={() => void backToDefaults()} disabled={busy} data-testid="admin-agent-limits-defaults">
                Set all back to the defaults
              </Button>
            ) : null}
          </div>
        ) : undefined
      }
      notice={typeof back.state === 'object' ? <SaveError state={back.state} /> : undefined}
      card
      state={
        caps ? undefined : error ? (
          <SettingsLoadState kind="error" title="Couldn’t read its limits" detail={error} action={<Button onClick={() => void load()}>Try again</Button>} testId="admin-agent-limits-error" />
        ) : (
          <SettingsLoadState kind="loading" title="Loading its limits…" />
        )
      }
    >
      {error ? (
        <p role="alert" className="px-4 py-3 type-hint text-[var(--color-status-error-soft)]">
          Couldn&rsquo;t read its limits again: {error}
        </p>
      ) : null}
      {(caps ?? []).map((c) => (
        <CapRow key={`${c.key}:${round}`} cap={c} canPress={canPress} busy={busy} change={change} here={here} onStored={stored} />
      ))}
    </SettingsGroup>
  )
}

function CapRow({
  cap: c,
  canPress,
  busy,
  change,
  here,
  onStored,
}: {
  cap: AdminCap
  canPress: boolean
  /** A change is on its way, this row's or another. */
  busy: boolean
  /** Send one; null: another is on its way, or the page moved on. */
  change: (caps: Record<string, number>) => Promise<AdminCap[] | null>
  here: () => boolean
  onStored: (caps: AdminCap[]) => void
}): React.JSX.Element {
  // What is typed and not saved; null follows the server's value.
  const [draft, setDraft] = useState<string | null>(null)
  const save = useSaveStatus()
  // Save and Undo go with the change: the field takes the keyboard back.
  const field = useRef<HTMLInputElement>(null)
  const shown = draft ?? String(c.value)
  const next = /^\d+$/.test(shown.trim()) ? Number(shown) : null
  const fits = next !== null && next <= c.max
  const changed = draft !== null && next !== c.value

  const store = async (): Promise<void> => {
    if (busy || !changed || !fits || next === null) return
    save.reset()
    try {
      const answer = await change({ [c.key]: next })
      if (!answer) return
      setDraft(null)
      onStored(answer)
      save.saved()
      field.current?.focus()
    } catch (e) {
      if (here()) save.failed(new Error(daemonErrorText(e)))
    }
  }

  return (
    <SettingRow
      label={c.label}
      hint={`${usedWords(c)} The most you can set is ${c.max}.`}
      testId={`admin-agent-limit-${c.key}`}
      below={
        changed && !fits ? (
          <p role="alert" className="type-hint text-[var(--color-status-error-soft)]">
            Type a whole number from 0 to {c.max}.
          </p>
        ) : typeof save.state === 'object' ? (
          <SaveError state={save.state} />
        ) : undefined
      }
    >
      <SaveNote state={save.state} />
      {canPress ? (
        <>
          {changed ? (
            <>
              <Button variant="quiet" onClick={() => {
                  save.reset()
                  setDraft(null)
                  field.current?.focus()
                }} disabled={busy} aria-label={`Undo: ${c.label}`}>
                Undo
              </Button>
              <Button onClick={() => void store()} disabled={busy || !fits} aria-label={`Save: ${c.label}`}>
                Save
              </Button>
            </>
          ) : null}
          {next === 0 ? <span className="type-hint text-[var(--color-text-secondary)]">never</span> : null}
          <Input
            ref={field}
            type="number"
            min={0}
            max={c.max}
            step={1}
            value={shown}
            readOnly={busy}
            aria-label={c.label}
            aria-invalid={changed && !fits ? true : undefined}
            onChange={(e) => {
              save.reset()
              // What the server says is no draft: the field follows it again.
              setDraft(e.target.value.trim() === String(c.value) ? null : e.target.value)
            }}
            onKeyDown={(e) => {
              if (e.key === 'Enter') void store()
            }}
            className="w-16 text-center type-control"
          />
        </>
      ) : (
        <span className="type-row text-[var(--color-text-primary)] tabular-nums">{c.value === 0 ? '0 · never' : c.value}</span>
      )}
    </SettingRow>
  )
}
