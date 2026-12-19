// @vitest-environment jsdom
// 0.47.7: an agent's bell and its right-click "Mute this agent’s sounds" are the
// person's own choice, kept by the agent's server with their login. On a
// server without `notify-sound-v1` the bell still writes the one shared
// switch per workspace, as before.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react'
import { createStore } from 'zustand/vanilla'

type Json = Record<string, unknown>
const cli = vi.hoisted(() => ({
  sound: true,
  source: 'default',
  gets: [] as string[],
  posts: [] as Array<{ scope: string; route: string; body: Json }>,
  fail: false,
  unread: false,
}))
const prefs = (): Json => ({
  principal: 'sam',
  sound: { all: null, when: null, tone: null, volume: null, default: { on: true, tone: 'chime', volume: 50 } },
  workspaces: [{ projectId: 'p1', name: 'sales', threadPush: true, sound: cli.sound, soundSource: cli.source }],
})

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_s: unknown, route: string) => {
    cli.gets.push(route)
    if (cli.unread) throw new Error('offline')
    if (route === 'notify/prefs') return prefs()
    throw new Error(`unexpected GET ${route}`)
  }),
  daemonCliPost: vi.fn(async (scope: { id: string }, route: string, body: Json) => {
    cli.posts.push({ scope: scope.id, route, body })
    if (cli.fail) throw new Error('daemon said no')
    const w = (body as { workspace?: { sound?: boolean } }).workspace
    if (typeof w?.sound === 'boolean') Object.assign(cli, { sound: w.sound, source: 'user' })
    return prefs()
  }),
}))
vi.mock('@/stores/session-events', async (orig) => ({
  ...(await orig<typeof import('@/stores/session-events')>()),
  onNotifyPrefsChanged: () => () => undefined,
  onAppHello: () => () => undefined,
}))

import { WorkspaceCompletionSoundBell } from './WorkspaceCompletionSoundToggle'
import { AGENT_SOUND_MENU_ID, agentSoundMenuItems, runAgentSoundPick } from '@/lib/agent-sound-menu'
import { __resetMySoundsForTests } from '@/stores/my-sounds'
import { renderInRoom, testRoom } from '@/test-utils/room'
import { fakeScope } from '@/test-utils/fake-scope'
import type { ServerScope } from '@/kessel/server-scope'

const B = fakeScope('b.example.com')
const OLD: ServerScope = { ...fakeScope('old.example.com'), serverSupports: () => false }

function render(scope: ServerScope, opts: { readOnly?: boolean; shared?: number } = {}): void {
  const room = testRoom({ tabs: createStore(() => ({})), isPrimary: false, scope, readOnly: opts.readOnly ?? false, key: 'b' })
  renderInRoom(room, <WorkspaceCompletionSoundBell project={{ id: 'p1', path: '/srv/sales', completionSoundEnabled: opts.shared ?? 1 }} />)
}
const bell = (): HTMLElement => screen.getByTestId('workspace-completion-bell')

beforeEach(() => {
  __resetMySoundsForTests()
  Object.assign(cli, { sound: true, source: 'default', gets: [], posts: [], fail: false, unread: false })
})
afterEach(() => {
  cleanup()
  __resetMySoundsForTests()
})

describe('an agent’s bell', () => {
  it('a click changes only your own record, on the agent’s own server', async () => {
    render(B)
    await waitFor(() => expect(bell().title).toBe('Sound from this agent: on, for you. Click to turn it off'))
    fireEvent.click(bell())
    await waitFor(() => expect(bell().getAttribute('aria-checked')).toBe('false'))
    expect(cli.posts).toEqual([{ scope: B.id, route: 'notify/prefs', body: { workspace: { projectId: 'p1', sound: false } } }])
  })

  it('shows your choice, not the shared switch', async () => {
    Object.assign(cli, { sound: false, source: 'user' })
    render(B, { shared: 1 })
    await waitFor(() => expect(bell().getAttribute('aria-checked')).toBe('false'))
  })

  it('a refusal puts it back', async () => {
    cli.fail = true
    render(B)
    await waitFor(() => expect(bell().title).toContain('on, for you'))
    await act(async () => void fireEvent.click(bell()))
    expect(cli.posts).toHaveLength(1)
    await waitFor(() => expect(bell().getAttribute('aria-checked')).toBe('true'))
  })

  it('a view-only room writes nothing', async () => {
    render(B, { readOnly: true })
    await waitFor(() => expect(bell().title).toContain('on, for you'))
    await act(async () => void fireEvent.click(bell()))
    expect(cli.posts).toEqual([])
  })

  it('choices that couldn’t be read: it says so, and a click still sets yours', async () => {
    cli.unread = true
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {})
    render(B)
    await waitFor(() => expect(warn).toHaveBeenCalled())
    expect(bell().title).toBe('Your choice for this agent hasn’t been read yet. Click to turn its sound off for you')
    await act(async () => void fireEvent.click(bell()))
    expect(cli.posts.map((p) => p.body)).toEqual([{ workspace: { projectId: 'p1', sound: false } }])
    expect(bell().getAttribute('aria-checked')).toBe('false')
    expect(bell().title).toBe('Sound from this agent: off, for you. Click to turn it on')
    warn.mockRestore()
  })

  it('an older server keeps its one shared switch', async () => {
    render(OLD, { shared: 0 })
    expect(bell().getAttribute('aria-checked')).toBe('false')
    await act(async () => void fireEvent.click(bell()))
    expect(cli.gets).toEqual([])
    expect(cli.posts).toEqual([
      { scope: OLD.id, route: 'workspace/set', body: { project: '/srv/sales', fields: { completion_sound_enabled: '1' } } },
    ])
  })
})

describe('the agent’s menu', () => {
  it('offers the same choice as a plain item whose words flip', async () => {
    render(B)
    await waitFor(() => expect(agentSoundMenuItems(B, 'p1')).toEqual([{ id: AGENT_SOUND_MENU_ID, label: 'Mute this agent’s sounds', tooltip: 'Only for you' }]))
    await act(async () => runAgentSoundPick(B, 'p1'))
    expect(agentSoundMenuItems(B, 'p1')[0].label).toBe('Unmute this agent’s sounds')
    expect(bell().getAttribute('aria-checked')).toBe('false')
  })

  it('offers nothing on an older server', () => {
    expect(agentSoundMenuItems(OLD, 'p1')).toEqual([])
  })
})
