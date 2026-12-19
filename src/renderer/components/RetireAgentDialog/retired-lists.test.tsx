// @vitest-environment jsdom
//
// The agent lists follow a retire and a return at once: in the window that
// asked, while its dialog is still open, and in any other window, on the
// server's "projects changed". The agent list, its Retired section, the
// dialog and the list's store are the real ones; only the server is faked,
// and it alone knows who is retired.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'

const server = vi.hoisted(() => ({
  retired: null as null | { at: number; note: string; successor: string },
  tellWindows: [] as (() => void)[],
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => {
    if (route === 'agent/retirement/status') return { refusals: [] }
    if (route === 'auth/whoami') return { role: 'owner' }
    if (route !== 'projects/list') return {}
    const row = (id: string, name: string) => ({
      id, name, handle: id, path: `/w/${id}`, color: '#61afef', iconUrl: null, pinned: 0, focusGroupId: null, tabOrder: 0,
      workspaces: [{ id: `ws-${id}`, projectId: id, type: 'main', navVisible: 0 }],
    })
    return [{ ...row('support', 'Support'), ...(server.retired ? { retired: server.retired } : {}) }, row('sales', 'Sales')]
  }),
  daemonCliGetText: vi.fn(async () => ''),
  isHostSwitchedError: () => false,
  daemonCliPostQuery: vi.fn(async () => ({})),
  daemonCliPost: vi.fn(async (_scope: unknown, route: string, body: { dryRun?: boolean; note?: string; successor?: string }) => {
    if (body.dryRun) return { plan: { sessions: [], legacyTerminals: [], heartbeats: [], jobs: [], computeGrants: [], appsServing: [] }, warnings: [] }
    if (route === 'agent/retirement/set') server.retired = { at: 1_800_000_000_000, note: body.note ?? '', successor: body.successor ?? '' }
    if (route === 'agent/retirement/clear') {
      server.retired = null
      return { off: { heartbeats: ['triage'], reminders: [], jobs: [] } }
    }
    return {}
  }),
  withHostCliSlot: async <T,>(_scope: unknown, fn: () => Promise<T>): Promise<T> => fn(),
}))
vi.mock('@/stores/session-events', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/stores/session-events')>()),
  onProjectsChanged: (_scope: unknown, fn: () => void) => {
    server.tellWindows.push(fn)
    return () => undefined
  },
}))
vi.mock('@/lib/daemon-settings', () => ({ settingsGet: vi.fn(async () => ({})), settingsUpdate: vi.fn(async () => ({})) }))
vi.mock('@/lib/browser-overlay', () => ({ useBrowserOverlay: () => undefined }))
vi.mock('@/lib/context-menu', () => ({ showContextMenu: vi.fn(async () => null) }))
vi.mock('@/stores/activity', () => ({ useActivity: () => 'idle', workspaceDisplay: () => 'idle', projectHasUnseen: () => false }))
vi.mock('@/components/AgentStatus/useAgentStatus', () => ({
  useAgentStatus: () => ({ heartbeat: false, live: null, working: false, status: 'idle', title: '', workingTitle: '' }),
}))
vi.mock('@/hooks/useGit', () => ({ useGitInfo: () => ({ data: undefined }) }))
vi.mock('@/components/Sidebar/ProjectAvatar', () => ({ default: () => <span /> }))
vi.mock('@/components/Presence/PresenceWorkspaceAvatars', () => ({ default: () => null }))
vi.mock('@/components/Sidebar/NavProjectTags', () => ({ NavProjectTags: () => null }))
vi.mock('@/components/Sidebar/ActiveBar', () => ({ default: () => null }))
vi.mock('@/components/Sidebar/ResizeHandle', () => ({ default: () => null }))
vi.mock('@/components/Sidebar/WorktreeDialog', () => ({ default: () => null }))
vi.mock('@/components/GrokBots/GrokBotRows', () => ({ GrokBotSidebarSection: () => null }))

import Sidebar from '@/components/Sidebar/Sidebar'
import { _resetProjectsChangedSyncForTests, _resetProjectsLoadedForTests, useProjectsStore } from '@/stores/projects'
import { resetProjectsListCacheForTests } from '@/lib/projects-list-cache'
import { useRetireAgentDialogStore } from '@/stores/retire-agent-dialog'
import RetireAgentDialog from './RetireAgentDialog'

/** The working agents' rows, as the list shows them. */
const working = (): string[] =>
  Array.from(document.querySelectorAll('[data-agent-row]')).flatMap((r) => ['Support', 'Sales'].filter((n) => r.textContent?.includes(n)))
const retiredCount = (): string | null => screen.queryByTestId('retired-count')?.textContent ?? null

const RETIRED = { at: 1_800_000_000_000, note: '', successor: '' }

beforeEach(async () => {
  localStorage.clear()
  server.retired = null
  useProjectsStore.setState({ projects: [], activeProjectId: null, activeWorkspaceId: null })
  _resetProjectsLoadedForTests()
  _resetProjectsChangedSyncForTests()
  await resetProjectsListCacheForTests()
})
afterEach(() => {
  cleanup()
  act(() => useRetireAgentDialogStore.getState().close())
})

async function windowOpen(): Promise<void> {
  render(
    <>
      <Sidebar />
      <RetireAgentDialog />
    </>,
  )
  await act(async () => useProjectsStore.getState().fetchProjects())
}

describe('the agent lists after a retire or a return', () => {
  it('are right in the window that brought it back while its dialog still lists what is off', async () => {
    server.retired = RETIRED
    await windowOpen()
    expect(working()).toEqual(['Sales'])
    expect(retiredCount()).toBe('1')

    act(() => useRetireAgentDialogStore.getState().open('support'))
    fireEvent.click(await screen.findByRole('button', { name: 'Bring back' }))
    await screen.findByText('Support can work here again')
    await waitFor(() => expect(working()).toEqual(['Support', 'Sales']))
    expect(retiredCount()).toBeNull()
    expect(screen.getByTestId('still-off').textContent).toContain('triage')
  })

  it('are right in the window that retired it', async () => {
    await windowOpen()
    expect(working()).toEqual(['Support', 'Sales'])
    act(() => useRetireAgentDialogStore.getState().open('support'))
    await screen.findByTestId('retire-plan')
    fireEvent.click(screen.getByRole('button', { name: 'Retire' }))
    await waitFor(() => expect(working()).toEqual(['Sales']))
    expect(retiredCount()).toBe('1')
  })

  it('follow in another window, on the server’s word alone', async () => {
    await windowOpen()
    expect(server.tellWindows.length).toBeGreaterThan(0)
    const tell = (): void => act(() => server.tellWindows.forEach((fn) => fn()))

    server.retired = RETIRED
    tell()
    await waitFor(() => expect(working()).toEqual(['Sales']))
    expect(retiredCount()).toBe('1')

    server.retired = null
    tell()
    await waitFor(() => expect(working()).toEqual(['Support', 'Sales']))
    expect(retiredCount()).toBeNull()
  })
})
