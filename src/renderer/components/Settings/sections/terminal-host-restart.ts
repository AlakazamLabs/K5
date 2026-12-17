// The terminal host restart (0.47.6): the copy and the decisions of
// Settings → General → Advanced's row, without React (unit-testable in the
// node vitest env). The truth is the server's: GET /cli/daemon/host-restart
// says who started the terminal host (k2-ptyd) and whether a planned restart
// is needed (macOS, a build that receives the switch: brand k2 never says
// so); POST starts one; the GET reports its run.

import { PRODUCT_NAME } from '@/lib/brand'

export const HOST_RESTART_ROUTE = 'daemon/host-restart'

/** The row's notice: what is wrong. */
export const HOST_RESTART_NOTICE = `Agents started before the switch to ${PRODUCT_NAME} can’t get Accessibility or Screen Recording until the terminal host restarts.`

/** What the restart does, in the row and the confirm. */
export const HOST_RESTART_WHAT = `Every agent and terminal tab stops. Agents get up to 30 seconds to finish what they’re doing; anything still in the middle of a turn is cut. Then each workspace’s main agent comes back and resumes its conversation; other tabs come back when you open them.`

/** The confirm's words; `server` names another server than this computer. */
export function hostRestartConfirmMessage(server: string | null): string {
  return server ? `On ${server}: ${HOST_RESTART_WHAT}` : HOST_RESTART_WHAT
}

/** The agents' own Accessibility: the daemon's helper app, not the app. */
export const DAEMON_HELPER_NAME = `${PRODUCT_NAME} Daemon`
/** Where the "Show" button is shown, the line points at it; elsewhere it
 *  doesn't name a button the person can't see (review round 2). */
export function daemonAccessibilityLine(withShowButton: boolean): string {
  const find = withShowButton ? ` (Show ${DAEMON_HELPER_NAME} finds it)` : ''
  return `Agents get Accessibility through ${DAEMON_HELPER_NAME}, a helper inside ${PRODUCT_NAME}. In System Settings → Privacy & Security → Accessibility, click + and choose ${DAEMON_HELPER_NAME}${find}, or drag it into the list, then turn it on.`
}
export const DAEMON_ACCESSIBILITY_LINE = daemonAccessibilityLine(true)

export const HOST_RESTART_DRAIN_SECONDS = 30

export interface HostRestartRun {
  state?: string
  finishedMs?: number | null
  newPtydPid?: number | null
  resumed?: string[]
  resumeFailed?: [string, string][]
  warnings?: string[]
  cutMidTurn?: number
  leftForLater?: number
  error?: string | null
}

export interface HostRestartStatus {
  restartNeeded?: boolean
  origin?: string
  agentsAccessibility?: boolean | null
  running?: boolean
  run?: HostRestartRun | null
}

export type HostRestartView = 'hidden' | 'needed' | 'running' | 'done' | 'failed'

/**
 * What the row shows. Nothing when the server doesn't say a restart is
 * needed and none ran here (`ranHere`: this window started one, so its
 * outcome stays on screen after the notice is gone).
 */
export function hostRestartView(s: HostRestartStatus | null, ranHere: boolean): HostRestartView {
  if (!s) return 'hidden'
  if (s.running === true) return 'running'
  if (ranHere && s.run?.state === 'failed') return 'failed'
  if (s.restartNeeded === true) return 'needed'
  if (ranHere && s.run?.state === 'done') return 'done'
  return 'hidden'
}

/** The line after a run ended. */
export function hostRestartOutcome(run: HostRestartRun | null | undefined): string {
  if (!run) return ''
  if (run.state === 'failed') return `The terminal host didn’t restart: ${run.error || 'unknown error'}.`
  const resumed = Array.isArray(run.resumed) ? run.resumed.length : 0
  const parts = [`The terminal host restarted. ${resumed === 1 ? '1 main agent resumed its' : `${resumed} main agents resumed their`} conversation${resumed === 1 ? '' : 's'}.`]
  const cut = run.cutMidTurn ?? 0
  if (cut > 0) parts.push(`${cut === 1 ? '1 turn was' : `${cut} turns were`} cut.`)
  const failed = Array.isArray(run.resumeFailed) ? run.resumeFailed.length : 0
  if (failed > 0) parts.push(`${failed === 1 ? '1 agent' : `${failed} agents`} didn’t come back; open ${failed === 1 ? 'its' : 'their'} tab to start ${failed === 1 ? 'it' : 'them'}.`)
  for (const w of Array.isArray(run.warnings) ? run.warnings : []) parts.push(`Note: ${w}.`)
  return parts.join(' ')
}
