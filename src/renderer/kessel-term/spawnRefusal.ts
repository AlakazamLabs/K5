/**
 * What TerminalPane sends to start its program, and the refusals the daemon
 * answers in words for a person. Kept out of the pane's own file.
 */
import { agentRetiredMessage, duplicateConversationMessage, folderTrustMessage, presetGoneMessage, shellTabNeedsAdminMessage, spawnAlreadyRanMessage } from './folderTrustMessage'

/** What starts a custom model's ended tab again: the spawn's own fields. */
export interface StartAgain {
  preset_id: string
  command: string
  args: string[]
}

/**
 * A reopened tab whose custom model isn't running any more. The daemon
 * started nothing in its place; the pane says so and, when the daemon knows
 * which model it was, offers to start a new one. `null` for any other body.
 */
export function modelTabEnded(status: number, body: string): { message: string; start: StartAgain | null } | null {
  if (status !== 409) return null
  let v: unknown
  try {
    v = JSON.parse(body)
  } catch {
    return null
  }
  if (!v || typeof v !== 'object') return null
  const r = v as { error?: unknown; message?: unknown; start?: unknown }
  if (r.error !== 'model_tab_ended') return null
  const message = typeof r.message === 'string' && r.message.trim() ? r.message.trim() : 'This model isn’t running any more.'
  const s = (r.start ?? null) as { preset_id?: unknown; command?: unknown; args?: unknown } | null
  const start =
    s && typeof s.preset_id === 'string' && typeof s.command === 'string'
      ? { preset_id: s.preset_id, command: s.command, args: Array.isArray(s.args) ? s.args.filter((a): a is string => typeof a === 'string') : [] }
      : null
  return { message, start }
}

/** A refused spawn, as the pane shows it. */
export interface SpawnRefusal {
  message: string
  startAgain?: StartAgain | null
}

/**
 * The refusal's own sentence, never the raw JSON: a folder the owner hasn't
 * trusted, a conversation that already has a writer (the agent's own Chat,
 * or another live tab), a shell a Member may not open, a command that runs
 * once, a model that was removed. A custom model's tab whose
 * program is gone can be started again. `null` for any other answer.
 */
export function spawnRefusal(status: number, body: string): SpawnRefusal | null {
  const ended = modelTabEnded(status, body)
  if (ended) return { message: ended.message, startAgain: ended.start }
  const message =
    folderTrustMessage(status, body) ??
    duplicateConversationMessage(status, body) ??
    shellTabNeedsAdminMessage(status, body) ??
    spawnAlreadyRanMessage(status, body) ??
    presetGoneMessage(status, body) ??
    agentRetiredMessage(status, body)
  return message ? { message } : null
}

/** The spawn body's program. `preset_id` names the preset it came from; a
 *  server that doesn't know the field ignores it. `again`: a person asked
 *  for a new one in an ended tab. */
export function launchFields(
  command: string | undefined,
  args: string[] | undefined,
  presetId: string | undefined,
  again: StartAgain | null,
): { command: string | null; args: string[] | null; preset_id?: string } {
  if (again) return again
  return { command: command ?? null, args: args ?? null, preset_id: command && presetId ? presetId : undefined }
}
