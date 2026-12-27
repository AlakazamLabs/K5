// "Admin Agent" for one agent (prd-k5-admin-agent-v3 §6.2): the
// top row of the Agent tab's Permissions. On: this agent manages the other
// agents' permissions with its own judgement and what its person tells it.
//
// Daemon-first: the row is drawn only while the server's `/boot-status`
// lists `admin-agents-v1` (the server switch reads on); its state is whether
// `GET /cli/admin-agent/list?workspace=` names this workspace. Owner only, both ways
// (an Admin sees it read-only; a Member never sees it). A flip posts
// `POST /cli/admin-agent/switch {workspace, mode}`. On a Mac or Windows PC
// the daemon asks this computer's own check on the request; on a server
// with no prompt of its own it answers `vault_presence_required` with the
// step's `confirm`, which this row takes through the vault confirm (an owner
// login's password) and sends again with its token.
//
// It needs no folder fence, on any system. The same read says what the row
// tells the person about this computer: whether it knows by itself which
// agent is calling (`knowsCaller`), whether a fence can be suggested, as a
// setting of its own (`fenceSuggested`), and whether the agent's chat needs a
// refresh before its admin commands work (`refreshNeeded`), and whether its
// fence waits for its next chat (`fenceNextChat`). An older server sends
// none of them and the row says nothing.
//
// In the Agent drawer (`compact`) there's no room for the hint, so the row's
// label says what the switch does, as the rows below it do, and an Admin
// gets one line saying who can change it. Settings keeps the name and hint.
//
// 0.47.5: while the server switch is off but the server takes Kessel's
// setup step (`admin-agent-setup-v1`), the server's Kessel shows the same
// row off; an Owner turning it on takes that step
// (`POST /cli/admin-agent/setup`), the one the Kessel sheet's line takes.
// So a Kessel made without the line (no way to confirm it's the Owner then)
// can be turned on later. Where there is still no way, the daemon's plain
// words show under the row.
//
// 0.47.7: on a server whose list names the agents an Owner can choose
// (`choices`, the picker's read), every one of them shows the row off, and
// an Owner turns it on with the picker's own step ([`adminAgentOnStep`]):
// the server's own agent by its setup step, any other with the server's
// switch in the same step. A server that names no choices: Kessel only, as
// before.

import { useCallback, useEffect, useId, useRef, useState } from 'react'
import { Toggle } from '@/components/ui'
import { fetchViewerRole } from '@/components/Presence/PresenceKickButton'
import { daemonErrorText } from '@/lib/daemon-error'
import { daemonCliGet, daemonCliPost, presenceConfirm } from '@/lib/daemon-cli'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { CLI_NAME, PRODUCT_NAME } from '@/lib/brand'
import { noteSwitchChanged, rereadServerFeatures, scopeHostNow, useScopeHost, useServerFeatures } from '@/lib/reread-features'
import type { ServerScope } from '@/kessel/server-scope'
import type { ProjectWithWorkspaces } from '@/stores/projects'
import { useFirstRunStore } from '@/stores/first-run'
import { ADMIN_AGENT_QUESTIONS_FEATURE, AdminAgentQuestionsRow } from './AdminAgentQuestionsRow'
import { SETTING_ROW_HINT, SETTING_ROW_LABEL, SaveNote, SettingSwitchRow, SettingsGroup, useSaveStatus } from '../controls/SettingControls'

/** The boot-status key the row waits for. */
export const ADMIN_AGENTS_FEATURE = 'admin-agents-v1' as const
/** The server takes Kessel's setup step (the Kessel sheet's line, and the
 *  server's Kessel's row while the server switch is off). */
export const ADMIN_AGENT_SETUP_FEATURE = 'admin-agent-setup-v1' as const
export const ADMIN_AGENT_ROW = 'projects.admin-agent'
/** The same words in every brand; a search for "<product> Admin Agent"
 *  still finds it (the rows' keywords). */
export const ADMIN_AGENT_LABEL = 'Admin Agent'
/** The row's label in the Agent drawer, which hides the hint. */
export const ADMIN_AGENT_DRAWER_LABEL = 'Let this agent manage other agents’ permissions'
/** In the drawer, under the label, for someone who sees the row but can't change it. */
export const ADMIN_AGENT_LOCKED_LINE = 'Only an Owner can change this.'
/** K5 Onboarding's tour anchor on the row. */
export const ADMIN_AGENT_TOUR = 'agent-panel-admin-agent'
export const ADMIN_AGENT_HINT =
  "This agent can manage your other agents' permissions with its own judgement and what you tell it. You're told of every change, and most can be undone. It never changes itself, other admin agents, secrets, logins, roles or billing."

/** Where the computer can't vouch for who calls (a Mac, a Windows PC, a Linux
 *  server whose root helper doesn't place the agents' sessions). */
export const ADMIN_AGENT_CALLER_TRUSTED = `On this computer, ${PRODUCT_NAME}'s rules guide this agent like trusted staff; the computer itself can't check which agent is calling.`
/** Its fence is on and its running chat started before that. */
export const ADMIN_AGENT_FENCE_NEXT = 'Its folder fence starts with its next chat: the one running now started before it.'
export const ADMIN_AGENT_REFRESH = 'Refresh its chat first: it started before this server could tell its agents apart, so its admin commands wait for that.'

/** The sentence for the daemon's `knowsCaller`: only what a person should
 *  weigh, so nothing where the computer knows, or the daemon doesn't say. */
export function adminAgentCallerLine(knowsCaller: unknown): string | null {
  return knowsCaller === false ? ADMIN_AGENT_CALLER_TRUSTED : null
}

type Role = 'owner' | 'admin' | 'member'

/** Who sees the row and who may flip it (Owner only, both ways). */
export function adminAgentRights(role: Role | null): { show: boolean; canFlip: boolean } {
  if (role === 'member') return { show: false, canFlip: false }
  return { show: true, canFlip: role === 'owner' }
}

/** What the server says about this agent here (`list` and `switch` on). */
type About = { knowsCaller?: unknown; fenceSuggested?: unknown; fenceNextChat?: unknown; refreshNeeded?: unknown; answersQuestions?: unknown }
type ListAnswer = About & { agents?: { workspace?: unknown }[] }
type Confirm = { action?: unknown; secretId?: unknown }

/** The step's confirm when `err` is the daemon's "needs this computer's own
 *  check" refusal for an admin-agent step, else null. */
function adminConfirmOf(err: unknown): { action: string; secretId: string } | null {
  if (!(err instanceof DaemonHttpError) || err.code !== 'vault_presence_required') return null
  const c = (err.body as { confirm?: Confirm } | null)?.confirm
  if (!c || (c.action !== 'admin-agent' && c.action !== 'admin-agents') || typeof c.secretId !== 'string' || c.secretId === '') return null
  return { action: c.action, secretId: c.secretId }
}

/** Post one admin-agent step; where the daemon asks for the owner's own
 *  check, show the app's "Confirm it's you" sheet (as the other switches
 *  raise it) and post it again with its token. Null: the sheet was
 *  cancelled, so nothing changed. */
export async function postAdminAgentStep(scope: ServerScope, route: string, body: Record<string, unknown>): Promise<Record<string, unknown> | null> {
  // Each request goes to the server the step started on, or none does.
  const at = scopeHostNow(scope)
  const answer = await (async () => {
    try {
      return await daemonCliPost<Record<string, unknown>>(scope, route, body)
    } catch (e) {
      const ask = adminConfirmOf(e)
      if (!ask) throw e
      const token = await presenceConfirm(scope, ask)
      return token && scopeHostNow(scope) === at ? daemonCliPost<Record<string, unknown>>(scope, route, { ...body, confirmToken: token }) : null
    }
  })()
  // Turning one on can turn the server's switch on with it, and every
  // agent's row follows that. Off leaves what it lists alone, but the
  // Sessions pane's offer to answer follows it too.
  if (answer && body.mode !== 'off') await rereadServerFeatures(scope)
  else if (answer) noteSwitchChanged()
  return answer
}

/** The step that turns `workspace` on while the server switch is off, as
 *  the picker takes it: the server's own agent (`own`) by its setup step,
 *  any other with the server's switch in the same step. */
export function adminAgentOnStep(workspace: string, own: boolean): { route: string; body: Record<string, unknown> } {
  return own ? { route: 'admin-agent/setup', body: {} } : { route: 'admin-agent/switch', body: { workspace, mode: 'on', server: true } }
}

/** `workspace` among the list's `choices`: `own` when it is the server's
 *  own agent (`suggested`); null when the list names choices without it;
 *  undefined when the server names no choices (before 0.47.7). */
export function adminAgentChoiceFor(body: unknown, workspace: string): { own: boolean } | null | undefined {
  const choices = (body as { choices?: unknown } | null)?.choices
  if (!Array.isArray(choices)) return undefined
  const c = choices.find((x) => (x as { workspace?: unknown } | null)?.workspace === workspace) as { suggested?: unknown } | undefined
  return c ? { own: c.suggested === true } : null
}

/** The server's Kessel, from the setup status (`kesselSeat`, else the live
 *  `kessel`); null when unknown. Loads the status when `enabled` and
 *  nothing has yet. */
export function useServerKesselId(scope: ServerScope, enabled: boolean): string | null {
  const doc = useFirstRunStore((s) => s.entries[scope.id]?.doc ?? null)
  const known = useFirstRunStore((s) => scope.id in s.entries)
  useEffect(() => {
    if (enabled && !known) void useFirstRunStore.getState().load(scope)
  }, [enabled, known, scope])
  return doc?.kesselSeat?.workspaceId ?? doc?.kessel?.workspaceId ?? null
}

/** Draw the row for `projectId`: the server switch is on, or it is the
 *  server's Kessel on a server that takes the setup step. */
export function adminAgentRowShown(listed: boolean, setupStep: boolean, projectId: string, kesselId: string | null): boolean {
  return listed || (setupStep && kesselId !== null && kesselId === projectId)
}

/** Settings → an agent → Permissions: the row in its own group, drawn while
 *  the server switch is on, or (switch off) when the row itself shows. */
export function AdminAgentGroup({ project, scope }: { project: ProjectWithWorkspaces; scope: ServerScope }): React.JSX.Element | null {
  useServerFeatures()
  const listed = scope.serverSupports(ADMIN_AGENTS_FEATURE)
  if (!listed) return <AdminAgentOffRow project={project} scope={scope} compact={false} group />
  return (
    <SettingsGroup title={ADMIN_AGENT_LABEL} card>
      <AgentAdminAgentToggle project={project} scope={scope} />
    </SettingsGroup>
  )
}

export function AgentAdminAgentToggle({
  project,
  scope,
  compact = false,
}: {
  project: ProjectWithWorkspaces
  scope: ServerScope
  compact?: boolean
}): React.JSX.Element | null {
  useServerFeatures()
  const listed = scope.serverSupports(ADMIN_AGENTS_FEATURE)
  const [role, setRole] = useState<Role | null>(null)
  const [on, setOn] = useState<boolean | null>(null)
  const [about, setAbout] = useState<About>({})
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const save = useSaveStatus()
  const lockedId = useId()
  const callerId = useId()
  const host = useScopeHost(scope)
  // Each server and agent shown gets its own number; a step's answer lands
  // only under the one it started with.
  const shownAs = useRef(0)

  const load = useCallback(
    async (live: () => boolean): Promise<void> => {
      try {
        const list = await daemonCliGet<ListAnswer>(scope, 'admin-agent/list', { workspace: project.id })
        if (!live()) return
        setAbout(list)
        setOn((list.agents ?? []).some((a) => a.workspace === project.id))
      } catch (e) {
        if (live()) setError(daemonErrorText(e))
      }
    },
    [scope, project.id],
  )

  useEffect(() => {
    if (!listed) return
    const mine = ++shownAs.current
    const at = scopeHostNow(scope)
    const live = (): boolean => shownAs.current === mine && scopeHostNow(scope) === at
    setRole(null)
    setOn(null)
    setAbout({})
    setError(null)
    setBusy(false)
    // Who you are on this server first: a Member's app never asks the list.
    void fetchViewerRole(scope).then((r) => {
      if (!live()) return
      setRole(r as Role | null)
      if (r === 'owner' || r === 'admin') void load(live)
    })
    return () => {
      shownAs.current += 1
    }
  }, [listed, load, scope, host, project.id])

  if (!listed) return <AdminAgentOffRow project={project} scope={scope} compact={compact} group={false} />
  // Nothing until the role is known: never a flash, never a request.
  if (role === null) return null
  const { show, canFlip } = adminAgentRights(role)
  if (!show) return null
  const label = compact ? ADMIN_AGENT_DRAWER_LABEL : ADMIN_AGENT_LABEL
  const locked = compact && !canFlip
  // In the drawer, only for who can flip it (an Admin gets the locked line).
  const caller = !compact || canFlip ? adminAgentCallerLine(about.knowsCaller) : null
  const note = compact ? 'type-hint text-[var(--color-text-secondary)]' : SETTING_ROW_HINT

  const toggle = async (): Promise<void> => {
    if (busy || !canFlip || on === null) return
    const mode = on ? 'off' : 'on'
    const mine = shownAs.current
    const at = scopeHostNow(scope)
    const here = (): boolean => shownAs.current === mine && scopeHostNow(scope) === at
    setBusy(true)
    setError(null)
    try {
      const answer: About | null = await postAdminAgentStep(scope, 'admin-agent/switch', { workspace: project.id, mode })
      // Cancelled, or another server or agent is shown now.
      if (!answer || !here()) return
      setOn(mode === 'on')
      setAbout((was) => {
        // Off takes the second switch with it, and it starts off. Only the
        // list has to say whether the server has it.
        const second = was.answersQuestions === undefined ? undefined : false
        return mode === 'on' ? { ...answer, answersQuestions: answer.answersQuestions ?? second } : { ...was, answersQuestions: second }
      })
      save.saved()
    } catch (e) {
      if (!here()) return
      setError(daemonErrorText(e))
      save.reset()
    } finally {
      if (here()) setBusy(false)
    }
  }

  return (
    <div data-tour={ADMIN_AGENT_TOUR} data-testid="admin-agent-row">
      <SettingSwitchRow
        compact={compact}
        control={
          <>
            <SaveNote state={save.state} />
            <Toggle
              size={compact ? 'sm' : 'md'}
              checked={on === true}
              onChange={toggle}
              aria-label={label}
              aria-describedby={locked ? lockedId : compact && caller ? callerId : undefined}
              disabled={busy || !canFlip || on === null}
              data-settings-id={ADMIN_AGENT_ROW}
              data-testid="admin-agent-toggle"
              title={
                role === null || on === null
                  ? 'Checking this server'
                  : !canFlip
                    ? 'Only an Owner turns this on or off'
                    : on
                      ? "This agent manages your other agents' permissions"
                      : "This agent doesn't manage other agents"
              }
            />
          </>
        }
      >
        <div className={SETTING_ROW_LABEL}>{label}</div>
        <div className={compact ? 'hidden' : SETTING_ROW_HINT}>{ADMIN_AGENT_HINT}</div>
        {caller ? (
          <p id={callerId} className={note} data-testid="admin-agent-caller">
            {caller}
          </p>
        ) : null}
        {!compact && about.fenceSuggested === true ? (
          <p className={note} data-testid="admin-agent-fence">
            Its folder fence is off. That&apos;s a separate setting, if you want it:{' '}
            <code className="font-mono text-[var(--color-text-primary)]">{`${CLI_NAME} agent isolation ${project.handle ?? project.name} fence`}</code>, in a terminal of your own.
          </p>
        ) : null}
        {!compact && on === true && about.fenceNextChat === true ? (
          <p className={note} data-testid="admin-agent-fence-next">
            {ADMIN_AGENT_FENCE_NEXT}
          </p>
        ) : null}
        {on === true && about.refreshNeeded === true ? (
          <p className={note} data-testid="admin-agent-refresh">
            {ADMIN_AGENT_REFRESH}
          </p>
        ) : null}
        {locked ? (
          <p id={lockedId} className="type-hint text-[var(--color-text-secondary)]" data-testid="admin-agent-locked">
            {ADMIN_AGENT_LOCKED_LINE}
          </p>
        ) : null}
        {error ? (
          <div className="type-hint text-[var(--color-status-error-soft)] mt-1" data-testid="admin-agent-error">
            {error}
          </div>
        ) : null}
      </SettingSwitchRow>
      {typeof about.answersQuestions === 'boolean' ? (
        <AdminAgentQuestionsRow
          key={`${host}:${project.id}`}
          compact={compact}
          scope={scope}
          workspace={project.id}
          name={project.name}
          admin={on === true}
          on={about.answersQuestions}
          canFlip={canFlip}
          onChange={(answersQuestions) => setAbout((was) => ({ ...was, answersQuestions }))}
        />
      ) : null}
    </div>
  )
}

/** The row while the server switch is off, on a server that takes the
 *  setup step: off, for an Owner (who turns it on with [`adminAgentOnStep`])
 *  and an Admin (read only); never for a Member, who never asks the list.
 *  Every agent the list names as a choice; on a server that names none,
 *  the server's Kessel only (0.47.5). `group`: in its own Settings group. */
function AdminAgentOffRow({
  project,
  scope,
  compact,
  group,
}: {
  project: ProjectWithWorkspaces
  scope: ServerScope
  compact: boolean
  group: boolean
}): React.JSX.Element | null {
  const setupStep = scope.serverSupports(ADMIN_AGENT_SETUP_FEATURE)
  const kesselId = useServerKesselId(scope, setupStep)
  // What the list says about this agent: undefined until read.
  const [choice, setChoice] = useState<{ own: boolean } | null | 'none-named' | undefined>(undefined)
  const step =
    choice === undefined || choice === null
      ? null
      : choice === 'none-named'
        ? adminAgentRowShown(false, setupStep, project.id, kesselId) ? adminAgentOnStep(project.id, true) : null
        : adminAgentOnStep(project.id, choice.own)
  const [role, setRole] = useState<Role | null>(null)
  const [on, setOn] = useState(false)
  const [refresh, setRefresh] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const save = useSaveStatus()
  const lockedId = useId()
  const host = useScopeHost(scope)
  const shownAs = useRef(0)

  useEffect(() => {
    const mine = ++shownAs.current
    setRole(null)
    setChoice(undefined)
    setOn(false)
    setRefresh(false)
    setError(null)
    setBusy(false)
    if (!setupStep) return
    const at = scopeHostNow(scope)
    const live = (): boolean => shownAs.current === mine && scopeHostNow(scope) === at
    // Who you are on this server first: a Member's app never asks the list.
    void fetchViewerRole(scope).then(async (r) => {
      if (!live()) return
      setRole(r as Role | null)
      if (r !== 'owner' && r !== 'admin') return
      // A list that can't be read counts as one that names no choices.
      const named = await daemonCliGet<unknown>(scope, 'admin-agent/list').then((b) => adminAgentChoiceFor(b, project.id), () => undefined)
      if (live()) setChoice(named === undefined ? 'none-named' : named)
    })
    return () => {
      shownAs.current += 1
    }
  }, [setupStep, scope, host, project.id])

  if (!setupStep || role === null || !step) return null
  const { show, canFlip } = adminAgentRights(role)
  if (!show) return null
  const label = compact ? ADMIN_AGENT_DRAWER_LABEL : ADMIN_AGENT_LABEL
  const locked = compact && !canFlip

  // On only: off is the server switch's own row once it's on.
  const turnOn = async (): Promise<void> => {
    if (busy || !canFlip || on) return
    const mine = shownAs.current
    const at = scopeHostNow(scope)
    const here = (): boolean => shownAs.current === mine && scopeHostNow(scope) === at
    setBusy(true)
    setError(null)
    try {
      const answer = await postAdminAgentStep(scope, step.route, step.body)
      if (!answer || !here()) return
      setOn(true)
      setRefresh(((answer.adminAgent ?? answer) as About).refreshNeeded === true)
      save.saved()
    } catch (e) {
      if (!here()) return
      setError(daemonErrorText(e))
      save.reset()
    } finally {
      if (here()) setBusy(false)
    }
  }

  const row = (
    <div data-tour={ADMIN_AGENT_TOUR} data-testid="admin-agent-setup-row">
      <SettingSwitchRow
        compact={compact}
        control={
          <>
            <SaveNote state={save.state} />
            <Toggle
              size={compact ? 'sm' : 'md'}
              checked={on}
              onChange={turnOn}
              aria-label={label}
              aria-describedby={locked ? lockedId : undefined}
              disabled={busy || !canFlip || on}
              data-settings-id={ADMIN_AGENT_ROW}
              data-testid="admin-agent-setup-toggle"
              title={role === null ? 'Checking this server' : !canFlip ? 'Only an Owner turns this on or off' : on ? "This agent manages your other agents' permissions" : "This agent doesn't manage other agents"}
            />
          </>
        }
      >
        <div className={SETTING_ROW_LABEL}>{label}</div>
        <div className={compact ? 'hidden' : SETTING_ROW_HINT}>{ADMIN_AGENT_HINT}</div>
        {refresh ? (
          <p className={compact ? 'type-hint text-[var(--color-text-secondary)]' : SETTING_ROW_HINT} data-testid="admin-agent-refresh">
            {ADMIN_AGENT_REFRESH}
          </p>
        ) : null}
        {locked ? (
          <p id={lockedId} className="type-hint text-[var(--color-text-secondary)]" data-testid="admin-agent-locked">
            {ADMIN_AGENT_LOCKED_LINE}
          </p>
        ) : null}
        {error ? (
          <div className="type-hint text-[var(--color-status-error-soft)] mt-1" data-testid="admin-agent-error">
            {error}
          </div>
        ) : null}
      </SettingSwitchRow>
      {/* What comes with it: dimmed until the first switch is on. */}
      {scope.serverSupports(ADMIN_AGENT_QUESTIONS_FEATURE) && !on ? (
        <AdminAgentQuestionsRow compact={compact} scope={scope} workspace={project.id} name={project.name} admin={false} on={false} canFlip={canFlip} onChange={() => undefined} />
      ) : null}
    </div>
  )
  return group ? (
    <SettingsGroup title={ADMIN_AGENT_LABEL} card>
      {row}
    </SettingsGroup>
  ) : (
    row
  )
}
