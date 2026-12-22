// @vitest-environment jsdom
// The Sessions button and its tray say Needs you from the daemon's own
// activity view, the one every agent row, tab and ring reads, so the
// triangle goes as soon as the daemon says the wait is over, whichever client
// answered it. The frames travel the real activity store (its snapshot pull
// and `activity_changed` handler); the app bus and the snapshot route are
// faked, and so is the roster (read once, while the prompt was open).

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render, screen } from '@testing-library/react'
import type { ActivityChangedEvent, ActivityDisplay, ActivityRow, ActivitySnapshot } from '@/stores/session-events'
import type { RosterEntry, RosterRow } from '@/stores/session-roster'

const h = vi.hoisted(() => ({
  activity: [] as Array<(e: ActivityChangedEvent) => void>,
  snapshots: [] as unknown[],
  roster: null as RosterEntry | null,
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@/lib/daemon-reconnect', () => ({ onDaemonConnected: vi.fn() }))
vi.mock('@/lib/completion-sound', () => ({ playCompletionSound: vi.fn() }))
vi.mock('@/stores/my-sounds', () => ({
  mySounds: () => null,
  windowSounds: () => null,
  whenMySoundsKnown: (_id: string, fn: (mine: null) => void) => fn(null),
}))
vi.mock('@/stores/session-events', async (importOriginal) => {
  const real = await importOriginal<typeof import('@/stores/session-events')>()
  const none = (): (() => void) => () => undefined
  return {
    ...real,
    onActivityChanged: (_s: unknown, fn: (e: ActivityChangedEvent) => void) => {
      h.activity.push(fn)
      return () => {
        const i = h.activity.indexOf(fn)
        if (i >= 0) h.activity.splice(i, 1)
      }
    },
    onAppHello: none,
    onAppResync: none,
    onSessionActivityChanged: none,
    onAgentStatusChanged: none,
    onSessionAddedApp: none,
    onSessionRemovedApp: none,
    onReadStateChanged: none,
  }
})
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: async (_scope: unknown, route: string) => {
    if (route !== 'activity/snapshot') throw new Error(`unexpected GET ${route}`)
    const next = h.snapshots.shift()
    if (!next) throw new Error('a snapshot was pulled but the test queued none')
    return next
  },
  daemonCliPost: async (_scope: unknown, route: string) => {
    throw new Error(`unexpected POST ${route}`)
  },
}))
vi.mock('@/stores/session-roster', () => ({
  attachSessionRoster: () => () => undefined,
  useSessionRoster: () => {
    if (!h.roster) throw new Error('no roster seeded')
    return h.roster
  },
}))

import { __resetActivityForTests, activityStore, attachActivity } from '@/stores/activity'
import { __resetUnreadForTests, unreadKey, useUnreadStore } from '@/stores/unread'
import type { ServerScope } from '@/kessel/server-scope'
import { useSessionsModel } from './useSessionsModel'
import { SessionsButtonView } from './SessionsButton'
import { SessionsTrayView } from './SessionsTray'

const SCOPE = {
  id: 'host:needs-you',
  isPrimary: true,
  isWindowHost: () => true,
  serverSupports: (f: string) => f === 'daemon-activity',
} as unknown as ServerScope
const ROOM = { scope: SCOPE, activityView: activityStore(SCOPE) }
const WS = { projectId: 'p-site', path: '/w/site' }
const INSTANCE = 'inst-1'

function actRow(display: ActivityDisplay): ActivityRow {
  return {
    sessionId: 's-main',
    agentName: 'p-site',
    projectId: 'p-site',
    workspacePath: '/w/site',
    harness: 'claude',
    display,
    lead: { state: display === 'waiting' ? 'waiting' : display === 'working' ? 'working' : 'idle', outcome: 'none', since: 0, promptId: null },
    children: { subagents: 0, shells: 0, monitors: 0, crons: 0, unknown: 0, owed: 0, waiting: 0 },
    turnStartedAt: null,
    evidenceAt: 1,
    evidenceSource: 'hook',
    reason: 'permission_prompt',
    staleSince: null,
    confirmed: true,
    rev: 1,
  }
}

function rollup(display: ActivityDisplay | null) {
  const counts = { working: 0, monitoring: 0, waiting: 0, unverifiable: 0, idle: 0 }
  if (display) counts[display] = 1
  return { projectId: 'p-site', workspacePath: '/w/site', display: display ?? 'idle', counts, since: null, live: display ? 1 : 0, busy: 0 }
}

/** The Primary, as the roster read it while its prompt was open. */
const PRIMARY: RosterRow = {
  address: 'site', handle: null, role: 'main', cli: 'claude', preset: 'claude', state: 'waiting', lastActiveAt: null,
  title: null, brief: null, conversationId: 'c-main', sessionId: 's-main', agentName: 'p-site', paneGroupId: null,
  worktree: null, branch: null, openedBy: null, attached: true, you: false,
}

function Harness(): React.JSX.Element {
  const model = useSessionsModel(ROOM, WS, true, 'site')
  return (
    <>
      <SessionsButtonView floating={false} count={model.all.length} needsYou={model.needsYou} open onToggle={() => {}} />
      <SessionsTrayView
        model={model}
        shownAgent="p-site"
        workspaceName="site"
        anchor={{ right: 1400, bottom: 60 }}
        onPick={() => {}}
        onMenu={() => {}}
        onNew={() => {}}
        onClose={() => {}}
      />
    </>
  )
}

/** The daemon's next frame, from whichever client's answer caused it. */
function daemonSays(seq: number, over: Partial<ActivityChangedEvent>): void {
  if (h.activity.length !== 1) throw new Error(`expected one activity handler, got ${h.activity.length}`)
  const e: ActivityChangedEvent = { kind: 'activity_changed', seq, instanceId: INSTANCE, row: null, removed: null, turnEnded: null, workspace: null, ...over }
  act(() => h.activity[0](e))
}

const button = (): HTMLElement => screen.getByRole('button', { name: /^Sessions: / })
const trayState = (): string | null => document.querySelector('[data-tray-row][data-session="p-site"] [data-tray-state]')?.getAttribute('data-tray-state') ?? null

let release: (() => void) | null = null

async function start(display: ActivityDisplay): Promise<void> {
  const snap: ActivitySnapshot = {
    instanceId: INSTANCE,
    seq: 1,
    serverNow: Date.now(),
    staleAfterSecs: 1800,
    rows: [actRow(display)],
    workspaces: [rollup(display)],
  }
  h.snapshots.push(snap)
  release = attachActivity(SCOPE)
  await vi.waitFor(() => expect(activityStore(SCOPE).getState().supported).toBe(true))
  render(<Harness />)
}

beforeEach(() => {
  h.activity.length = 0
  h.snapshots.length = 0
  h.roster = { loaded: true, error: null, rows: [PRIMARY], ended: [], sidecars: { live: 0, cap: 8 } }
  __resetUnreadForTests()
})

afterEach(() => {
  cleanup()
  release?.()
  release = null
  __resetActivityForTests()
  __resetUnreadForTests()
})

describe('Sessions button and tray: Needs you is the daemon\'s', () => {
  it('another client answers the prompt: the button\'s triangle and the tray\'s Needs you go, though a card still waits', async () => {
    // The agent also left a choice card in its Thread, still unanswered.
    useUnreadStore.setState({
      byKey: {
        [unreadKey('thread', 'c-main')]: { kind: 'thread', id: 'c-main', projectId: 'p-site', lastReadSeq: 3, lastSeq: 3, unread: 0, waiting: 1, muted: false, mutedUntil: null },
      },
    })
    await start('waiting')
    expect(button().getAttribute('aria-label')).toBe('Sessions: 1, 1 needs you')
    expect(button().querySelector('[data-sessions-button-ny] [data-status-shape="triangle"]')).not.toBeNull()
    expect(trayState()).toBe('needs-you')

    // Answered on the phone (or any other client): the daemon's row is idle.
    daemonSays(2, { row: actRow('idle'), workspace: rollup('idle') })

    expect(button().getAttribute('aria-label')).toBe('Sessions: 1')
    expect(button().querySelector('[data-sessions-button-ny]')).toBeNull()
    expect(trayState()).toBe('idle')
    expect(document.querySelector('[data-tray-state="needs-you"]')).toBeNull()
    // The card is still there to answer: the waiting dot, as in every unread badge.
    expect(document.querySelector('[data-tray-row][data-session="p-site"] [data-session-waiting="1"]')).not.toBeNull()

    // A new prompt brings it back: it is live, not latched off.
    daemonSays(3, { row: actRow('waiting'), workspace: rollup('waiting') })
    expect(button().querySelector('[data-sessions-button-ny]')).not.toBeNull()
    expect(trayState()).toBe('needs-you')
  })

  it('the session\'s row leaves the daemon\'s view: the roster\'s word, read during the wait, does not keep Needs you', async () => {
    await start('waiting')
    expect(trayState()).toBe('needs-you')

    daemonSays(2, { removed: 's-main', workspace: rollup(null) })

    expect(button().querySelector('[data-sessions-button-ny]')).toBeNull()
    expect(button().getAttribute('aria-label')).toBe('Sessions: 1')
    expect(trayState()).toBe('idle')
  })
})
