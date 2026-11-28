// A person's dismiss of an agent pane mid-task (§6.3a; S5b). The daemon's
// rule holds whatever the client does: a dismissed pane's working turn is
// interrupted first, then the session ends. The client only asks first, so
// the person knows the turn stops.

import type { ActivityRow } from '@/stores/session-events'

type Row = Pick<ActivityRow, 'projectId' | 'display' | 'evidenceSource'> & { lead?: Pick<ActivityRow['lead'], 'state'> | null }

/** Is one of `projectId`'s agent pane sessions mid-task? A pane's row hears
 *  only the pane's protocol, so its working lead is exact. */
export function paneMidTask(rows: Iterable<Row>, projectId: string): boolean {
  for (const r of rows) {
    if (r.projectId !== projectId || r.evidenceSource !== 'protocol') continue
    if (r.display === 'working' || r.lead?.state === 'working') return true
  }
  return false
}

/** The confirm: Keep working is the default,
 *  and Esc or a click outside keep working too. */
export function dismissMidTaskConfirm(agentName: string) {
  return {
    title: `Stop ${agentName} and close?`,
    message: 'It’s in the middle of a turn. Closing stops that turn and ends this session.',
    confirmLabel: 'Stop and close',
    cancelLabel: 'Keep working',
    destructive: true,
    safeDefault: true,
  } as const
}
