import React, { useCallback, useEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'

import { Button } from '@/components/ui'
import { SETTING_ROW_HINT, SettingRow } from '../controls/SettingControls'
import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { DaemonHttpError, httpStatusOf } from '@/lib/daemon-http-error'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { useConnectHostStore, type ActiveHost } from '@/stores/connect-host'
import { hostKeyOf, scopeForHost, type ServerScope } from '@/kessel/server-scope'
import { webFeatures } from '@/web/features'
import {
  daemonAccessibilityLine,
  DAEMON_HELPER_NAME,
  HOST_RESTART_DRAIN_SECONDS,
  HOST_RESTART_NOTICE,
  HOST_RESTART_ROUTE,
  HOST_RESTART_WHAT,
  hostRestartConfirmMessage,
  hostRestartView,
  hostRestartOutcome,
  type HostRestartStatus,
} from './terminal-host-restart'

// Settings → General → Advanced (0.47.6): the terminal host restart. Shown
// only while the server says the host (k2-ptyd) was started by another app
// (after the switch to this one), or while a restart runs. The route is the
// owner's or an admin's: anyone else gets 403 and sees nothing. Polls every
// 2 s only while a restart runs.
//
// One server at a time (review P1-7): the row is keyed to the window's server,
// so a switch starts it over (no state or poll carries across), every call
// goes to that server's own scope, and a restart confirmed for one server is
// never sent once the window moved to another.

const POLL_MS = 2000

function hostKeyOfActive(active: ActiveHost): string {
  return hostKeyOf(active === 'local' ? 'local' : active)
}

export function TerminalHostRestartRow(): React.JSX.Element | null {
  const active = useConnectHostStore((s) => s.activeHost)
  const key = hostKeyOfActive(active)
  return <HostRestartRowFor key={key} hostKey={key} active={active} />
}

function HostRestartRowFor({ hostKey, active }: { hostKey: string; active: ActiveHost }): React.JSX.Element | null {
  const [scope] = useState<ServerScope>(() => scopeForHost(active === 'local' ? 'local' : active))
  const [status, setStatus] = useState<HostRestartStatus | null>(null)
  const [ranHere, setRanHere] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  // A refused or failed POST stays on screen until the next try: a read
  // after it never clears it (review round 2).
  const [postError, setPostError] = useState<string | null>(null)
  const [revealError, setRevealError] = useState<string | null>(null)
  const confirm = useConfirmDialogStore((s) => s.confirm)
  const isLocal = active === 'local'
  const alive = useRef(true)
  const asking = useRef(false)

  const read = useCallback(async (): Promise<void> => {
    try {
      const s = await daemonCliGet<HostRestartStatus>(scope, HOST_RESTART_ROUTE)
      if (alive.current) {
        setStatus(s)
        setError(null)
      }
    } catch (e) {
      if (!alive.current) return
      // 403 (not the owner or an admin) and 404 (an older server): nothing to show.
      const st = httpStatusOf(e)
      if (st === 403 || st === 404) setStatus(null)
      else setError(`Couldn’t read the terminal host’s state: ${e instanceof Error ? e.message : String(e)}`)
    }
  }, [scope])

  useEffect(() => {
    alive.current = true
    void read()
    return () => {
      alive.current = false
    }
  }, [read])

  const running = status?.running === true
  useEffect(() => {
    if (!running) return
    const t = window.setInterval(() => void read(), POLL_MS)
    return () => window.clearInterval(t)
  }, [running, read])

  const view = hostRestartView(status, ranHere)
  if (view === 'hidden') return null

  const restart = async (): Promise<void> => {
    if (asking.current || busy) return
    asking.current = true
    try {
      const ok = await confirm({
        title: 'Restart the terminal host?',
        message: hostRestartConfirmMessage(active === 'local' ? null : active.label || active.hostname),
        confirmLabel: 'Restart terminal host',
        destructive: true,
        safeDefault: true,
      })
      if (!ok || !alive.current) return
      // The window moved to another server while the question was open:
      // this restart was for the one asked about.
      if (hostKeyOfActive(useConnectHostStore.getState().activeHost) !== hostKey) return
      setBusy(true)
      setPostError(null)
      let refresh = true
      try {
        await daemonCliPost(scope, HOST_RESTART_ROUTE, { drainSeconds: HOST_RESTART_DRAIN_SECONDS })
        if (alive.current) setRanHere(true)
      } catch (e) {
        if (!alive.current) return
        // One is under way already: show its progress.
        if (e instanceof DaemonHttpError && e.code === 'already_running') setRanHere(true)
        else {
          setPostError(`Couldn’t start the restart: ${e instanceof Error ? e.message : String(e)}`)
          refresh = e instanceof DaemonHttpError && e.code === 'not_needed'
        }
      }
      if (refresh && alive.current) await read()
    } finally {
      asking.current = false
      if (alive.current) setBusy(false)
    }
  }

  const reveal = async (): Promise<void> => {
    setRevealError(null)
    try {
      await invoke<string>('permissions_reveal_daemon_app')
    } catch (e) {
      if (alive.current) setRevealError(`Couldn’t show ${DAEMON_HELPER_NAME}: ${e instanceof Error ? e.message : String(e)}`)
    }
  }

  const canShowHelper = isLocal && webFeatures.permissions

  const action =
    view === 'needed' || view === 'failed' ? (
      <Button variant="default" className="flex-shrink-0" disabled={busy} onClick={() => void restart()} data-testid="terminal-host-restart">
        Restart terminal host
      </Button>
    ) : null

  const line =
    view === 'running'
      ? `Restarting the terminal host (${status?.run?.state ?? 'starting'})…`
      : view === 'done' || view === 'failed'
        ? hostRestartOutcome(status?.run)
        : view === 'needed'
          ? HOST_RESTART_WHAT
          : ''

  return (
    <SettingRow
      settingId="general.terminal-host-restart"
      testId="terminal-host-restart-row"
      label="Terminal host"
      hint={view === 'done' ? undefined : HOST_RESTART_NOTICE}
      below={
        <div className="space-y-1">
          {line ? (
            <p role="status" className={SETTING_ROW_HINT} data-testid="terminal-host-restart-line">
              {line}
            </p>
          ) : null}
          {status?.agentsAccessibility === false ? (
            <div className="space-y-1">
              <p className={SETTING_ROW_HINT}>{daemonAccessibilityLine(canShowHelper)}</p>
              {/* The desktop app on this Mac only: the hosted web client and
                  another server's helper can't be shown in this Finder. */}
              {canShowHelper ? (
                <Button variant="quiet" onClick={() => void reveal()} data-testid="reveal-daemon-app">
                  Show {DAEMON_HELPER_NAME}
                </Button>
              ) : null}
              {revealError ? <p role="alert" className="type-hint text-[var(--color-status-error-soft)]">{revealError}</p> : null}
            </div>
          ) : null}
          {postError ?? error ? (
            <p role="alert" className="type-hint text-[var(--color-status-error-soft)]" data-testid="terminal-host-restart-error">
              {postError ?? error}
            </p>
          ) : null}
        </div>
      }
    >
      {action}
    </SettingRow>
  )
}
