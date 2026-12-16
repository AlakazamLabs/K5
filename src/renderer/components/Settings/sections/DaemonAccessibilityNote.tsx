import React, { useEffect, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'

import { Button } from '@/components/ui/Button'
import { SETTING_ROW_HINT } from '../controls/SettingControls'
import { daemonCliGet } from '@/lib/daemon-cli'
import { scopeForHost } from '@/kessel/server-scope'
import { DAEMON_ACCESSIBILITY_LINE, DAEMON_HELPER_NAME, HOST_RESTART_ROUTE, type HostRestartStatus } from './terminal-host-restart'

// Settings → Accessibility, under the Accessibility row (0.47.6): agents get
// Accessibility through the daemon's helper app (it launches their terminal
// host), not through the app this row checks. So the person turns that
// helper on too. Its own answer comes from this Mac's daemon
// (`agentsAccessibility`, the daemon's AXIsProcessTrusted); an older daemon
// or a refusal shows the line without it.

export function DaemonAccessibilityNote(): React.JSX.Element {
  const [allowed, setAllowed] = useState<boolean | null>(null)
  const [error, setError] = useState<string | null>(null)

  // Asked on open and each time the window comes back (from System
  // Settings), as the page's own rows are.
  useEffect(() => {
    let live = true
    const ask = (): void => {
      daemonCliGet<HostRestartStatus>(scopeForHost('local'), HOST_RESTART_ROUTE)
        .then((s) => {
          if (live && typeof s.agentsAccessibility === 'boolean') setAllowed(s.agentsAccessibility)
        })
        .catch(() => undefined)
    }
    const onVisible = (): void => {
      if (!document.hidden) ask()
    }
    ask()
    window.addEventListener('focus', ask)
    document.addEventListener('visibilitychange', onVisible)
    return () => {
      live = false
      window.removeEventListener('focus', ask)
      document.removeEventListener('visibilitychange', onVisible)
    }
  }, [])

  const reveal = async (): Promise<void> => {
    setError(null)
    try {
      await invoke<string>('permissions_reveal_daemon_app')
    } catch (e) {
      setError(`Couldn’t show ${DAEMON_HELPER_NAME}: ${e instanceof Error ? e.message : String(e)}`)
    }
  }

  return (
    <div className="mt-1 space-y-1" data-testid="daemon-accessibility-note">
      {allowed !== null ? (
        <p className={SETTING_ROW_HINT} data-permission-status={allowed ? 'allowed' : 'not-allowed'}>
          {DAEMON_HELPER_NAME} (your agents): {allowed ? 'Allowed' : 'Not allowed'}
        </p>
      ) : null}
      {allowed !== true ? <p className={SETTING_ROW_HINT}>{DAEMON_ACCESSIBILITY_LINE}</p> : null}
      {allowed !== true ? (
        <Button variant="quiet" onClick={() => void reveal()}>
          Show {DAEMON_HELPER_NAME}
        </Button>
      ) : null}
      {error ? (
        <p role="alert" className="type-hint text-[var(--color-status-error-soft)]">
          {error}
        </p>
      ) : null}
    </div>
  )
}
