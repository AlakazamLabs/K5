// "Use the agent pane" (Beta, S8a) in Settings:
//
// - `AgentPaneField`, under a preset's model on Providers / Models: the
//   server's switch for the provider that preset starts. The daemon names
//   the provider per preset (`GET /cli/pane/support`), so a preset that
//   starts none of the pane's providers shows nothing. A provider the pane
//   can't run yet shows the switch off and disabled, with the reason.
// - `AgentPaneReadError`, once in the presets card: a read that failed.
// - `WorkspacePaneField`, beside a workspace's default model: the
//   workspace's own word (inherit, on, off) and what applies
//   (`GET` / `POST /cli/pane/workspace`). Never `workspace/set`.
//
// Every row shows only while at least one provider is supported
// (`paneRowsShown`). All rows draw from one read and one listener
// (`ensureAgentPane`). The words come from the brand table.
//
// The workspace row's answer belongs to one server and one workspace: a
// switch of either hides it at once and reads again, and an answer for
// the old pair never lands.

import React, { useCallback, useEffect, useRef, useState } from 'react'

import { BetaTag, Toggle } from '@/components/ui'
import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { primaryScope } from '@/kessel/server-scope'
import { activeHostKey, useConnectHostStore } from '@/stores/connect-host'
import { onProjectsChanged } from '@/stores/session-events'
import type { SettingEntry } from '../searchManifest'
import {
  ensureAgentPane,
  PANE_SWITCH_LABEL,
  paneReadFailedLine,
  paneRowsShown,
  paneUnavailableLine,
  presetPaneRow,
  useAgentPaneStore,
} from '@/stores/agent-pane'
import { SETTING_ROW_HINT, SETTING_ROW_LABEL, SettingDropdown, SettingRow } from '../controls/SettingControls'

/** The card the preset rows sit in (`AgentsSection`'s "Launch presets"). */
export const PRESETS_GROUP = 'Launch presets'

/** The two search entries, listed only while the rows show (`Settings.tsx`). */
export const AGENT_PANE_MANIFEST: SettingEntry[] = [
  {
    id: 'agents.agent-pane',
    section: 'agents',
    group: PRESETS_GROUP,
    label: PANE_SWITCH_LABEL,
    description: 'Per provider (Beta): run the agent in the agent pane instead of typing into its terminal app. Off by default; a workspace can override it',
    keywords: ['agent pane', 'pane', 'protocol', 'acp', 'beta', 'grok', 'agy', 'antigravity', 'claude', 'codex', 'provider'],
    beta: true,
  },
  {
    id: 'projects.agent-pane',
    section: 'projects',
    label: 'Agent pane',
    description: 'Whether this workspace runs its agent in the agent pane (Beta): follow the provider, on or off',
    keywords: ['agent pane', 'pane', 'protocol', 'acp', 'beta', 'inherit', 'override'],
    beta: true,
  },
]

/** The page-wide read: started once, whoever asks first. */
function usePaneSupport(): ReturnType<typeof useAgentPaneStore.getState>['support'] {
  useEffect(() => ensureAgentPane(), [])
  return useAgentPaneStore((s) => s.support)
}

/** Whether the rows show; for `Settings.tsx`'s search list too. */
export function useAgentPaneShown(): boolean {
  const support = usePaneSupport()
  return paneRowsShown(support)
}

export function AgentPaneReadError(): React.JSX.Element | null {
  useEffect(() => ensureAgentPane(), [])
  const readError = useAgentPaneStore((s) => s.readError)
  if (!readError) return null
  return (
    <div role="status" className="px-4 py-2 type-hint text-[var(--color-status-error-soft)]" data-testid="agent-pane-read-error">
      {paneReadFailedLine(readError)}
    </div>
  )
}

export function AgentPaneField({ presetId, label }: { presetId: string; label: string }): React.JSX.Element | null {
  const support = usePaneSupport()
  const busy = useAgentPaneStore((s) => s.busy)
  const error = useAgentPaneStore((s) => s.error)
  const setProvider = useAgentPaneStore((s) => s.setProvider)
  const [flipped, setFlipped] = useState(false)
  const row = presetPaneRow(support, presetId)
  if (!row || !paneRowsShown(support)) return null
  return (
    <div
      className="mt-1 flex flex-wrap items-center gap-x-2 gap-y-0.5"
      data-testid={`agent-pane-${presetId}`}
      data-settings-id="agents.agent-pane"
    >
      <span className={SETTING_ROW_LABEL}>{PANE_SWITCH_LABEL}</span>
      <BetaTag />
      <Toggle
        checked={row.supported && row.pane}
        disabled={!row.supported || busy !== null}
        onChange={(v: boolean) => {
          setFlipped(true)
          void setProvider(row.provider, v)
        }}
        aria-label={`${PANE_SWITCH_LABEL} for ${label}`}
        aria-busy={busy === row.provider || undefined}
      />
      {!row.supported ? (
        <span className={SETTING_ROW_HINT} data-testid={`agent-pane-unsupported-${presetId}`}>
          Not supported yet. {paneUnavailableLine(row.provider)}
        </span>
      ) : row.note ? (
        <span className={SETTING_ROW_HINT}>{row.note}</span>
      ) : null}
      {flipped && error?.provider === row.provider ? (
        <span role="alert" className="type-hint text-[var(--color-status-error-soft)]">
          {error.message}
        </span>
      ) : null}
    </div>
  )
}

/** `GET /cli/pane/workspace`'s answer. */
export interface WorkspacePane {
  workspace: string
  override: boolean | null
  effective: boolean
  source: 'workspace' | 'provider' | 'unsupported'
  provider: string | null
  provider_supported: boolean
}

/** The workspace's answer, read strictly. */
export function readWorkspacePane(v: unknown): WorkspacePane {
  const o = v as Record<string, unknown> | null
  if (
    !o ||
    typeof o !== 'object' ||
    typeof o.workspace !== 'string' ||
    !(o.override === null || typeof o.override === 'boolean') ||
    typeof o.effective !== 'boolean' ||
    !(o.source === 'workspace' || o.source === 'provider' || o.source === 'unsupported') ||
    !(o.provider === null || typeof o.provider === 'string') ||
    typeof o.provider_supported !== 'boolean'
  ) {
    throw new Error("the server's answer has no agent pane state for this workspace")
  }
  return {
    workspace: o.workspace,
    override: o.override,
    effective: o.effective,
    source: o.source,
    provider: o.provider,
    provider_supported: o.provider_supported,
  }
}

/** One line: what applies to this workspace's launches, and why. */
export function workspacePaneLine(s: WorkspacePane): string {
  const state = s.effective ? 'On' : 'Off'
  if (s.source === 'workspace') return `${state}: this workspace says so.`
  if (s.source === 'provider') return `${state}: the ${s.provider ?? 'provider'} setting on Providers / Models.`
  return `Off: ${paneUnavailableLine(s.provider ?? "this workspace's agent")}`
}

const CHOICES = [
  { value: 'inherit', label: 'Follow the provider' },
  { value: 'on', label: 'On' },
  { value: 'off', label: 'Off' },
]

function choiceOf(s: WorkspacePane): string {
  return s.override === null ? 'inherit' : s.override ? 'on' : 'off'
}

export function WorkspacePaneField({ projectId }: { projectId: string }): React.JSX.Element | null {
  const shown = useAgentPaneShown()
  const readError = useAgentPaneStore((s) => s.readError)
  const hostKey = useConnectHostStore((s) => activeHostKey(s.activeHost))
  // Which server and workspace the row is about; every answer carries the
  // pair it was asked for, and only the current pair's shows.
  const scopeKey = `${hostKey}|${projectId}`
  const currentKey = useRef(scopeKey)
  currentKey.current = scopeKey
  const alive = useRef(true)
  useEffect(() => {
    alive.current = true
    return () => {
      alive.current = false
    }
  }, [])
  const loadSeq = useRef(0)
  const [held, setHeld] = useState<{ key: string; pane: WorkspacePane } | null>(null)
  const [failed, setFailed] = useState<{ key: string; message: string } | null>(null)
  const [busyKey, setBusyKey] = useState<string | null>(null)
  const state = held?.key === scopeKey ? held.pane : null
  const error = failed?.key === scopeKey ? failed.message : null
  const busy = busyKey === scopeKey
  const load = useCallback(async () => {
    const id = ++loadSeq.current
    const key = scopeKey
    const lands = (): boolean => alive.current && loadSeq.current === id && currentKey.current === key
    try {
      const pane = readWorkspacePane(await daemonCliGet<unknown>(primaryScope(), 'pane/workspace', { workspace: projectId }))
      if (!lands()) return
      setHeld({ key, pane })
      setFailed(null)
    } catch (err) {
      if (!lands()) return
      setHeld(null)
      setFailed({ key, message: err instanceof Error ? err.message : String(err) })
    }
  }, [projectId, scopeKey])
  useEffect(() => {
    if (shown) void load()
  }, [shown, load])
  // The daemon's `projects_changed` on the window's server's events bus
  // (a workspace override set from the CLI or another window). Unlike the
  // Tauri `sync:projects`, it reaches a window on a remote server too.
  useEffect(() => {
    if (!shown) return
    return onProjectsChanged(primaryScope(), () => void load())
  }, [shown, load])
  if (readError) {
    return (
      <div role="status" className="type-hint text-[var(--color-status-error-soft)]" data-testid="workspace-pane-read-error">
        {paneReadFailedLine(readError)}
      </div>
    )
  }
  if (!shown) return null
  if (!state) {
    return error ? (
      <div role="status" className="type-hint text-[var(--color-status-error-soft)]" data-testid="workspace-pane-read-error">
        {paneReadFailedLine(error)}
      </div>
    ) : null
  }
  const choose = async (value: string): Promise<void> => {
    if (busy || value === choiceOf(state)) return
    const key = scopeKey
    const here = (): boolean => alive.current && currentKey.current === key
    setBusyKey(key)
    setFailed(null)
    try {
      const pane = readWorkspacePane(await daemonCliPost<unknown>(primaryScope(), 'pane/workspace', { workspace: projectId, pane: value }))
      if (!here()) return
      // Newer than any read still in flight: that one never lands.
      loadSeq.current += 1
      setHeld({ key, pane })
    } catch (err) {
      if (!here()) return
      setFailed({ key, message: err instanceof Error ? err.message : String(err) })
    } finally {
      if (alive.current) setBusyKey((b) => (b === key ? null : b))
    }
  }
  return (
    <SettingRow
      label={
        <span className="inline-flex items-center gap-2">
          Agent pane
          <BetaTag />
        </span>
      }
      settingId="projects.agent-pane"
      hint={workspacePaneLine(state)}
      field
      below={
        error ? (
          <span role="alert" className="type-hint text-[var(--color-status-error-soft)]">
            {error}
          </span>
        ) : undefined
      }
    >
      <SettingDropdown
        fullWidth
        value={choiceOf(state)}
        ariaLabel={`${PANE_SWITCH_LABEL} in this workspace`}
        options={CHOICES}
        disabled={busy}
        onChange={(v: string) => void choose(v)}
      />
    </SettingRow>
  )
}
