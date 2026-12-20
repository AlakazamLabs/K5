// The daemon's answers the "Folder fence (Beta)" switch reads and writes.
// Nothing here is decided in the client: each value is what the daemon said.
//
//   GET  /cli/sudo/whoami?workspace=<project id>  → `fenced` (the agent's
//        fence as the daemon reads it; an unreadable fence reads as fenced)
//   GET  /boot-status (full view: owner or admin)  → `agentIsolation.landlock`
//        `{abi}` when this server can fence, `{abi: null, why}` when it can't
//   POST /cli/agent-access/set {toggle: 'fence', workspace, value}
//        → `{fence}`; refusals `owner_only` (an Admin turning it off),
//        `fence_unavailable` (409: this server or this agent can't be
//        fenced, with the reason), `fence_not_applied` (500: on for new
//        terminals, something still runs without it).

import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { hostBootStatus } from '@/lib/host-ops'
import type { ServerScope } from '@/kessel/server-scope'

export const FENCE_UNAVAILABLE = 'fence_unavailable'
export const FENCE_NOT_APPLIED = 'fence_not_applied'

/** Can this server fence an agent's folders? `null`: it didn't say (an older
 *  server, or a view without the detail); the switch's own refusal decides. */
export type FenceSupport = { can: true } | { can: false; why: string } | { can: null }

/** `agentIsolation.landlock` in a `/boot-status` body, as a [`FenceSupport`]. */
export function fenceSupportOf(body: unknown): FenceSupport {
  const iso = (body as { agentIsolation?: unknown } | null)?.agentIsolation
  const ll = (iso as { landlock?: unknown } | null | undefined)?.landlock as { abi?: unknown; why?: unknown } | null | undefined
  if (!ll || typeof ll !== 'object') return { can: null }
  if (typeof ll.abi === 'number' && ll.abi >= 1) return { can: true }
  if (ll.abi === null && typeof ll.why === 'string' && ll.why.trim() !== '') return { can: false, why: ll.why.trim() }
  return { can: null }
}

/** The server's own answer about the fence (its `/boot-status`). Unreadable
 *  is "didn't say", never "can't". */
export async function readFenceSupport(scope: ServerScope): Promise<FenceSupport> {
  try {
    const creds = await scope.creds()
    const body = await hostBootStatus({ base: await scope.httpBase(), token: creds.token })
    return body ? fenceSupportOf(body) : { can: null }
  } catch {
    return { can: null }
  }
}

/** The agent's fence as the daemon reads it. */
export async function readAgentFenced(scope: ServerScope, workspaceId: string): Promise<boolean> {
  const w = await daemonCliGet<{ fenced?: unknown }>(scope, 'sudo/whoami', { workspace: workspaceId })
  if (typeof w.fenced !== 'boolean') throw new Error("this server didn't say whether the agent is fenced")
  return w.fenced
}

/** Turn the agent's fence on or off; resolves to the daemon's `fence`. */
export async function setAgentFence(scope: ServerScope, workspacePath: string, value: boolean): Promise<boolean> {
  const r = await daemonCliPost<{ fence?: unknown }>(scope, 'agent-access/set', { toggle: 'fence', workspace: workspacePath, value })
  return typeof r?.fence === 'boolean' ? r.fence : value
}

type Role = 'owner' | 'admin' | 'member'

/** Who may flip it (the daemon's rule, mirrored for the switch's state; the
 *  daemon still decides): the Owner both ways, an Admin only on, a Member
 *  never sees it. `why`: the one line beside a switch that can't move. */
export function fenceRights(role: Role | null, on: boolean): { show: boolean; canFlip: boolean; why: string | null } {
  if (role === 'member') return { show: false, canFlip: false, why: null }
  if (role === 'owner') return { show: true, canFlip: true, why: null }
  if (role === 'admin') {
    return on
      ? { show: true, canFlip: false, why: "Only the server's owner turns an agent's fence off." }
      : { show: true, canFlip: true, why: null }
  }
  return { show: true, canFlip: false, why: null }
}
