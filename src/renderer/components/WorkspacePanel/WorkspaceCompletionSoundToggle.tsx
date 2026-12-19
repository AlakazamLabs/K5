import { useCallback, useState } from 'react'
import { emit } from '@tauri-apps/api/event'
import { daemonCliPost } from '@/lib/daemon-cli'
import { useProjectsStore } from '@/stores/projects'
import { useSettingsStore } from '@/stores/settings'
import { primaryScope, type ServerScope } from '@/kessel/server-scope'
import { useRoom } from '@/components/Room/RoomContext'
import { BellIcon, BellOffIcon } from '@/components/common/BellIcons'
import { Toggle } from '@/components/ui'
import { SETTING_ROW_HINT, SETTING_ROW_LABEL, SettingSwitchRow } from '@/components/Settings/controls/SettingControls'
import { floatProps, type FloatButtonLook } from '@/components/SessionView/threadFloats'
import { useTip } from '@/lib/tip'
import { SHARED_SOUND_FIELD, soundSourceLabel } from '@/components/Settings/sections/notify-api'
import { NOTIFY_SOUND_FEATURE, agentSoundOn, setAgentSound, useMySounds } from '@/stores/my-sounds'

// The bell and the row of one agent's sound.
//
// On a server with `notify-sound-v1` (0.47.7) both are the person's own: they
// write their own record there (`stores/my-sounds`), never anyone else's, and
// the shared switch is only the default (Settings → Notifications → Workspace
// defaults, for admins). On an older server they write that shared switch, as
// before.

type SoundProject = { id: string; path: string; completionSoundEnabled?: number }

async function writeWorkspaceCompletionSound(
  scope: ServerScope,
  project: SoundProject,
  next: boolean,
): Promise<void> {
  await daemonCliPost(scope, 'workspace/set', {
    project: project.path,
    fields: { [SHARED_SOUND_FIELD]: next ? '1' : '0' },
  })
  // The window's projects store mirrors only the window's server.
  if (scope.isPrimary) {
    useProjectsStore.setState((s) => ({
      projects: s.projects.map((p) =>
        p.id === project.id ? { ...p, completionSoundEnabled: next ? 1 : 0 } : p,
      ),
    }))
  }
  // `sync:projects` is this computer's local broadcast (MS67): not about a
  // room on another server.
  if (scope.isPrimary || !scope.isRemote) void emit('sync:projects').catch(() => {})
}

/** Settings → workspace Agent tab: this agent's sound, for you. */
export function WorkspaceCompletionSoundToggle({ project }: { project: SoundProject }): React.JSX.Element {
  const prefs = useMySounds(primaryScope())
  if (!primaryScope().serverSupports(NOTIFY_SOUND_FEATURE)) return <SharedSoundToggle project={project} />
  const on = agentSoundOn(prefs, project.id)
  const row = prefs?.workspaces.find((w) => w.projectId === project.id)
  return (
    <SettingSwitchRow
      testId="workspace-my-sound"
      control={
        <Toggle
          checked={on ?? false}
          disabled={on === null}
          onChange={(next) => void setAgentSound(primaryScope(), project.id, next)}
          aria-label="Sound from this agent"
          data-settings-id="projects.completion-sound"
        />
      }
    >
      <div className={SETTING_ROW_LABEL}>Sound</div>
      <div className={SETTING_ROW_HINT}>
        A sound when this agent is done and you’re not looking at it. Only affects you. When it sounds, and which sound,
        is in{' '}
        <button
          type="button"
          className="underline cursor-pointer no-drag"
          onClick={() => useSettingsStore.getState().setSection('notifications')}
        >
          Settings → Notifications
        </button>
        .
      </div>
      {row && <div className={SETTING_ROW_HINT}>{capitalized(soundSourceLabel(row))}</div>}
    </SettingSwitchRow>
  )
}

function capitalized(s: string): string {
  return s.charAt(0).toUpperCase() + s.slice(1)
}

/** An older server's shared switch. */
function SharedSoundToggle({
  project,
}: {
  project: SoundProject
}): React.JSX.Element {
  const [busy, setBusy] = useState(false)
  const enabled = (project.completionSoundEnabled ?? 1) !== 0
  const globalOn = useSettingsStore((s) => s.completionSoundEnabled)

  const toggle = useCallback(async (): Promise<void> => {
    if (busy) return
    const next = !enabled
    setBusy(true)
    try {
      await writeWorkspaceCompletionSound(primaryScope(), project, next)
    } catch (err) {
      console.error('[completion-sound] write failed', err)
    } finally {
      setBusy(false)
    }
  }, [busy, enabled, project.id, project.path])

  return (
    <SettingSwitchRow
      control={
        <Toggle
          checked={enabled}
          onChange={() => void toggle()}
          disabled={busy}
          aria-label="Completion sound"
          data-settings-id="projects.completion-sound"
          title={
            enabled
              ? 'Chime when an agent in this workspace finishes unwatched'
              : 'Muted — this workspace will not chime'
          }
        />
      }
    >
      <div className={SETTING_ROW_LABEL}>Completion sound</div>
      <div className={SETTING_ROW_HINT}>Chime when an agent in this workspace finishes unwatched.</div>
      {!globalOn && (
        <div className={SETTING_ROW_HINT}>Turned off globally in Settings → General.</div>
      )}
    </SettingSwitchRow>
  )
}

/** Drawer header bell: on, or crossed out = off (for you; see above).
 *  Thread view shows the same bell as one of its floating objects; an agent
 *  tile's bar (Projects) draws it as the bar's own button (`bar`). */
export function WorkspaceCompletionSoundBell({
  project,
  floating = false,
  bar,
  label,
  offLabel,
}: {
  project: SoundProject
  floating?: boolean
  /** The host bar's button look, in place of the drawer's or the float's. */
  bar?: FloatButtonLook
  /** The switch's own name (an agent tile's "Ring for sales"):
   *  on or off is its state, and the tooltip says which. */
  label?: string
  /** The tooltip while it's off, in words ("Won't ring for
   *  sales"); default: the label with "(off)". */
  offLabel?: string
}): React.JSX.Element {
  const tip = useTip()
  // Home M4: the drawer's room's server; a view-only room writes nothing.
  const room = useRoom()
  const [busy, setBusy] = useState(false)
  const prefs = useMySounds(room.scope)
  // The server keeps each person's own. Until it's read the bell shows what
  // it has shared, says so, and a click still sets your own (the answer
  // brings the rest).
  const own = room.scope.serverSupports(NOTIFY_SOUND_FEATURE)
  const mine = own ? agentSoundOn(prefs, project.id) : null
  const unread = own && mine === null
  const enabled = mine ?? (project.completionSoundEnabled ?? 1) !== 0

  const toggle = useCallback(async (): Promise<void> => {
    if (busy || room.readOnly) return
    const next = !enabled
    setBusy(true)
    try {
      if (own) await setAgentSound(room.scope, project.id, next)
      else await writeWorkspaceCompletionSound(room.scope, project, next)
    } catch (err) {
      console.error('[completion-sound] write failed', err)
    } finally {
      setBusy(false)
    }
  }, [busy, enabled, own, room.scope, room.readOnly, project.id, project.path])

  return (
    <button
      type="button"
      onClick={() => void toggle()}
      role="switch"
      aria-checked={enabled}
      disabled={busy}
      data-testid="workspace-completion-bell"
      {...(bar ?? {
        ...floatProps(floating, 'round'),
        className: 'flex-shrink-0 p-0.5 no-drag cursor-pointer disabled:opacity-50 text-[var(--color-text-primary)]',
      })}
      data-bell-off={enabled ? undefined : ''}
      title={
        tip(unread
          ? `Your choice for this agent couldn’t be read yet. Click to turn its sound ${enabled ? 'off' : 'on'} for you`
          : label
          ? enabled
            ? label
            : (offLabel ?? `${label} (off)`)
          : enabled
            ? own
              ? 'Sound from this agent: on, for you. Click to turn it off'
              : 'Completion sound on — click to mute this workspace'
            : own
              ? 'Sound from this agent: off, for you. Click to turn it on'
              : 'Completion sound muted for this workspace')
      }
      aria-label={
        label ??
        (own
          ? 'Sound from this agent'
          : enabled
            ? 'Mute completion sound for this workspace'
            : 'Unmute completion sound for this workspace')
      }
    >
      {enabled ? <BellIcon /> : <BellOffIcon />}
    </button>
  )
}
