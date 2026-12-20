// "Folder fence (Beta)" for one agent, in its Permissions. Off by default;
// nothing turns it on by itself. On: the agent's terminals, job runs and
// services see only its own workspace and temp folder, read the system
// without changing it, and reach no other agent's folder, ~/.k2 or ~/.ssh;
// it has no root while fenced. The daemon ends what runs without the fence
// when it goes on.
//
// The Owner turns it on and off; an Admin only on (off shows the reason); a
// Member never sees it. On a server that can't fence (`/boot-status`'s
// `agentIsolation.landlock`), or after the daemon refuses with
// `fence_unavailable`, the switch can't be turned on and says the daemon's
// reason. Every value shown is the daemon's (agent-fence-api.ts).
// The role is read first (a Member gets no card and no other request); the
// state starts over for each server and agent, and a late answer for an
// earlier one is dropped.

import { useCallback, useEffect, useRef, useState } from 'react'
import { BetaTag, Toggle } from '@/components/ui'
import { fetchViewerRole } from '@/components/Presence/PresenceKickButton'
import { daemonErrorText } from '@/lib/daemon-error'
import { httpCodeOf, httpStatusOf } from '@/lib/daemon-http-error'
import { scopeHostNow, useScopeHost } from '@/lib/reread-features'
import type { ServerScope } from '@/kessel/server-scope'
import type { ProjectWithWorkspaces } from '@/stores/projects'
import {
  SETTING_ROW_HINT,
  SETTING_ROW_LABEL,
  SETTING_SERVER_REASON,
  SaveNote,
  SettingSwitchRow,
  SettingsGroup,
  useSaveStatus,
} from '../controls/SettingControls'
import { AgentRootRow } from './AgentRootRow'
import {
  FENCE_NOT_APPLIED,
  FENCE_UNAVAILABLE,
  fenceRights,
  readAgentFenced,
  readFenceSupport,
  setAgentFence,
  type FenceSupport,
} from './agent-fence-api'

export const FOLDER_FENCE_ROW = 'projects.agent-folder-fence'
export const FOLDER_FENCE_LABEL = 'Folder fence (Beta)'

type Role = 'owner' | 'admin' | 'member'

export function AgentFenceToggle({
  project,
  scope,
  onChanged,
}: {
  project: ProjectWithWorkspaces
  scope: ServerScope
  /** After the daemon answered a flip (on, off or refused). */
  onChanged?: () => void
}): React.JSX.Element | null {
  const [role, setRole] = useState<Role | null>(null)
  const [on, setOn] = useState<boolean | null>(null)
  const [hidden, setHidden] = useState(false)
  const [support, setSupport] = useState<FenceSupport>({ can: null })
  // The daemon's refusal to fence this agent (fence_unavailable).
  const [refusedOn, setRefusedOn] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const save = useSaveStatus()
  const host = useScopeHost(scope)
  // One generation per (server, agent): an answer from an earlier one is
  // dropped, never shown on (or sent for) the agent on screen now.
  const shownAs = useRef(0)

  const load = useCallback(
    async (mine: number, at: string): Promise<void> => {
      const here = (): boolean => shownAs.current === mine && scopeHostNow(scope) === at
      try {
        const fenced = await readAgentFenced(scope, project.id)
        if (here()) setOn(fenced)
      } catch (e) {
        if (!here()) return
        // An older server, or a login that may not read it: no switch.
        const st = httpStatusOf(e)
        if (st === 403 || st === 404) {
          setHidden(true)
          return
        }
        setError(daemonErrorText(e))
      }
    },
    [scope, project.id],
  )

  useEffect(() => {
    const mine = ++shownAs.current
    setRole(null)
    setOn(null)
    setHidden(false)
    setSupport({ can: null })
    setRefusedOn(null)
    setBusy(false)
    setError(null)
    const at = scopeHostNow(scope)
    const here = (): boolean => shownAs.current === mine && scopeHostNow(scope) === at
    // The role first: a Member gets nothing drawn and nothing else asked.
    void fetchViewerRole(scope).then((r) => {
      if (!here()) return
      setRole(r)
      if (r !== 'owner' && r !== 'admin') return
      void readFenceSupport(scope).then((sup) => {
        if (here()) setSupport(sup)
      })
      void load(mine, at)
    })
    return () => {
      shownAs.current += 1
    }
  }, [scope, host, project.id, load])

  if (role === null || hidden) return null
  const rights = fenceRights(role, on === true)
  if (!rights.show) return null

  // Can't be turned on here: the daemon said why. Turning off stays open.
  const cantFence =
    on === false ? (refusedOn ?? (support.can === false ? `This server can't fence an agent's folders: ${support.why}` : null)) : null
  const canFlip = rights.canFlip && cantFence === null
  const reason = cantFence ?? rights.why

  const toggle = async (): Promise<void> => {
    if (busy || !canFlip || on === null) return
    const mine = shownAs.current
    const at = scopeHostNow(scope)
    const here = (): boolean => shownAs.current === mine && scopeHostNow(scope) === at
    const next = !on
    setBusy(true)
    setError(null)
    setOn(next) // optimistic
    try {
      const fence = await setAgentFence(scope, project.path, next)
      if (!here()) return
      setOn(fence)
      save.saved()
    } catch (e) {
      if (!here()) return
      setOn(!next)
      save.reset()
      const code = httpCodeOf(e)
      const text = daemonErrorText(e)
      if (code === FENCE_UNAVAILABLE) {
        setRefusedOn(text)
      } else {
        setError(text)
        // On for new terminals, something still runs without it: the
        // switch shows what the daemon holds now before it moves again.
        if (code === FENCE_NOT_APPLIED) await load(mine, at)
      }
    } finally {
      if (here()) {
        setBusy(false)
        onChanged?.()
      }
    }
  }

  return (
    <SettingsGroup title="Folder fence" card>
      <SettingSwitchRow
        settingId={FOLDER_FENCE_ROW}
        testId="agent-folder-fence-row"
        control={
          <>
            <SaveNote state={save.state} />
            <Toggle
              checked={on === true}
              onChange={toggle}
              aria-label={FOLDER_FENCE_LABEL}
              disabled={busy || !canFlip || on === null}
              data-testid="agent-folder-fence"
              title={
                on === null
                  ? 'Checking this server'
                  : reason
                    ? reason
                    : on
                      ? 'This agent sees only its own workspace and temp folder'
                      : 'This agent sees what you see on this computer'
              }
            />
          </>
        }
      >
        <div className={SETTING_ROW_LABEL}>
          Folder fence
          <BetaTag className="ml-2" />
        </div>
        <div className={SETTING_ROW_HINT}>
          On Linux, it sees only its own workspace and temp folder and reads the rest of the system without changing it: not other
          agents&apos; folders, ~/.k2 or ~/.ssh. No root while fenced (no installs, no sudo cards). Turning it on ends what the agent
          runs now; new terminals start fenced.
        </div>
        {reason && on !== null ? (
          <p className={SETTING_SERVER_REASON} data-testid="agent-folder-fence-reason">
            {reason}
          </p>
        ) : null}
        {error ? (
          <p role="alert" className="type-hint text-[var(--color-status-error-soft)] mt-1" data-testid="agent-folder-fence-error">
            {error}
          </p>
        ) : null}
      </SettingSwitchRow>
    </SettingsGroup>
  )
}

/** The fence switch and, under it, the agent's root (which follows the
 *  fence: "No root: fenced"), read again after every flip. */
export function AgentFenceGroups({ project, scope }: { project: ProjectWithWorkspaces; scope: ServerScope }): React.JSX.Element {
  const [rev, setRev] = useState(0)
  // A fresh pair per server and agent: nothing of one carries to the next.
  const key = `${useScopeHost(scope)}:${project.id}`
  return (
    <>
      <AgentFenceToggle key={key} project={project} scope={scope} onChanged={() => setRev((n) => n + 1)} />
      <AgentRootRow key={`root:${key}`} workspaceId={project.id} scope={scope} rev={rev} />
    </>
  )
}
