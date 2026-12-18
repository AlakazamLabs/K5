// Your Settings → Notifications → one server's agents (one per workspace,
// as `notify/prefs` lists them): your Phone and your Sound for each, with
// Reset back to the default, and your Email for each where you have a
// confirmed address on that server. Above them, your sounds for the whole
// server. Every switch writes your own row on that server only.

import { Button, Toggle } from '@/components/ui'
import { SETTING_ROW_HINT, SETTING_ROW_LABEL, SaveError, SaveNote, SettingsGroup, SettingsLoadState } from '../../controls/SettingControls'
import { AccessSheet } from '../../sections/AccessDialogs'
import { MySoundRows } from '../../sections/MySoundRows'
import { agentSourceLabel, ownChoicesReset } from '../../sections/notify-api'
import type { ProfileServer } from '../server-profiles-model'
import { SOUNDS_SHARED, confirmedEmail, type NotifyServerState } from '../notifications-model'
import type { ServerNotifications } from '../use-server-notifications'

export function NotificationAgentsSheet({
  server,
  state,
  sn,
  onClose,
}: {
  server: ProfileServer
  state: Extract<NotifyServerState, { kind: 'ok' }>
  sn: ServerNotifications
  onClose: () => void
}): React.JSX.Element {
  const prefs = state.prefs
  const email = confirmedEmail(state)
  const muted = new Set(state.email?.mutedWorkspaces ?? [])
  const busy = sn.busy(server)

  return (
    <AccessSheet
      title={`Agents on ${server.name}`}
      intro={
        <>
          Phone: a push to your phone when the agent posts in a Thread.
          {prefs.sound ? ' Sound: a sound on your computer when you’re not looking at it.' : ''}
          {email ? ` Email: a short notice to ${email}, if the agent sends one.` : ''} To quiet one Thread, mute it in the
          Thread.
        </>
      }
      onClose={onClose}
      testId="notify-agents-sheet"
    >
      {!prefs.server.enabled ? (
        <p className={SETTING_ROW_HINT} data-testid="notify-agents-bell-off">
          Notifications from {server.name} are off, so nothing pushes until you turn them back on.
        </p>
      ) : null}
      {prefs.sound ? (
        <div className="mb-4">
          <SettingsGroup title="Your sounds" card testId="notify-sounds">
            <MySoundRows sound={prefs.sound} busy={busy} save={sn.saveOf(server, 'sounds')} onChange={(c) => sn.setSounds(server, c)} />
          </SettingsGroup>
        </div>
      ) : (
        <p className={SETTING_ROW_HINT} data-testid="notify-sounds-shared">
          {SOUNDS_SHARED}
        </p>
      )}
      {prefs.workspaces.length === 0 ? (
        <SettingsLoadState kind="empty" title="No agents on this server yet" testId="notify-agents-empty" />
      ) : (
        <ul className="m-0 p-0 list-none divide-y divide-[var(--color-border)]" data-testid="notify-agents">
          {prefs.workspaces.map((w) => {
            const own = sn.saveOf(server, `agent:${w.projectId}`)
            const reset = ownChoicesReset(w)
            const mail = sn.saveOf(server, `email:${w.projectId}`)
            return (
              <li key={w.projectId} data-notify-agent={w.projectId} className="py-3 flex items-start justify-between gap-4">
                <div className="min-w-0">
                  <div className={`${SETTING_ROW_LABEL} truncate`}>{w.name}</div>
                  <div className={SETTING_ROW_HINT} data-testid="notify-agent-source">
                    {w.handle ? `${w.handle} · ` : ''}
                    {agentSourceLabel(w, prefs.principal)}
                  </div>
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
              </li>
            )
          })}
        </ul>
      )}
    </AccessSheet>
  )
}
