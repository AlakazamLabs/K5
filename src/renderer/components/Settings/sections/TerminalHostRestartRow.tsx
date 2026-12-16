import React, { useCallback, useEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'

import { Button } from '@/components/ui'
import { SETTING_ROW_HINT, SettingRow } from '../controls/SettingControls'
import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { httpStatusOf } from '@/lib/daemon-http-error'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { useConnectHostStore } from '@/stores/connect-host'
import type { ServerScope } from '@/kessel/server-scope'
import {
  DAEMON_ACCESSIBILITY_LINE,
  DAEMON_HELPER_NAME,
  HOST_RESTART_DRAIN_SECONDS,
  HOST_RESTART_NOTICE,
  HOST_RESTART_ROUTE,
  HOST_RESTART_WHAT,
  hostRestartOutcome,
  hostRestartView,
  type HostRestartStatus,
} from './terminal-host-restart'

// Settings → General → Advanced (0.47.6): the terminal host restart. Shown
// only while the server says the host (k2-ptyd) was started by another app
// (after the switch to this one), or while a restart runs. The route is the
// owner's or an admin's: anyone else gets 403 and sees nothing. Polls every
// 2 s only while a restart runs.

const POLL_MS = 2000

export function TerminalHostRestartRow({ scope }: { scope: ServerScope }): React.JSX.Element | null {
  const [status, setStatus] = useState<HostRestartStatus | null>(null)
  const [ranHere, setRanHere] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [revealError, setRevealError] = useState<string | null>(null)
  const confirm = useConfirmDialogStore((s) => s.confirm)
  const isLocal = useConnectHostStore((s) => s.activeHost) === 'local'
  const alive = useRef(true)

  const read = useCallback(async (): Promise<void> => {
    try {
      const s = await daemonCliGet<HostRestartStatus>(scope, HOST_RESTART_ROUTE)
      if (alive.current) setStatus(s)
    } catch (e) {
      // 403 (not the owner or an admin) and 404 (an older server): nothing to show.
      const st = httpStatusOf(e)
      if (alive.current && (st === 403 || st === 404)) setStatus(null)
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
    const ok = await confirm({
      title: 'Restart the terminal host?',
      message: HOST_RESTART_WHAT,
      confirmLabel: 'Restart terminal host',
      destructive: true,
    })
    if (!ok) return
    setBusy(true)
    setError(null)
    try {
      await daemonCliPost(scope, HOST_RESTART_ROUTE, { drainSeconds: HOST_RESTART_DRAIN_SECONDS })
      setRanHere(true)
      await read()
    } catch (e) {
      setError(`Couldn’t start the restart: ${e instanceof Error ? e.message : String(e)}`)
    } finally {
      setBusy(false)
    }
  }

  const reveal = async (): Promise<void> => {
    setRevealError(null)
    try {
      await invoke<string>('permissions_reveal_daemon_app')
    } catch (e) {
      setRevealError(`Couldn’t show ${DAEMON_HELPER_NAME}: ${e instanceof Error ? e.message : String(e)}`)
    }
  }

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
        : HOST_RESTART_WHAT

  return (
    <SettingRow
      settingId="general.terminal-host-restart"
      testId="terminal-host-restart-row"
      label="Terminal host"
      hint={view === 'done' ? undefined : HOST_RESTART_NOTICE}
      below={
        <div className="space-y-1">
          <p role="status" className={SETTING_ROW_HINT} data-testid="terminal-host-restart-line">
            {line}
          </p>
          {status?.agentsAccessibility === false ? (
            <div className="space-y-1">
              <p className={SETTING_ROW_HINT}>{DAEMON_ACCESSIBILITY_LINE}</p>
              {isLocal ? (
                <Button variant="quiet" onClick={() => void reveal()} data-testid="reveal-daemon-app">
                  Show {DAEMON_HELPER_NAME}
                </Button>
              ) : null}
              {revealError ? <p role="alert" className="type-hint text-[var(--color-status-error-soft)]">{revealError}</p> : null}
            </div>
          ) : null}
          {error ? (
            <p role="alert" className="type-hint text-[var(--color-status-error-soft)]">
              {error}
            </p>
          ) : null}
        </div>
      }
    >
      {action}
    </SettingRow>
  )
}
