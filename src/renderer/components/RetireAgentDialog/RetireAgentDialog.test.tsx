// @vitest-environment jsdom
//
// The Retire Agent dialog: what it asks, what it sends, and that a retired
// agent leaves the working list, shows under Retired, and can be brought
// back. Only the server is faked: it keeps the retirement.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'

const h = vi.hoisted(() => ({
  posts: [] as { route: string; body: Record<string, unknown> }[],
  refuse: null as null | { status: number; hint: string },
  refusals: [] as { sender: string; path: string; count: number; lastAt: number }[],
  role: 'owner' as string | null,
  switched: false,
}))

vi.mock('@/components/Presence/PresenceKickButton', () => ({ fetchViewerRole: vi.fn(async () => h.role) }))

vi.mock('@/lib/daemon-cli', () => ({
  isHostSwitchedError: (e: unknown) => e instanceof Error && e.name === 'HostSwitchedError',
  daemonCliGet: vi.fn(async () => ({ refusals: h.refusals })),
  daemonCliPost: vi.fn(async (_scope: unknown, route: string, body: Record<string, unknown>) => {
    h.posts.push({ route, body })
    if (body.dryRun) {
      return {
        plan: { sessions: [{}], legacyTerminals: [], heartbeats: [{ name: 't', kind: 'heartbeat' }], jobs: [], computeGrants: [], appsServing: [] },
        warnings: ['support is the Point of Contact for: launch.'],
      }
    }
    if (h.switched) throw Object.assign(new Error('the window moved to another server'), { name: 'HostSwitchedError' })
    if (h.refuse) throw Object.assign(new Error(`HTTP ${h.refuse.status}`), { body: { error: { code: 'x', hint: h.refuse.hint } } })
    const { useProjectsStore } = await import('@/stores/projects')
    const retired = route === 'agent/retirement/set' ? { at: 1_800_000_000_000, note: String(body.note), successor: String(body.successor) } : undefined
    useProjectsStore.setState((s) => ({ projects: s.projects.map((p) => (p.path === body.q ? { ...p, retired } : p)) }))
    return route === 'agent/retirement/clear' ? { off: { heartbeats: ['triage'], reminders: [], jobs: ['collect'] } } : {}
  }),
}))
vi.mock('@/kessel/server-scope', () => ({ primaryScope: () => ({ id: 'local', serverSupports: () => true }) }))
vi.mock('@/lib/browser-overlay', () => ({ useBrowserOverlay: () => undefined }))
vi.mock('@/components/Sidebar/ProjectAvatar', () => ({ default: () => <span /> }))
vi.mock('@/stores/projects', async () => {
  const { create } = await import('zustand')
  return { useProjectsStore: create(() => ({ projects: [] as unknown[], fetchProjects: vi.fn(async () => undefined) })) }
})

import RetireAgentDialog from './RetireAgentDialog'
import RetiredAgents from '@/components/Sidebar/RetiredAgents'
import { useProjectsStore } from '@/stores/projects'
import { useRetireAgentDialogStore } from '@/stores/retire-agent-dialog'

const agent = (id: string, name: string) => ({ id, name, handle: id, path: `/w/${id}`, color: '#888', iconUrl: null, workspaces: [] })

beforeEach(() => {
  h.posts = []
  h.refuse = null
  h.refusals = []
  h.role = 'owner'
  h.switched = false
  localStorage.clear()
  useProjectsStore.setState({ projects: [agent('support', 'Support'), agent('sales', 'Sales')] } as never)
})
afterEach(() => {
  cleanup()
  act(() => useRetireAgentDialogStore.getState().close())
})

const both = (): void => {
  render(
    <>
      <RetiredAgents onContextMenu={() => undefined} />
      <RetireAgentDialog />
    </>,
  )
}

describe('RetireAgentDialog', () => {
  it('retires with the note and who to ask instead, then lists the agent under Retired', async () => {
    both()
    expect(screen.queryByText('Retired')).toBeNull()
    act(() => useRetireAgentDialogStore.getState().open('support'))
    await screen.findByText('Retire Support?')
    const plan = await screen.findByTestId('retire-plan')
    expect(plan.textContent).toContain('Its 1 open session closes now.')
    expect(plan.textContent).toContain('Point of Contact')
    expect(h.posts).toEqual([{ route: 'agent/retirement/set', body: { q: '/w/support', dryRun: true } }])

    fireEvent.click(screen.getByRole('button', { name: 'Who to ask instead' }))
    fireEvent.click(await screen.findByText('Sales'))
    fireEvent.change(screen.getByLabelText('Note'), { target: { value: ' Moved in December ' } })
    fireEvent.click(screen.getByRole('button', { name: 'Retire' }))
    await waitFor(() => expect(screen.queryByText('Retire Support?')).toBeNull())
    expect(h.posts[1]).toEqual({ route: 'agent/retirement/set', body: { q: '/w/support', note: 'Moved in December', successor: 'sales' } })

    // Folded: the section and its count. Open: the agent, and since when.
    expect(screen.getByTestId('retired-count').textContent).toBe('1')
    expect(screen.queryByText('Support')).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: /Retired/ }))
    expect(screen.getByText('Support')).toBeTruthy()
    expect(screen.getByText(/^Retired .*20\d\d$/)).toBeTruthy()
  })

  it('takes an agent on another server, and waits for its address', async () => {
    both()
    act(() => useRetireAgentDialogStore.getState().open('support'))
    await screen.findByTestId('retire-plan')
    fireEvent.click(screen.getByRole('button', { name: 'Who to ask instead' }))
    fireEvent.click(await screen.findByText('An agent on another server…'))
    const retire = screen.getByRole('button', { name: 'Retire' }) as HTMLButtonElement
    expect(retire.disabled).toBe(true)
    fireEvent.change(screen.getByLabelText('Its address'), { target: { value: 'support::alice.example.com' } })
    expect(retire.disabled).toBe(false)
    fireEvent.click(retire)
    await waitFor(() => expect(h.posts).toHaveLength(2))
    expect(h.posts[1].body.successor).toBe('support::alice.example.com')
  })

  it('brings one back, saying who still tries to reach it', async () => {
    h.refusals = [{ sender: 'sales', path: 'msg', count: 2, lastAt: 1_800_000_000_000 }]
    useProjectsStore.setState({
      projects: [{ ...agent('support', 'Support'), retired: { at: 1_800_000_000_000, note: 'Moved', successor: 'sales' } }, agent('sales', 'Sales')],
    } as never)
    both()
    fireEvent.click(screen.getByRole('button', { name: /Retired/ }))
    fireEvent.click(screen.getByText('Support'))
    await screen.findByText('Support is retired')
    expect(screen.getByText('Moved')).toBeTruthy()
    // The other agent by its name, not its handle.
    expect(screen.getByText('Sales')).toBeTruthy()
    expect((await screen.findByTestId('retired-refusals')).textContent).toContain('sales: 2 messages')
    fireEvent.click(screen.getByRole('button', { name: 'Bring back' }))
    // Then what is still off, and where to turn it on.
    expect(await screen.findByText('Support can work here again')).toBeTruthy()
    const off = screen.getByTestId('still-off').textContent
    expect(off).toContain('Heartbeats: triage')
    expect(off).toContain('Jobs: collect')
    expect(off).not.toContain('Reminders')
    expect(off).toContain('Settings → Workspaces / Agents → Support → Permissions')
    fireEvent.click(screen.getByRole('button', { name: 'Done' }))
    expect(screen.queryByText('Support can work here again')).toBeNull()
    expect(h.posts).toEqual([{ route: 'agent/retirement/clear', body: { q: '/w/support' } }])
    expect(screen.queryByTestId('retired-count')).toBeNull()
  })

  it('shows a Member what is known, but no Bring back', async () => {
    h.role = 'member'
    useProjectsStore.setState({ projects: [{ ...agent('support', 'Support'), retired: { at: 1_800_000_000_000, note: 'Moved', successor: '' } }] } as never)
    both()
    act(() => useRetireAgentDialogStore.getState().open('support'))
    await screen.findByText('Support is retired')
    await screen.findByText(/The owner or an admin can bring it back/)
    expect(screen.queryByRole('button', { name: 'Bring back' })).toBeNull()
  })

  it('closes when the window moves to another server, and says nothing of a request the move cut off', async () => {
    useProjectsStore.setState({ projects: [{ ...agent('support', 'Support'), retired: { at: 1, note: '', successor: '' } }] } as never)
    both()
    act(() => useRetireAgentDialogStore.getState().open('support'))
    h.switched = true
    fireEvent.click(await screen.findByRole('button', { name: 'Bring back' }))
    await waitFor(() => expect(h.posts.some((p) => p.route === 'agent/retirement/clear')).toBe(true))
    expect(screen.queryByRole('alert')).toBeNull()
    const { useConnectHostStore } = await import('@/stores/connect-host')
    act(() => useConnectHostStore.setState({ activeHost: { id: 'other', hostname: 'other.example.com', port: 443, token: 't' } as never }))
    expect(screen.queryByText('Support is retired')).toBeNull()
    expect(useRetireAgentDialogStore.getState().projectId).toBeNull()
    act(() => useConnectHostStore.setState({ activeHost: 'local' }))
  })

  it("stays open with the server's own words when it says no", async () => {
    h.refuse = { status: 403, hint: 'only the server’s owner unretires an agent' }
    useProjectsStore.setState({ projects: [{ ...agent('support', 'Support'), retired: { at: 1, note: '', successor: '' } }] } as never)
    both()
    act(() => useRetireAgentDialogStore.getState().open('support'))
    fireEvent.click(await screen.findByRole('button', { name: 'Bring back' }))
    expect(await screen.findByText('only the server’s owner unretires an agent')).toBeTruthy()
    expect(screen.getByText('Support is retired')).toBeTruthy()
  })
})
