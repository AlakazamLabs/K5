// Settings → Workspaces → a workspace → Agent → Workspace group: the
// "Desktop mode" switch (0363). Experimental and off by default. It changes
// the workspace's shell for everyone on the server and reopens their
// terminals and pages, so the owner or an Admin sets it (the server refuses
// anyone else, and the error shows here). Agents can't set it.

import { useCallback, useState } from 'react'
import type { ServerScope } from '@/kessel/server-scope'
import { SETTING_ROW_HINT, SETTING_ROW_LABEL, SettingSwitchRow } from '@/components/Settings/controls/SettingControls'
import { patchWindowProjects } from '@/components/Settings/PinnedTabSettingRows'
import { DESKTOP_MODE_SETTINGS_ID, isDesktopModeOn, writeDesktopMode } from '@/lib/desktop-mode-setting'
import { Tag, Toggle } from '@/components/ui'

export const DESKTOP_MODE_LABEL = 'Desktop mode'

const WHO = 'Owners and Admins turn this on.'
export const DESKTOP_MODE_HINT_OFF = `Experimental. Show this workspace's tabs and drawers as windows on a desktop, with one bar at the bottom. ${WHO}`
export const DESKTOP_MODE_HINT_ON = `Experimental. This workspace's tabs and drawers are windows on a desktop, for everyone on this server. ${WHO}`

export function DesktopModeSettingRow({
  project,
  scope,
}: {
  project: { id: string; path: string; desktopMode?: number }
  /** The server the workspace lives on. */
  scope: ServerScope
}): React.JSX.Element {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const enabled = isDesktopModeOn(project)

  const toggle = useCallback(async (): Promise<void> => {
    if (busy) return
    setBusy(true)
    setError(null)
    try {
      await writeDesktopMode(scope, project, !enabled, scope.isPrimary ? patchWindowProjects : null)
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(false)
    }
  }, [busy, scope, project, enabled])

  return (
    <SettingSwitchRow
      control={
        <Toggle
          checked={enabled}
          onChange={() => void toggle()}
          aria-label={DESKTOP_MODE_LABEL}
          disabled={busy}
          data-settings-id={DESKTOP_MODE_SETTINGS_ID}
        />
      }
    >
      <div className={`${SETTING_ROW_LABEL} flex items-center gap-2`}>
        {DESKTOP_MODE_LABEL}
        <Tag tone="muted" data-experimental-tag="">
          Experimental
        </Tag>
      </div>
      <div className={SETTING_ROW_HINT}>{enabled ? DESKTOP_MODE_HINT_ON : DESKTOP_MODE_HINT_OFF}</div>
      {error ? (
        <div role="alert" className="type-hint text-[var(--color-status-error-soft)] mt-1">
          {error}
        </div>
      ) : null}
    </SettingSwitchRow>
  )
}
