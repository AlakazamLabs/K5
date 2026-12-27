// Your Settings → Notifications → one server's agents (one per workspace,
// as `notify/prefs` lists them): your Phone and your Sound for each, with
// Reset back to the default, and your Email for each where you have a
// confirmed address on that server. Above them, your sounds for the whole
// server. Every switch writes your own row on that server only.
//
// A step of the Notifications page, in the same panel: "‹ Notifications" (or
// Esc) goes back.

import { useEffect, useRef } from 'react'
import { Button, Toggle } from '@/components/ui'
import { BackButton } from '../../settings-drill'
import { SETTING_ROW_HINT, SETTING_ROW_LABEL, SaveError, SaveNote, SettingsGroup, SettingsLoadState } from '../../controls/SettingControls'
import { MySoundRows } from '../../sections/MySoundRows'
import { agentSourceLabel, ownChoicesReset } from '../../sections/notify-api'
import type { ProfileServer } from '../server-profiles-model'
import { SOUNDS_SHARED, confirmedEmail, type NotifyServerState } from '../notifications-model'
import type { ServerNotifications } from '../use-server-notifications'

export function NotificationAgentsPage({
  server,
  state,
  sn,
  onBack,
}: {
  server: ProfileServer
  state: Extract<NotifyServerState, { kind: 'ok' }>
  sn: ServerNotifications
  onBack: () => void
}): React.JSX.Element {
  const prefs = state.prefs
  const email = confirmedEmail(state)
  const muted = new Set(state.email?.mutedWorkspaces ?? [])
  const busy = sn.busy(server)

  const back = useRef<HTMLButtonElement>(null)
  useEffect(() => back.current?.focus(), [])

  return (
    <div className="w-full max-w-[var(--settings-page-max,52rem)] space-y-6 pb-6" data-testid="notify-agents-page">
      <header className="min-w-0">
        {/* Its chevron lines up with the title under it. */}
        <div className="-ml-2">
          <BackButton ref={back} label="Notifications" onBack={onBack} data-testid="notify-agents-back" />
        </div>
        <h2 className="type-title text-[var(--color-text-primary)] mt-2">Agents on {server.name}</h2>
        <p className={SETTING_ROW_HINT}>
          Phone: a push to your phone when the agent posts in a Thread.
          {prefs.sound ? ' Sound: a sound on your computer when you’re not looking at it.' : ''}
          {email ? ` Email: a short notice to ${email}, if the agent sends one.` : ''} To quiet one Thread, mute it in the
          Thread.
        </p>
      </header>
      {!prefs.server.enabled ? (
        <p className={SETTING_ROW_HINT} data-testid="notify-agents-bell-off">
          Notifications from {server.name} are off, so nothing pushes until you turn them back on.
        </p>
      ) : null}
      {prefs.sound ? (
        <SettingsGroup title="Your sounds" card testId="notify-sounds">
          <MySoundRows sound={prefs.sound} busy={busy} save={sn.saveOf(server, 'sounds')} onChange={(c) => sn.setSounds(server, c)} />
        </SettingsGroup>
      ) : (
        <p className={SETTING_ROW_HINT} data-testid="notify-sounds-shared">
          {SOUNDS_SHARED}
        </p>
      )}
      {prefs.workspaces.length === 0 ? (
        <SettingsLoadState kind="empty" title="No agents on this server yet" testId="notify-agents-empty" />
      ) : (
        <SettingsGroup title="Agents" card testId="notify-agents">
          {prefs.workspaces.map((w) => {
            const own = sn.saveOf(server, `agent:${w.projectId}`)
            const reset = ownChoicesReset(w)
            const mail = sn.saveOf(server, `email:${w.projectId}`)
            return (
              <div key={w.projectId} data-notify-agent={w.projectId} className="px-4 py-3 flex items-start justify-between gap-4">
                <div className="min-w-0">
                  <div className={`${SETTING_ROW_LABEL} truncate`}>{w.name}</div>
                  {/* What isn't the default; the switches say the rest. */}
                  {agentSourceLabel(w, prefs.principal) ? (
                    <div className={SETTING_ROW_HINT} data-testid="notify-agent-source">
                      {agentSourceLabel(w, prefs.principal)}
                    </div>
                  ) : null}
                  <SaveError state={own} />
                  <SaveError state={mail} />
                </div>
                <div className="flex items-center gap-3 flex-shrink-0">
                  <SaveNote state={own === 'saved' ? own : mail} />
                  {Object.keys(reset).length > 0 ? (
                    <Button
                      variant="quiet"
                      data-testid="notify-agent-reset"
                      aria-label={`Reset ${w.name} to the default`}
                      disabled={busy}
                      onClick={() => sn.setAgent(server, w.projectId, reset)}
                    >
                      Reset
                    </Button>
                  ) : null}
                  <span className="flex items-center gap-2 type-hint text-[var(--color-text-secondary)]">
                    Phone
                    <Toggle
                      size="sm"
                      data-testid="notify-agent-push"
                      aria-label={`Phone pushes from ${w.name}`}
                      checked={w.threadPush}
                      disabled={busy}
                      onChange={(next) => sn.setAgent(server, w.projectId, { threadPush: next })}
                    />
                  </span>
                  {w.sound !== null ? (
                    <span className="flex items-center gap-2 type-hint text-[var(--color-text-secondary)]">
                      Sound
                      <Toggle
                        size="sm"
                        data-testid="notify-agent-sound"
                        aria-label={`Sound from ${w.name}`}
                        checked={w.sound}
                        disabled={busy}
                        onChange={(next) => sn.setAgent(server, w.projectId, { sound: next })}
                      />
                    </span>
                  ) : null}
                  {email ? (
                    <span className="flex items-center gap-2 type-hint text-[var(--color-text-secondary)]">
                      Email
                      <Toggle
                        size="sm"
                        data-testid="notify-agent-email"
                        aria-label={`Email from ${w.name}`}
                        checked={!muted.has(w.projectId)}
                        disabled={busy}
                        onChange={(next) => sn.setEmail(server, w.projectId, next)}
                      />
                    </span>
                  ) : null}
                </div>
              </div>
            )
          })}
        </SettingsGroup>
      )}
    </div>
  )
}
