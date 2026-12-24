import React, { useEffect, useState } from 'react'
import { BetaTag, Toggle } from '@/components/ui'
import { SETTING_ROW_HINT, SETTING_ROW_LABEL, SaveError, SaveNote, SettingSwitchRow, useSaveStatus } from '../controls/SettingControls'
import type { SettingEntry } from '../searchManifest'
import { daemonCliGet, daemonCliPostQuery } from '@/lib/daemon-cli'
import { DaemonHttpError, httpStatusOf } from '@/lib/daemon-http-error'
import { primaryScope, type ServerScope } from '@/kessel/server-scope'
import { PRODUCT_NAME } from '@/lib/brand'

// Settings → Terminal → Engine: "New terminal engine" (kessel-term, the
// daemon's `kesselTerm` setting, `terminal_engine.rs`). On: terminals that
// start from now on run on the new engine; running ones keep theirs. Off by
// default. The truth is the server's: `GET /cli/terminal/engine` says it,
// and the owner or an Admin changes it (`POST /cli/terminal/engine/set
// ?on=…`, the same route `k5 terminal engine on|off` uses); everyone else
// sees it read-only. A server without the route (older), or a build where
// the new engine isn't wired in yet (`available: false`), shows nothing. A
// server whose workspace terminals keep the current engine (it gives agents
// their own identity) says so in `identityNote`, shown under the hint.

export const TERMINAL_ENGINE_LABEL = 'New terminal engine'
export const TERMINAL_ENGINE_HINT = `New terminals use the new engine; running ones keep theirs. ${PRODUCT_NAME} Agent sessions keep the current engine for now.`
export const TERMINAL_ENGINE_MANAGERS_ONLY = 'Only the owner or an admin of this server can change this.'

export const TERMINAL_ENGINE_MANIFEST: SettingEntry[] = [
  {
    id: 'terminal.engine',
    section: 'terminal',
    group: 'Engine',
    label: TERMINAL_ENGINE_LABEL,
    description: `${TERMINAL_ENGINE_HINT} Off by default. Owner or Admin.`,
    keywords: ['engine', 'kessel', 'kessel-term', 'new', 'terminal', 'beta', 'osc 5377'],
  },
]

/** `GET /cli/terminal/engine`. */
export interface TerminalEngine {
  on: boolean
  canChange: boolean
  /** False in a build where kessel-term isn't wired into sessions yet: the
   *  switch can't be reached, so the row isn't shown. */
  available?: boolean
  note?: string
  /** The server's own line when its workspace terminals keep the current
   *  engine for now (null or absent: none). */
  identityNote?: string | null
}

/** The server's identity line, or null when it sent none. */
export function identityNoteOf(e: TerminalEngine | null): string | null {
  const n = e?.identityNote
  return typeof n === 'string' && n.trim() ? n.trim() : null
}

/** The server's switch, or null: an older server (404), a login that may
 *  not read it (403), a build without the new engine (`available: false`),
 *  or an answer that isn't one. */
export async function readTerminalEngine(scope: ServerScope): Promise<TerminalEngine | null> {
  try {
    const e = await daemonCliGet<TerminalEngine>(scope, 'terminal/engine')
    if (!e || typeof e.on !== 'boolean' || typeof e.canChange !== 'boolean' || e.available === false) return null
    return e
  } catch (err) {
    const st = httpStatusOf(err)
    if (st === 403 || st === 404) return null
    throw err
  }
}

/** The server's own words for a refusal, else the error's. */
function refusalText(err: unknown): string {
  if (err instanceof DaemonHttpError) {
    const body = err.body as { error?: unknown } | null
    if (typeof body?.error === 'string' && body.error.trim()) return body.error.trim()
  }
  return err instanceof Error ? err.message : String(err)
}

/** Whether this window's server shows the switch (it answers the read and
 *  has the new engine): the settings search lists the row only then, so no
 *  search result leads to a page without it. */
export function useTerminalEngineShown(): boolean {
  const [shown, setShown] = useState(false)
  useEffect(() => {
    let live = true
    readTerminalEngine(primaryScope())
      .then((e) => {
        if (live) setShown(!!e)
      })
      .catch(() => {
        if (live) setShown(false)
      })
    return () => {
      live = false
    }
  }, [])
  return shown
}

export function TerminalEngineRow({ scope }: { scope: ServerScope }): React.JSX.Element | null {
  const [engine, setEngine] = useState<TerminalEngine | null>(null)
  const [hidden, setHidden] = useState(false)
  const [busy, setBusy] = useState(false)
  const save = useSaveStatus()

  useEffect(() => {
    let live = true
    readTerminalEngine(scope)
      .then((e) => {
        if (!live) return
        if (!e) setHidden(true)
        else setEngine(e)
      })
      // A read that fails (a server still starting, a dropped link) shows
      // nothing, as a server without the switch does: never a row for a
      // switch this server may not have.
      .catch(() => {
        if (live) setHidden(true)
      })
    return () => {
      live = false
    }
  }, [scope])

  if (hidden || !engine) return null

  const canChange = !!engine?.canChange
  const on = engine?.on ?? false

  const flip = (): void => {
    if (!canChange || busy || !engine) return
    setBusy(true)
    save.reset()
    daemonCliPostQuery<TerminalEngine>(scope, 'terminal/engine/set', { on: !on })
      .then((e) => {
        if (e && typeof e.on === 'boolean')
          setEngine({ on: e.on, canChange: e.canChange !== false, identityNote: 'identityNote' in e ? e.identityNote : engine.identityNote })
        save.saved()
      })
      .catch((e: unknown) => save.failed(new Error(refusalText(e))))
      .finally(() => setBusy(false))
  }

  return (
    <SettingSwitchRow
      settingId="terminal.engine"
      testId="terminal-engine-row"
      control={
        <>
          <SaveNote state={save.state} />
          <Toggle checked={on} onChange={flip} disabled={!canChange || busy || !engine} aria-label={TERMINAL_ENGINE_LABEL} />
        </>
      }
    >
      <div className={SETTING_ROW_LABEL}>
        {TERMINAL_ENGINE_LABEL} <BetaTag />
      </div>
      <div className={SETTING_ROW_HINT}>{TERMINAL_ENGINE_HINT}</div>
      {identityNoteOf(engine) ? <div className={SETTING_ROW_HINT} data-testid="terminal-engine-identity-note">{identityNoteOf(engine)}</div> : null}
      {engine && !canChange ? <div className={SETTING_ROW_HINT}>{TERMINAL_ENGINE_MANAGERS_ONLY}</div> : null}
      <SaveError state={save.state} />
    </SettingSwitchRow>
  )
}
