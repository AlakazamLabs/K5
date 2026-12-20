// Retire an agent, or bring a retired one back (stores/retire-agent-dialog).
// The daemon does the work and decides who may; this asks for the note and
// who to ask instead, and shows its answer.

import React, { useEffect, useId, useState } from 'react'
import { Button, Callout, DialogFrame, DialogScrim, Input } from '@/components/ui'
import { SettingDropdown } from '@/components/Settings/controls/SettingControls'
import { primaryScope, type ServerScope } from '@/kessel/server-scope'
import { isHostSwitchedError } from '@/lib/daemon-cli'
import { useRetireRights } from './retire-rights'
import {
  errorWords,
  NOTE_MAX,
  offRows,
  planSentences,
  refusalLine,
  retireAgent,
  retiredOn,
  retiredRefusals,
  retirePreview,
  RETIRE_KEEPS,
  unretireAgent,
  workingAgents,
  type Refusal,
  type RetirePreview,
  type StillOff,
} from '@/lib/agent-retire'
import { REMOVE_WORKSPACE_Z } from '@/lib/overlay-layers'
import { useProjectsStore, type ProjectWithWorkspaces } from '@/stores/projects'
import { useRetireAgentDialogStore } from '@/stores/retire-agent-dialog'

const NOBODY = ''
const OTHER_SERVER = '::'

export default function RetireAgentDialog(): React.JSX.Element | null {
  const projectId = useRetireAgentDialogStore((s) => s.projectId)
  const project = useProjectsStore((s) => s.projects.find((p) => p.id === projectId))
  if (!projectId || !project) return null
  return <Asked key={projectId} project={project} />
}

/** What it was opened for stays: the list can say the agent is retired (or
 *  back) before the answer to this dialog's own request is in. */
function Asked({ project }: { project: ProjectWithWorkspaces }): React.JSX.Element {
  const [wasRetired] = useState(!!project.retired)
  // The server it was opened on, by its connection. The window's scope
  // follows the window, so each request first checks the window is still
  // there (a switch also closes the dialog: stores/retire-agent-dialog).
  const [opened] = useState(() => primaryScope().connectionKey)
  const scope = primaryScope()
  const onItsServer = (): boolean => primaryScope().connectionKey === opened
  return wasRetired ? (
    <BringBack project={project} scope={scope} onItsServer={onItsServer} />
  ) : (
    <Retire project={project} scope={scope} onItsServer={onItsServer} />
  )
}

interface DialogProps {
  project: ProjectWithWorkspaces
  scope: ServerScope
  /** False once the window moved to another server. */
  onItsServer: () => boolean
}

/** A request's error as words, or `null` when the window moved to another
 *  server meanwhile (the dialog closes with it). */
function problemOf(e: unknown): string | null {
  return isHostSwitchedError(e) ? null : errorWords(e)
}

function RetireDialogShell({ title, held, children }: { title: string; held: boolean; children: React.ReactNode }): React.JSX.Element {
  const close = useRetireAgentDialogStore((s) => s.close)
  const titleId = useId()
  return (
    <DialogScrim zIndex={REMOVE_WORKSPACE_Z} className="no-drag">
      <DialogFrame
        zIndex={REMOVE_WORKSPACE_Z + 1}
        onCancel={close}
        cancelHeld={held}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        className="w-[460px] max-w-[calc(var(--k2-vw)-2rem)] p-5 flex flex-col gap-4"
      >
        <h2 id={titleId} className="type-heading text-[var(--color-text-primary)] pr-6">
          {title}
        </h2>
        {children}
      </DialogFrame>
    </DialogScrim>
  )
}

function Problem({ text }: { text: string | null }): React.JSX.Element | null {
  if (!text) return null
  return (
    <Callout tone="error">
      <p role="alert" className="whitespace-pre-wrap">{text}</p>
    </Callout>
  )
}

function Retire({ project, scope, onItsServer }: DialogProps): React.JSX.Element {
  const close = useRetireAgentDialogStore((s) => s.close)
  const projects = useProjectsStore((s) => s.projects)
  const [pick, setPick] = useState(NOBODY)
  const [address, setAddress] = useState('')
  const [note, setNote] = useState('')
  const [preview, setPreview] = useState<RetirePreview | null>(null)
  const [problem, setProblem] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const noteId = useId()
  const addressId = useId()

  useEffect(() => {
    let gone = false
    retirePreview(scope, project.path)
      .then((p) => {
        if (!gone) setPreview(p)
      })
      .catch((e) => {
        if (!gone) setProblem(problemOf(e))
      })
    return () => {
      gone = true
    }
  }, [scope, project.path])

  const others = workingAgents(projects).filter((p) => p.id !== project.id && p.handle)
  const options = [
    { value: NOBODY, label: 'Nobody' },
    // Two agents with one name: each with its handle too.
    ...others.map((p) => ({
      value: p.handle as string,
      label: others.filter((o) => o.name === p.name).length > 1 ? `${p.name} (@${p.handle})` : p.name,
    })),
    { value: OTHER_SERVER, label: 'An agent on another server…' },
  ]
  const successor = pick === OTHER_SERVER ? address.trim() : pick
  const ready = preview !== null && !busy && (pick !== OTHER_SERVER || successor !== '')

  const retire = async (): Promise<void> => {
    if (!onItsServer()) return close()
    setBusy(true)
    setProblem(null)
    try {
      await retireAgent(scope, project.path, { note: note.trim(), successor })
      close()
      await useProjectsStore.getState().fetchProjects()
    } catch (e) {
      setProblem(problemOf(e))
      setBusy(false)
    }
  }

  return (
    <RetireDialogShell title={`Retire ${project.name}?`} held={busy}>
      <p className="type-row text-[var(--color-text-secondary)]">{RETIRE_KEEPS}</p>
      <div className="flex flex-col gap-1">
        <span className="type-row text-[var(--color-text-primary)]">Who to ask instead</span>
        <SettingDropdown
          value={pick}
          options={options}
          onChange={setPick}
          menuAlign="left"
          fullWidth
          disabled={busy}
          ariaLabel="Who to ask instead"
        />
        {pick === OTHER_SERVER ? (
          <>
            <label htmlFor={addressId} className="sr-only">
              Its address
            </label>
            <Input
              id={addressId}
              value={address}
              onChange={(e) => setAddress(e.target.value)}
              placeholder="agent::server.example.com"
              spellCheck={false}
              autoComplete="off"
              autoCapitalize="off"
              disabled={busy}
              className="mt-1"
            />
          </>
        ) : null}
      </div>
      <div className="flex flex-col gap-1">
        <label htmlFor={noteId} className="type-row text-[var(--color-text-primary)]">
          Note
        </label>
        <Input
          id={noteId}
          value={note}
          onChange={(e) => setNote(e.target.value)}
          maxLength={NOTE_MAX}
          placeholder="Moved to the new server in December"
          disabled={busy}
        />
        <p className="type-hint text-[var(--color-text-secondary)]">
          Anyone who messages {project.name} sees this note and who to ask, agents on paired servers too.
        </p>
      </div>
      {preview ? (
        <ul className="type-hint text-[var(--color-text-secondary)] flex flex-col gap-1" data-testid="retire-plan">
          {[...planSentences(preview.plan), ...preview.warnings].map((s, i) => (
            <li key={i}>{s}</li>
          ))}
        </ul>
      ) : null}
      <Problem text={problem} />
      <div className="flex justify-end gap-2">
        <Button variant="ghost" onClick={close} disabled={busy}>
          Cancel
        </Button>
        <Button variant="danger" onClick={() => void retire()} disabled={!ready}>
          {busy ? 'Retiring…' : 'Retire'}
        </Button>
      </div>
    </RetireDialogShell>
  )
}

function BringBack({ project, scope, onItsServer }: DialogProps): React.JSX.Element {
  const close = useRetireAgentDialogStore((s) => s.close)
  const projects = useProjectsStore((s) => s.projects)
  const [refusals, setRefusals] = useState<Refusal[] | null>(null)
  const [problem, setProblem] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [off, setOff] = useState<StillOff | null>(null)
  const info = project.retired
  const rights = useRetireRights()

  useEffect(() => {
    let gone = false
    retiredRefusals(scope, project.path)
      .then((r) => {
        if (!gone) setRefusals(r)
      })
      .catch((e) => {
        if (!gone) setProblem(problemOf(e))
      })
    return () => {
      gone = true
    }
  }, [scope, project.path])

  const bringBack = async (): Promise<void> => {
    setBusy(true)
    setProblem(null)
    if (!onItsServer()) return close()
    try {
      const off = await unretireAgent(scope, project.path)
      if (!onItsServer()) return close()
      setOff(off)
      setBusy(false)
      await useProjectsStore.getState().fetchProjects()
    } catch (e) {
      setProblem(problemOf(e))
      setBusy(false)
    }
  }

  const successor = projects.find((p) => p.handle && p.handle === info?.successor)?.name ?? info?.successor
  const facts: [string, string][] = []
  if (info) facts.push(['Retired', retiredOn(info.at)])
  if (successor) facts.push(['Ask instead', successor])
  if (info?.note) facts.push(['Note', info.note])

  if (off) {
    return (
      <RetireDialogShell title={`${project.name} can work here again`} held={false}>
        <p className="type-row text-[var(--color-text-secondary)]">
          These are still off. Turn on what {project.name} should do again.
        </p>
        <dl className="flex flex-col gap-3 type-row max-h-64 overflow-y-auto" data-testid="still-off">
          {offRows(off, project.name).map((r) => (
            <div key={r.what} className="flex flex-col gap-0.5">
              <dt className="text-[var(--color-text-primary)] break-words">
                {r.names.length > 0 ? `${r.what}: ${r.names.join(', ')}` : r.what}
              </dt>
              <dd className="type-hint text-[var(--color-text-secondary)]">{r.where}</dd>
            </div>
          ))}
        </dl>
        <div className="flex justify-end">
          <Button variant="accent" onClick={close}>
            Done
          </Button>
        </div>
      </RetireDialogShell>
    )
  }

  return (
    <RetireDialogShell title={`${project.name} is retired`} held={busy}>
      <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 type-row">
        {facts.map(([k, v]) => (
          <React.Fragment key={k}>
            <dt className="text-[var(--color-text-secondary)]">{k}</dt>
            <dd className="text-[var(--color-text-primary)] break-words min-w-0">{v}</dd>
          </React.Fragment>
        ))}
      </dl>
      {refusals && refusals.length > 0 ? (
        <div className="flex flex-col gap-1" data-testid="retired-refusals">
          <span className="type-row text-[var(--color-text-primary)]">Still trying to reach it</span>
          <ul className="type-hint text-[var(--color-text-secondary)] flex flex-col gap-0.5 max-h-32 overflow-y-auto">
            {refusals.map((r) => (
              <li key={`${r.sender} ${r.path}`}>{refusalLine(r)}</li>
            ))}
          </ul>
        </div>
      ) : null}
      <p className="type-hint text-[var(--color-text-secondary)]">
        {rights.may ? null : 'The owner or an admin can bring it back. '}
        Bring it back and it can work here again. Its heartbeats, reminders, jobs and permissions stay off until you turn
        them on.
      </p>
      <Problem text={problem} />
      <div className="flex justify-end gap-2">
        <Button variant="ghost" onClick={close} disabled={busy}>
          Close
        </Button>
        {rights.may ? (
          <Button variant="accent" onClick={() => void bringBack()} disabled={busy}>
            {busy ? 'Bringing back…' : 'Bring back'}
          </Button>
        ) : null}
      </div>
    </RetireDialogShell>
  )
}
