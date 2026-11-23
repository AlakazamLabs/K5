// @vitest-environment jsdom

// "Use the agent pane" (Beta, S8a) in Settings. The preset rows draw from
// one `GET /cli/pane/support` and one `sync:settings` listener, however many
// rows there are. Every row hides while no provider is supported, so these
// render them with a supported answer. A preset with no pane provider draws
// nothing; an unsupported provider's switch is off and disabled with the
// plain sentence; a flip posts exactly `{provider, pane}`. A failed read
// shows a line, never hidden switches; a server from before the switch
// (404) shows nothing. The workspace row reads and writes `pane/workspace`,
// never `workspace/set`. Search finds both rows only while they show, and
// lands on the row.

import React from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'

const h = vi.hoisted(() => ({
  answers: {} as Record<string, unknown>,
  getErrors: {} as Record<string, Error>,
  postAnswer: null as unknown,
  postError: null as Error | null,
  gets: [] as Array<{ route: string; params: unknown }>,
  posts: [] as Array<{ route: string; body: unknown }>,
  listens: [] as string[],
  /** Held requests, per route: each call takes the route's next hold, if
   *  any, and answers once it opens, with the answer set when it started. */
  holds: {} as Record<string, Array<Promise<void>>>,
  /** `projects_changed` handlers on the window's server's events bus. */
  projectsChanged: [] as Array<(e: unknown) => void>,
}))

/** A hold for the route's next request, and the key that opens it. */
function hold(route: string): () => void {
  let open!: () => void
  ;(h.holds[route] ??= []).push(new Promise<void>((r) => (open = r)))
  return open
}

/** The pane's own reads (a server switch makes other stores read too). */
const paneGets = (route: string): Array<{ route: string; params: unknown }> => h.gets.filter((g) => g.route === route)

// A server switch makes other stores read the new server over the network:
// none leaves this test.
vi.stubGlobal(
  'fetch',
  vi.fn(async () => {
    throw new Error('no network in this test')
  }),
)

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async (event: string) => {
    h.listens.push(event)
    return () => {}
  }),
}))

vi.mock('@/stores/session-events', async (orig) => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return {
    ...(await orig<typeof import('@/stores/session-events')>()),
    onProjectsChanged: primaryOnly((fn: (e: unknown) => void) => {
      h.projectsChanged.push(fn)
      return () => void h.projectsChanged.splice(h.projectsChanged.indexOf(fn), 1)
    }),
  }
})

vi.mock('@/lib/daemon-cli', async (orig) => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return {
    ...(await orig<typeof import('@/lib/daemon-cli')>()),
    daemonCliGet: primaryOnly(async (route: string, params?: unknown) => {
      h.gets.push({ route, params })
      const error = h.getErrors[route]
      const known = route in h.answers
      const a = h.answers[route]
      const answer = typeof a === 'function' ? (a as (p: unknown) => unknown)(params) : a
      const wait = h.holds[route]?.shift()
      if (wait) await wait
      if (error) throw error
      if (!known) throw new Error(`no answer for ${route}`)
      return answer
    }),
    daemonCliPost: primaryOnly(async (route: string, body: unknown) => {
      h.posts.push({ route, body })
      const error = h.postError
      const answer = h.postAnswer
      const wait = h.holds[route]?.shift()
      if (wait) await wait
      if (error) throw error
      return answer
    }),
  }
})

import { DaemonHttpError } from '@/lib/daemon-http-error'
import { listen } from '@tauri-apps/api/event'
import { useConnectHostStore } from '@/stores/connect-host'
import { PRODUCT_NAME } from '@/lib/brand'
import {
  PANE_SWITCH_LABEL,
  paneReadFailedLine,
  paneRowsShown,
  paneUnavailableLine,
  presetPaneRow,
  readPaneSupport,
  resetAgentPaneForTests,
} from '@/stores/agent-pane'
import {
  AGENT_PANE_MANIFEST,
  AgentPaneField,
  AgentPaneReadError,
  PRESETS_GROUP,
  readWorkspacePane,
  WorkspacePaneField,
  workspacePaneLine,
} from './AgentPaneFields'
import { AGENTS_MANIFEST } from './AgentsSection'
import { PROJECTS_MANIFEST } from './ProjectsSection'
import { searchManifest } from '../searchManifest'

const row = (provider: string, supported: boolean, note: string | null = null) => ({ provider, pane: false, supported, note })
const PRESETS = { 'p-grok': 'grok', 'p-claude': 'claude', 'p-aider': null }
/** Today: nothing supported. */
const TODAY = { providers: [row('grok', false), row('agy', false), row('claude', false), row('codex', false)], presets: PRESETS }
/** After S8b: grok supported. */
const LATER = { providers: [row('grok', true), row('agy', false), row('claude', false), row('codex', false)], presets: PRESETS }

const sw = (label: string): HTMLButtonElement =>
  screen.getByRole('switch', { name: `${PANE_SWITCH_LABEL} for ${label}` }) as HTMLButtonElement

beforeEach(() => {
  h.answers = { 'pane/support': LATER }
  h.getErrors = {}
  h.postAnswer = null
  h.postError = null
  h.gets = []
  h.posts = []
  h.listens = []
  h.holds = {}
  resetAgentPaneForTests()
})
afterEach(() => {
  cleanup()
  useConnectHostStore.setState({ activeHost: 'local' } as never)
})

/** Two servers, as the server switcher would point the window at them. */
const HOST_B = { id: 'host-b', label: 'Server B', hostname: 'b.example.test', port: 443, token: 'tok-b' }
const toHostB = (): void => act(() => useConnectHostStore.setState({ activeHost: { ...HOST_B } } as never))

describe('the preset row switch', () => {
  it('words from the brand table', () => {
    expect(PANE_SWITCH_LABEL).toBe(`Use the ${PRODUCT_NAME} agent pane`)
    expect(paneUnavailableLine('claude')).toBe(`The ${PRODUCT_NAME} agent pane isn't available for claude yet.`)
  })

  it('hidden while no provider is supported, as in S8a', async () => {
    h.answers = { 'pane/support': TODAY }
    const { container } = render(
      <>
        <AgentPaneField presetId="p-grok" label="Grok" />
        <AgentPaneReadError />
      </>,
    )
    await waitFor(() => expect(h.gets.length).toBe(1))
    await Promise.resolve()
    expect(container.innerHTML).toBe('')
    expect(paneRowsShown(readPaneSupport(TODAY))).toBe(false)
    expect(paneRowsShown(readPaneSupport(LATER))).toBe(true)
  })

  it('one read and one listener for every row', async () => {
    render(
      <>
        <AgentPaneField presetId="p-grok" label="Grok" />
        <AgentPaneField presetId="p-claude" label="Claude" />
        <AgentPaneField presetId="p-aider" label="Aider" />
      </>,
    )
    await waitFor(() => expect(sw('Grok')).toBeTruthy())
    expect(h.gets.map((g) => g.route)).toEqual(['pane/support'])
    expect(h.listens).toEqual(['sync:settings'])
  })

  it('an unsupported provider: off, disabled, and the plain sentence', async () => {
    render(<AgentPaneField presetId="p-claude" label="Claude" />)
    await waitFor(() => expect(sw('Claude')).toBeTruthy())
    expect(sw('Claude').getAttribute('aria-checked')).toBe('false')
    expect(sw('Claude').disabled).toBe(true)
    expect(screen.getByTestId('agent-pane-unsupported-p-claude').textContent).toBe(
      `Not supported yet. The ${PRODUCT_NAME} agent pane isn't available for claude yet.`,
    )
    expect(screen.getByTestId('agent-pane-p-claude').textContent).toContain('Beta')
    fireEvent.click(sw('Claude'))
    expect(h.posts).toEqual([])
  })

  it('a preset that starts none of the pane providers shows nothing', async () => {
    const { container } = render(<AgentPaneField presetId="p-aider" label="Aider" />)
    await waitFor(() => expect(h.gets.length).toBe(1))
    await Promise.resolve()
    expect(container.innerHTML).toBe('')
  })

  it('a supported provider posts {provider, pane} and shows what the daemon answers', async () => {
    h.postAnswer = { provider: 'grok', pane: true, supported: true, note: null, changed: true }
    render(<AgentPaneField presetId="p-grok" label="Grok" />)
    await waitFor(() => expect(sw('Grok').disabled).toBe(false))
    fireEvent.click(sw('Grok'))
    await waitFor(() => expect(sw('Grok').getAttribute('aria-checked')).toBe('true'))
    expect(h.posts).toEqual([{ route: 'pane/provider', body: { provider: 'grok', pane: 'on' } }])
  })

  it('a refusal keeps the old value and says why', async () => {
    h.postError = new DaemonHttpError('only the owner or an Admin', 403, 'pane_needs_owner_or_admin')
    render(<AgentPaneField presetId="p-grok" label="Grok" />)
    await waitFor(() => expect(sw('Grok').disabled).toBe(false))
    fireEvent.click(sw('Grok'))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('only the owner or an Admin'))
    expect(sw('Grok').getAttribute('aria-checked')).toBe('false')
  })

  it('a refusal shows under the switch that was flipped, never under another preset’s', async () => {
    h.answers = {
      'pane/support': { providers: [row('grok', true), row('agy', true)], presets: { 'p-grok': 'grok', 'p-agy': 'agy' } },
    }
    h.postAnswer = { provider: 'grok', pane: true, supported: true, note: null, changed: true }
    render(
      <>
        <AgentPaneField presetId="p-grok" label="Grok" />
        <AgentPaneField presetId="p-agy" label="Antigravity" />
      </>,
    )
    await waitFor(() => expect(sw('Grok').disabled).toBe(false))
    fireEvent.click(sw('Grok'))
    await waitFor(() => expect(sw('Grok').getAttribute('aria-checked')).toBe('true'))
    h.postError = new DaemonHttpError('only the owner or an Admin', 403, 'pane_needs_owner_or_admin')
    fireEvent.click(sw('Antigravity'))
    await waitFor(() => expect(screen.getByTestId('agent-pane-p-agy').querySelector('[role="alert"]')?.textContent).toBe('only the owner or an Admin'))
    expect(screen.getByTestId('agent-pane-p-grok').querySelector('[role="alert"]')).toBeNull()
  })

  it('a failed read shows a line; a server from before the switch shows nothing', async () => {
    h.getErrors = { 'pane/support': new DaemonHttpError('daemon busy', 503, null) }
    render(<AgentPaneReadError />)
    await waitFor(() => expect(screen.getByTestId('agent-pane-read-error').textContent).toBe(paneReadFailedLine('daemon busy')))
    cleanup()
    resetAgentPaneForTests()
    h.gets = []
    h.getErrors = { 'pane/support': new DaemonHttpError('route not found', 404, null) }
    const { container } = render(<AgentPaneReadError />)
    await waitFor(() => expect(h.gets.length).toBe(1))
    await Promise.resolve()
    expect(container.innerHTML).toBe('')
  })

  it('reads the answer strictly', () => {
    expect(readPaneSupport(LATER).presets['p-aider']).toBeNull()
    expect(presetPaneRow(readPaneSupport(LATER), 'p-grok')?.provider).toBe('grok')
    expect(presetPaneRow(null, 'p-grok')).toBeNull()
    expect(() => readPaneSupport({ providers: [] })).toThrow()
    expect(() => readPaneSupport({ providers: [{ provider: 'grok', pane: 'no', supported: false, note: null }], presets: {} })).toThrow()
    expect(() => readPaneSupport({ providers: [], presets: { p: 3 } })).toThrow()
    expect(() => readPaneSupport(null)).toThrow()
  })

  it('search: its entry is the presets card, and opening it finds the row', async () => {
    const e = AGENT_PANE_MANIFEST.find((x) => x.id === 'agents.agent-pane')
    expect(e?.label).toBe(PANE_SWITCH_LABEL)
    expect(e?.group).toBe(PRESETS_GROUP)
    expect(PRESETS_GROUP).toBe('Launch presets')
    expect(e?.beta).toBe(true)
    expect(searchManifest(AGENT_PANE_MANIFEST, 'agent pane').map((x) => x.id).sort()).toEqual(['agents.agent-pane', 'projects.agent-pane'])
    expect(AGENTS_MANIFEST.some((x) => x.id === 'agents.agent-pane')).toBe(false)
    expect(PROJECTS_MANIFEST.some((x) => x.id === 'projects.agent-pane')).toBe(false)
    render(<AgentPaneField presetId="p-grok" label="Grok" />)
    await waitFor(() => expect(document.querySelector('[data-settings-id="agents.agent-pane"]')).not.toBeNull())
  })
})

describe('a server switch (the window moves to another server)', () => {
  /** Server B: grok's switch is on there. */
  const B_SUPPORT = { ...LATER, providers: LATER.providers.map((p) => (p.provider === 'grok' ? { ...p, pane: true } : p)) }

  it('after a read: the old server’s switches go, and the new server’s are read', async () => {
    render(<AgentPaneField presetId="p-grok" label="Grok" />)
    await waitFor(() => expect(sw('Grok').getAttribute('aria-checked')).toBe('false'))
    const open = hold('pane/support')
    h.answers = { 'pane/support': B_SUPPORT }
    toHostB()
    // Until server B answers, nothing of server A's shows.
    expect(screen.queryByRole('switch')).toBeNull()
    expect(paneGets('pane/support').length).toBe(2)
    await act(async () => open())
    await waitFor(() => expect(sw('Grok').getAttribute('aria-checked')).toBe('true'))
  })

  it('a listener that failed to start still lets a server switch read the new server', async () => {
    vi.mocked(listen).mockRejectedValueOnce(new Error('no event bridge'))
    render(<AgentPaneField presetId="p-grok" label="Grok" />)
    await waitFor(() => expect(sw('Grok').getAttribute('aria-checked')).toBe('false'))
    h.answers = { 'pane/support': B_SUPPORT }
    toHostB()
    await waitFor(() => expect(sw('Grok').getAttribute('aria-checked')).toBe('true'))
    expect(paneGets('pane/support').length).toBe(2)
  })

  it('a read in flight when the server switches never lands', async () => {
    const openA = hold('pane/support')
    render(<AgentPaneField presetId="p-grok" label="Grok" />)
    await waitFor(() => expect(paneGets('pane/support').length).toBe(1))
    h.answers = { 'pane/support': B_SUPPORT }
    toHostB()
    await waitFor(() => expect(paneGets('pane/support').length).toBe(2))
    await waitFor(() => expect(sw('Grok').getAttribute('aria-checked')).toBe('true'))
    // Server A's answer, late: never drawn over server B's.
    await act(async () => openA())
    await Promise.resolve()
    expect(sw('Grok').getAttribute('aria-checked')).toBe('true')
  })

  it('a failed read in flight when the server switches shows no line', async () => {
    h.getErrors = { 'pane/support': new Error('host switched (local → b) — result discarded') }
    const openA = hold('pane/support')
    render(<AgentPaneReadError />)
    await waitFor(() => expect(paneGets('pane/support').length).toBe(1))
    h.getErrors = {}
    h.answers = { 'pane/support': B_SUPPORT }
    toHostB()
    await waitFor(() => expect(paneGets('pane/support').length).toBe(2))
    await act(async () => openA())
    await Promise.resolve()
    expect(screen.queryByTestId('agent-pane-read-error')).toBeNull()
  })

  it('a flip in flight when the server switches never lands on the new server', async () => {
    h.postAnswer = { provider: 'grok', pane: true, supported: true, note: null, changed: true }
    render(<AgentPaneField presetId="p-grok" label="Grok" />)
    await waitFor(() => expect(sw('Grok').disabled).toBe(false))
    const openPost = hold('pane/provider')
    fireEvent.click(sw('Grok'))
    await waitFor(() => expect(h.posts.length).toBe(1))
    // Server B: grok off there.
    h.answers = { 'pane/support': LATER }
    toHostB()
    await waitFor(() => expect(paneGets('pane/support').length).toBe(2))
    await waitFor(() => expect(sw('Grok').disabled).toBe(false))
    await act(async () => openPost())
    await Promise.resolve()
    // Server A's "on" never patches server B's row, and B's switch is free.
    expect(sw('Grok').getAttribute('aria-checked')).toBe('false')
    expect(sw('Grok').disabled).toBe(false)
  })
})

describe('the workspace row', () => {
  const WS = { workspace: 'alice-agent', override: null, effective: false, source: 'provider', provider: 'grok', provider_supported: true }

  it('hidden while no provider is supported', async () => {
    h.answers = { 'pane/support': TODAY, 'pane/workspace': WS }
    const { container } = render(<WorkspacePaneField projectId="ws-1" />)
    await waitFor(() => expect(h.gets.length).toBe(1))
    await Promise.resolve()
    expect(container.innerHTML).toBe('')
    expect(h.gets.map((g) => g.route)).toEqual(['pane/support'])
  })

  it('shows what applies and why, and writes through pane/workspace', async () => {
    h.answers = { 'pane/support': LATER, 'pane/workspace': WS }
    h.postAnswer = { ...WS, override: false, source: 'workspace', changed: true }
    render(<WorkspacePaneField projectId="ws-1" />)
    await waitFor(() => expect(screen.getByText('Off: the grok setting on Providers / Models.')).toBeTruthy())
    expect(h.gets).toContainEqual({ route: 'pane/workspace', params: { workspace: 'ws-1' } })
    expect(document.querySelector('[data-settings-id="projects.agent-pane"]')).not.toBeNull()
    const trigger = screen.getByRole('button', { name: `${PANE_SWITCH_LABEL} in this workspace` })
    fireEvent.click(trigger)
    await waitFor(() => expect(document.querySelector('[data-k2-menu-row][data-value="off"]')).not.toBeNull())
    fireEvent.click(document.querySelector('[data-k2-menu-row][data-value="off"]') as HTMLElement)
    await waitFor(() => expect(h.posts).toEqual([{ route: 'pane/workspace', body: { workspace: 'ws-1', pane: 'off' } }]))
    expect(h.posts.some((p) => p.route === 'workspace/set')).toBe(false)
  })

  it('re-reads when the server says its projects changed, on any server', async () => {
    h.answers = { 'pane/support': LATER, 'pane/workspace': WS }
    const before = h.projectsChanged.length
    render(<WorkspacePaneField projectId="ws-1" />)
    await waitFor(() => expect(screen.getByText('Off: the grok setting on Providers / Models.')).toBeTruthy())
    expect(paneGets('pane/workspace').length).toBe(1)
    h.answers = { 'pane/support': LATER, 'pane/workspace': { ...WS, override: true, effective: true, source: 'workspace' } }
    await waitFor(() => expect(h.projectsChanged.length).toBeGreaterThan(before))
    act(() => h.projectsChanged.slice(before).forEach((fn) => fn({})))
    await waitFor(() => expect(screen.getByText('On: this workspace says so.')).toBeTruthy())
    expect(paneGets('pane/workspace').length).toBe(2)
  })

  it('a failed read shows a line', async () => {
    h.answers = { 'pane/support': LATER }
    h.getErrors = { 'pane/workspace': new DaemonHttpError("'bob' is not a local connection", 403, 'not_connected') }
    render(<WorkspacePaneField projectId="ws-1" />)
    await waitFor(() =>
      expect(screen.getByTestId('workspace-pane-read-error').textContent).toBe(paneReadFailedLine("'bob' is not a local connection")),
    )
  })

  describe('a new workspace or server', () => {
    const OFF_LINE = 'Off: the grok setting on Providers / Models.'
    const ON_LINE = 'On: this workspace says so.'
    const ON = { ...WS, override: true, effective: true, source: 'workspace' }
    /** ws-1 follows the provider (off); ws-2 says on. */
    const byWorkspace = (p: unknown): unknown => ((p as { workspace: string }).workspace === 'ws-2' ? { ...ON, workspace: 'ws-2' } : WS)
    const dropdown = (): HTMLElement => screen.getByRole('button', { name: `${PANE_SWITCH_LABEL} in this workspace` })

    it('a read in flight for the old workspace never lands on the new one', async () => {
      h.answers = { 'pane/support': LATER, 'pane/workspace': byWorkspace }
      const open1 = hold('pane/workspace')
      const { rerender } = render(<WorkspacePaneField projectId="ws-1" />)
      await waitFor(() => expect(paneGets('pane/workspace').length).toBe(1))
      rerender(<WorkspacePaneField projectId="ws-2" />)
      await waitFor(() => expect(screen.getByText(ON_LINE)).toBeTruthy())
      await act(async () => open1())
      await Promise.resolve()
      expect(screen.queryByText(OFF_LINE)).toBeNull()
      expect(screen.getByText(ON_LINE)).toBeTruthy()
    })

    it('the old workspace’s row goes while the new one is read', async () => {
      h.answers = { 'pane/support': LATER, 'pane/workspace': byWorkspace }
      const { rerender } = render(<WorkspacePaneField projectId="ws-1" />)
      await waitFor(() => expect(screen.getByText(OFF_LINE)).toBeTruthy())
      const open2 = hold('pane/workspace')
      rerender(<WorkspacePaneField projectId="ws-2" />)
      expect(screen.queryByText(OFF_LINE)).toBeNull()
      await act(async () => open2())
      await waitFor(() => expect(screen.getByText(ON_LINE)).toBeTruthy())
    })

    it('a server switch: the old server’s row goes, and the new server is read', async () => {
      h.answers = { 'pane/support': LATER, 'pane/workspace': WS }
      render(<WorkspacePaneField projectId="ws-1" />)
      await waitFor(() => expect(screen.getByText(OFF_LINE)).toBeTruthy())
      // Server B says on for ws-1.
      h.answers = { 'pane/support': LATER, 'pane/workspace': ON }
      const openB = hold('pane/workspace')
      toHostB()
      await waitFor(() => expect(paneGets('pane/workspace').length).toBe(2))
      expect(screen.queryByText(OFF_LINE)).toBeNull()
      await act(async () => openB())
      await waitFor(() => expect(screen.getByText(ON_LINE)).toBeTruthy())
    })

    it('a read in flight when the server switches never lands', async () => {
      h.answers = { 'pane/support': LATER, 'pane/workspace': WS }
      const openA = hold('pane/workspace')
      render(<WorkspacePaneField projectId="ws-1" />)
      await waitFor(() => expect(paneGets('pane/workspace').length).toBe(1))
      h.answers = { 'pane/support': LATER, 'pane/workspace': ON }
      toHostB()
      await waitFor(() => expect(screen.getByText(ON_LINE)).toBeTruthy())
      await act(async () => openA())
      await Promise.resolve()
      expect(screen.queryByText(OFF_LINE)).toBeNull()
      expect(screen.getByText(ON_LINE)).toBeTruthy()
    })

    it('a choice in flight for the old workspace never lands on the new one', async () => {
      h.answers = { 'pane/support': LATER, 'pane/workspace': byWorkspace }
      h.postAnswer = { ...WS, override: false, source: 'workspace', changed: true }
      const { rerender } = render(<WorkspacePaneField projectId="ws-1" />)
      await waitFor(() => expect(screen.getByText(OFF_LINE)).toBeTruthy())
      const openPost = hold('pane/workspace')
      fireEvent.click(dropdown())
      await waitFor(() => expect(document.querySelector('[data-k2-menu-row][data-value="off"]')).not.toBeNull())
      fireEvent.click(document.querySelector('[data-k2-menu-row][data-value="off"]') as HTMLElement)
      await waitFor(() => expect(h.posts).toEqual([{ route: 'pane/workspace', body: { workspace: 'ws-1', pane: 'off' } }]))
      rerender(<WorkspacePaneField projectId="ws-2" />)
      await waitFor(() => expect(screen.getByText(ON_LINE)).toBeTruthy())
      await act(async () => openPost())
      await Promise.resolve()
      // ws-1's answer ("Off: this workspace says so.") never shows on ws-2.
      expect(screen.getByText(ON_LINE)).toBeTruthy()
      expect(screen.queryByText('Off: this workspace says so.')).toBeNull()
    })
  })

  it('the line for each source', () => {
    expect(workspacePaneLine(readWorkspacePane({ ...WS, override: true, effective: true, source: 'workspace' }))).toBe('On: this workspace says so.')
    expect(workspacePaneLine(readWorkspacePane(WS))).toBe('Off: the grok setting on Providers / Models.')
    expect(workspacePaneLine(readWorkspacePane({ ...WS, source: 'unsupported', provider: null, provider_supported: false }))).toBe(
      `Off: ${paneUnavailableLine("this workspace's agent")}`,
    )
    expect(() => readWorkspacePane({ ...WS, source: 'other' })).toThrow()
    expect(() => readWorkspacePane({ ...WS, override: 'on' })).toThrow()
  })
})
