// Move a workspace's pinned chat to another harness (0.46.6, `k2 agent
// harness`). The daemon owns the move (`POST /cli/agent/harness`): it ends
// the pinned chat, starts the new harness with a handover summary, repoints
// heartbeats, Threads and messages, and keeps the old chat in Chat history.
// The renderer only asks and shows the answer.

import { daemonCliPost } from '@/lib/daemon-cli'
import type { ServerScope } from '@/kessel/server-scope'

/** The harnesses a pinned chat can move to (the daemon's list). Antigravity
 *  (`agy`) runs as a sidecar but the daemon refuses it as Primary
 *  (`agent_harness::not_pinnable`), so it is named below but not here. */
export const PINNED_HARNESSES = ['claude', 'codex', 'grok', 'gemini', 'cursor', 'pi', 'hermes'] as const

const COMMAND_TO_HARNESS: Record<string, string> = {
  claude: 'claude',
  codex: 'codex',
  grok: 'grok',
  gemini: 'gemini',
  'cursor-agent': 'cursor',
  cursor: 'cursor',
  pi: 'pi',
  hermes: 'hermes',
}

const LABELS: Record<string, string> = {
  claude: 'Claude',
  codex: 'Codex',
  grok: 'Grok',
  gemini: 'Gemini',
  cursor: 'Cursor',
  pi: 'Pi',
  hermes: 'Hermes',
  agy: 'Antigravity',
}

/** The harness a preset command runs (`grok --always-approve` → `grok`),
 *  or null for a program the pinned chat can't move to: a custom program,
 *  or `agy`, which the daemon does not take as Primary yet. */
export function harnessOfCommand(command: string | null | undefined): string | null {
  const first = (command ?? '').trim().split(/\s+/)[0] ?? ''
  const base = (first.split(/[/\\]/).pop() ?? first).replace(/\.(exe|cmd|bat)$/i, '').toLowerCase()
  // Own keys only: `constructor` is no harness.
  return Object.hasOwn(COMMAND_TO_HARNESS, base) ? COMMAND_TO_HARNESS[base] : null
}

/** Display name for a harness key. Any other id (a shipped or drafted
 *  model profile such as `qwen-code`, a local model, a preset) is shown
 *  as it is spelled. */
export function harnessLabel(harness: string): string {
  return Object.hasOwn(LABELS, harness) ? LABELS[harness] : harness
}

export interface MovePinnedChatResult {
  switched: boolean
  alreadyOn?: boolean
  harness: string
  fromHarness?: string
  workspace?: string
  sessionId?: string
  oldChatInHistory?: boolean | null
  ownSessionHeartbeats?: string[]
  /** `held_at_prompt`: the handover summary waits until the new chat is
   *  ready. Absent on older servers. */
  messageState?: string | null
}

/** Ask the daemon to move `workspace`'s pinned chat (handle, path or id). */
export function movePinnedChat(scope: ServerScope, workspace: string, harness: string): Promise<MovePinnedChatResult> {
  return daemonCliPost<MovePinnedChatResult>(scope, 'agent/harness', { workspace, harness })
}

/** One line for the person after a move. */
export function movePinnedChatMessage(r: MovePinnedChatResult): string {
  const to = harnessLabel(r.harness)
  if (r.alreadyOn) return `Primary is already on ${to}.`
  const own = r.ownSessionHeartbeats ?? []
  const tail = own.length > 0
    ? ` Heartbeats with their own session stay where they are: ${own.join(', ')}.`
    : ''
  const waits = r.messageState === 'held_at_prompt'
    ? ' The handover summary waits until the new chat is ready, then it goes in by itself.'
    : ''
  return `Primary now runs on ${to}; heartbeats, Threads and messages go there. The old chat is in Chat history.${waits}${tail}`
}
