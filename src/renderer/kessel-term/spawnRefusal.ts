/**
 * What TerminalPane sends to start its program, and the refusals the daemon
 * answers in words for a person. Kept out of the pane's own file.
 */
import { duplicateConversationMessage, folderTrustMessage, presetGoneMessage, shellTabNeedsAdminMessage, spawnAlreadyRanMessage } from './folderTrustMessage'

/** A refused spawn, as the pane shows it. */
export interface SpawnRefusal {
  message: string
}

/**
 * The refusal's own sentence, never the raw JSON: a folder the owner hasn't
 * trusted, a conversation that already has a writer (the agent's own Chat,
 * or another live tab), a shell a Member may not open, a command that runs
 * once, a model that was removed. `null` for any other answer.
 */
export function spawnRefusal(status: number, body: string): SpawnRefusal | null {
  const message =
    folderTrustMessage(status, body) ??
    duplicateConversationMessage(status, body) ??
    shellTabNeedsAdminMessage(status, body) ??
    spawnAlreadyRanMessage(status, body) ??
    presetGoneMessage(status, body)
  return message ? { message } : null
}

/** The spawn body's program. `preset_id` names the preset it came from; a
 *  server that doesn't know the field ignores it. */
export function launchFields(
  command: string | undefined,
  args: string[] | undefined,
  presetId: string | undefined,
): { command: string | null; args: string[] | null; preset_id?: string } {
  return { command: command ?? null, args: args ?? null, preset_id: command && presetId ? presetId : undefined }
}
