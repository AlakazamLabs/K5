// @vitest-environment jsdom
// The "Admin Agent" row on an agent's Permissions (prd-k5-admin-agent-v3 §6.2):
//   - drawn only while the server's /boot-status lists admin-agents-v1;
//   - carries K5 Onboarding's tour anchor (data-tour="agent-panel-admin-agent");
//   - its state is whether GET admin-agent/list names this workspace;
//   - the Owner flips it with POST admin-agent/switch {workspace, mode};
//   - an Admin sees it read-only; a Member never sees it;
//   - the daemon's "needs this computer's own check" raises the app's confirm
//     sheet (a password where there's no Touch ID), then the same post goes
//     again with its token; Cancel changes nothing;
//   - it says who vouches for which agent is calling on this computer, the
//     fence as a setting of its own where the server suggests it, and a chat
//     that needs a refresh first. It never asks for a fence.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/daemon-reconnect', () => ({ onDaemonConnected: vi.fn() }))
const cli = vi.hoisted(() => ({
  listed: [] as string[],
  posts: [] as { route: string; body: unknown }[],
  needCheck: false,
  confirmed: 'tok-1' as string | null,
  asks: [] as unknown[],
  /** The daemon's "no way to confirm it's you here" answer to the setup step. */
  noProof: false,
  about: {} as Record<string, unknown>,
  /** The switch's own answer leaves out what only the list says. */
  bare: false,
  /** While a post waits: what happens first. */
  meanwhile: null as (() => void | Promise<void>) | null,
  /** The list's `choices` (0.47.7); null: a server that names none. */
  choices: null as { workspace: string; suggested: boolean }[] | null,
}))
vi.mock('@/lib/daemon-cli', async () => {
  const { DaemonHttpError } = await import('@/lib/daemon-http-error')
  return {
    daemonCliGet: vi.fn(async (_s: unknown, route: string, params?: Record<string, unknown>) => {
      // The picker's read: every agent an Owner can choose.
      if (route === 'admin-agent/list' && params === undefined) {
        const named = cli.choices?.map((c) => ({ ...c, name: c.workspace, handle: c.workspace, on: false }))
        return { ok: true, on: false, agents: [], ...(named ? { choices: named } : {}) }
      }
      if (route !== 'admin-agent/list' || params?.workspace !== 'ws-ada') throw new Error(`unexpected GET ${route}`)
      return { ok: true, on: true, agents: cli.listed.map((workspace) => ({ workspace, direct: [] })), ...cli.about }
    }),
    daemonCliPost: vi.fn(async (_s: unknown, route: string, body: Record<string, unknown>) => {
      cli.posts.push({ route, body })
      if (cli.noProof) {
        const answer = { ok: false, error: { code: 'vault_presence_required', hint: 'no way to yet: make your own sign-in' }, confirm: null }
        throw new DaemonHttpError(answer.error.hint, 409, 'vault_presence_required', answer.error, answer)
      }
      if (cli.needCheck && !body.confirmToken) {
        const answer = { ok: false, error: { code: 'vault_presence_required', hint: 'check' }, confirm: { action: 'admin-agent', secretId: `${body.workspace}:on` } }
        throw new DaemonHttpError('check', 409, 'vault_presence_required', answer.error, answer)
      }
      if (cli.meanwhile) await cli.meanwhile()
      if (route === 'admin-agent/questions') return { ok: true, on: body.mode === 'on' }
      return { ok: true, ...(body.mode === 'on' && !cli.bare ? cli.about : {}) }
    }),
    presenceConfirm: vi.fn(async (_s: unknown, ask: unknown) => {
      cli.asks.push(ask)
      return cli.confirmed
    }),
    isHostSwitchedError: () => false,
  }
})
const role = vi.hoisted(() => ({ current: 'owner' as string | null, on: {} as Record<string, string> }))
vi.mock('@/components/Presence/PresenceKickButton', () => ({ fetchViewerRole: vi.fn(async (scope?: { hostKey?: string }) => role.on[scope?.hostKey ?? ''] ?? role.current) }))
// What each server's /boot-status lists now; a scope here reads `known`,
// what the app was told last (as the real one does).
const boot = vi.hoisted(() => ({ lists: {} as Record<string, string[]>, known: {} as Record<string, string[]>, reads: [] as string[] }))
vi.mock('@/lib/host-ops', () => ({
  hostBootStatus: vi.fn(async ({ base }: { base: string }) => {
    boot.reads.push(base)
    return { ready: true, version: '0.47.7', features: boot.lists[base] ?? [] }
  }),
}))
vi.mock('@/kessel/server-scope', () => ({
  knownServerVersion: () => null,
  // Stores that follow the window's server read it; there is no daemon here.
  primaryScope: () => ({ id: 'primary', creds: async () => Promise.reject(new Error('no daemon in tests')), httpBase: async () => Promise.reject(new Error('no daemon in tests')) }),
  noteServerVersion: (key: string, _v: string | null, features: string[]) => {
    boot.known[key] = features
  },
}))

import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from '@testing-library/react'
import { fetchViewerRole } from '@/components/Presence/PresenceKickButton'
import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { useServerFeatures } from '@/lib/reread-features'
import { useConnectHostStore } from '@/stores/connect-host'
import {
  ADMIN_AGENTS_FEATURE,
  ADMIN_AGENT_CALLER_TRUSTED,
  ADMIN_AGENT_DRAWER_LABEL,
  ADMIN_AGENT_FENCE_NEXT,
  ADMIN_AGENT_HINT,
  ADMIN_AGENT_LABEL,
  ADMIN_AGENT_LOCKED_LINE,
  ADMIN_AGENT_SETUP_FEATURE,
  ADMIN_AGENT_TOUR,
  AdminAgentGroup,
  AgentAdminAgentToggle,
  adminAgentRights,
  adminAgentRowShown,
} from './AgentAdminAgentToggle'
import { ADMIN_AGENT_QUESTIONS_FEATURE, QUESTIONS_FIRST, QUESTIONS_LABEL } from './AdminAgentQuestionsRow'
import { parseFirstRunDoc, resetFirstRunForTests, useFirstRunStore } from '@/stores/first-run'
import { CLI_NAME, PRODUCT_NAME } from '@/lib/brand'
import type { ServerScope } from '@/kessel/server-scope'
import type { ProjectWithWorkspaces } from '@/stores/projects'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const project = { id: 'ws-ada', name: 'Ada', path: '/ws/ada', handle: 'ada' } as unknown as ProjectWithWorkspaces

function scopeWith(features: string[]): ServerScope {
  return { hostKey: 'local', creds: async () => ({ token: '' }), httpBase: async () => 'local', serverSupports: (f: string) => features.includes(f) } as unknown as ServerScope
}

function mount(features: string[] = [ADMIN_AGENTS_FEATURE]): void {
  render(<AgentAdminAgentToggle project={project} scope={scopeWith(features)} />)
}

afterEach(() => {
  cleanup()
  cli.listed = []
  cli.posts = []
  cli.needCheck = false
  cli.confirmed = 'tok-1'
  cli.asks = []
  cli.noProof = false
  cli.about = {}
  cli.choices = null
  cli.bare = false
  cli.meanwhile = null
  boot.reads = []
  role.current = 'owner'
  resetFirstRunForTests()
  useFirstRunStore.setState({ entries: {} })
})

describe('the second switch on an agent\u2019s own row', () => {
  const second = (): HTMLButtonElement => screen.getByRole('switch', { name: `Ada: ${QUESTIONS_LABEL}` }) as HTMLButtonElement

  // Bite: leave `answersQuestions` alone when the first goes off.
  it('goes off with the first switch', async () => {
    cli.listed = ['ws-ada']
    cli.about = { answersQuestions: true }
    mount()
    await screen.findByTestId('admin-agent-questions')
    expect(second().getAttribute('aria-checked')).toBe('true')
    await act(async () => {
      fireEvent.click(screen.getByTestId('admin-agent-toggle'))
    })
    await waitFor(() => expect(second().getAttribute('aria-checked')).toBe('false'))
    expect(second().disabled).toBe(true)
    expect(screen.getByTestId('admin-agent-questions-first').textContent).toBe(QUESTIONS_FIRST)
  })

  // Bite: take the switch's answer for all there is to know.
  it('stays when the first one is turned on and that answer doesn’t name it', async () => {
    cli.about = { answersQuestions: false }
    cli.bare = true
    mount()
    await screen.findByTestId('admin-agent-questions')
    await waitFor(() => expect((screen.getByTestId('admin-agent-toggle') as HTMLButtonElement).disabled).toBe(false))
    await act(async () => {
      fireEvent.click(screen.getByTestId('admin-agent-toggle'))
    })
    await waitFor(() => expect(screen.getByTestId('admin-agent-toggle').getAttribute('aria-checked')).toBe('true'))
    expect([second().getAttribute('aria-checked'), second().disabled]).toEqual(['false', false])
  })

  // Bite: take its answer although the first one went off.
  it('turned on while the first one goes off: it ends up off', async () => {
    cli.listed = ['ws-ada']
    cli.about = { answersQuestions: false }
    mount()
    await screen.findByTestId('admin-agent-questions')
    await waitFor(() => expect(second().disabled).toBe(false))
    let go: () => void = () => undefined
    const held = new Promise<void>((done) => (go = done))
    cli.meanwhile = () => held
    await act(async () => {
      fireEvent.click(second())
    })
    cli.meanwhile = null
    await act(async () => {
      fireEvent.click(screen.getByTestId('admin-agent-toggle'))
    })
    await waitFor(() => expect(screen.getByTestId('admin-agent-toggle').getAttribute('aria-checked')).toBe('false'))
    await act(async () => go())
    // On again, it is what the server's switch-off left it.
    cli.bare = true
    await act(async () => {
      fireEvent.click(screen.getByTestId('admin-agent-toggle'))
    })
    await waitFor(() => expect(screen.getByTestId('admin-agent-toggle').getAttribute('aria-checked')).toBe('true'))
    expect(second().getAttribute('aria-checked')).toBe('false')
  })

  it('its error goes with the first one', async () => {
    cli.listed = ['ws-ada']
    cli.about = { answersQuestions: false }
    mount()
    await screen.findByTestId('admin-agent-questions')
    await waitFor(() => expect(second().disabled).toBe(false))
    cli.meanwhile = () => Promise.reject(new Error('not now'))
    await act(async () => {
      fireEvent.click(second())
    })
    expect(screen.getByTestId('admin-agent-questions-error').textContent).toContain('not now')
    cli.meanwhile = null
    await act(async () => {
      fireEvent.click(screen.getByTestId('admin-agent-toggle'))
    })
    expect(screen.queryByTestId('admin-agent-questions-error')).toBeNull()
  })

  // Bite: say nothing after a turn-off.
  it('turned off, the rest of the window hears of it, and nothing is read again', async () => {
    const heard = renderHook(() => useServerFeatures())
    cli.listed = ['ws-ada']
    cli.about = { answersQuestions: true }
    mount()
    await screen.findByTestId('admin-agent-questions')
    const before = heard.result.current
    await act(async () => {
      fireEvent.click(second())
    })
    await waitFor(() => expect(heard.result.current).toBe(before + 1))
    expect(boot.reads).toEqual([])
  })

  it('is not drawn where the server does not say it', async () => {
    cli.listed = ['ws-ada']
    mount()
    await screen.findByTestId('admin-agent-toggle')
    expect(screen.queryByTestId('admin-agent-questions')).toBeNull()
  })
})

describe('the admin-agent row (per agent)', () => {
  it('is not drawn while the server does not list admin-agents-v1', () => {
    mount([])
    expect(screen.queryByRole('switch', { name: ADMIN_AGENT_LABEL })).toBeNull()
    expect(document.querySelector(`[data-tour="${ADMIN_AGENT_TOUR}"]`)).toBeNull()
  })

  it('is drawn with the tour anchor, the label "Admin Agent" in every brand, and its hint while listed', async () => {
    cli.listed = ['ws-ada']
    mount()
    const sw = await screen.findByRole('switch', { name: ADMIN_AGENT_LABEL })
    expect(ADMIN_AGENT_LABEL).toBe('Admin Agent')
    expect(ADMIN_AGENT_TOUR).toBe('agent-panel-admin-agent')
    const row = document.querySelector(`[data-tour="${ADMIN_AGENT_TOUR}"]`)
    expect(row).not.toBeNull()
    expect(row?.contains(sw)).toBe(true)
    expect(screen.getByText(ADMIN_AGENT_HINT)).toBeTruthy()
    await waitFor(() => expect(sw.getAttribute('aria-checked')).toBe('true'))
  })

  it('the Owner turns it on with admin-agent/switch', async () => {
    mount()
    const sw = await screen.findByRole('switch', { name: ADMIN_AGENT_LABEL })
    await waitFor(() => expect((sw as HTMLButtonElement).disabled).toBe(false))
    expect(sw.getAttribute('aria-checked')).toBe('false')
    fireEvent.click(sw)
    await waitFor(() => expect(sw.getAttribute('aria-checked')).toBe('true'))
    expect(cli.posts).toEqual([{ route: 'admin-agent/switch', body: { workspace: 'ws-ada', mode: 'on' } }])
  })

  it("takes this computer's own check when the daemon asks for it, then posts once more with the token", async () => {
    cli.needCheck = true
    mount()
    const sw = await screen.findByRole('switch', { name: ADMIN_AGENT_LABEL })
    await waitFor(() => expect((sw as HTMLButtonElement).disabled).toBe(false))
    fireEvent.click(sw)
    await waitFor(() => expect(sw.getAttribute('aria-checked')).toBe('true'))
    expect(cli.asks).toEqual([{ action: 'admin-agent', secretId: 'ws-ada:on' }])
    expect(cli.posts.map((p) => p.body)).toEqual([
      { workspace: 'ws-ada', mode: 'on' },
      { workspace: 'ws-ada', mode: 'on', confirmToken: 'tok-1' },
    ])
  })

  it('cancelling the confirm sheet leaves the switch as it was, with no error', async () => {
    cli.needCheck = true
    cli.confirmed = null
    mount()
    const sw = await screen.findByRole('switch', { name: ADMIN_AGENT_LABEL })
    await waitFor(() => expect((sw as HTMLButtonElement).disabled).toBe(false))
    fireEvent.click(sw)
    await waitFor(() => expect(cli.asks).toHaveLength(1))
    await waitFor(() => expect((sw as HTMLButtonElement).disabled).toBe(false))
    expect(sw.getAttribute('aria-checked')).toBe('false')
    expect(screen.queryByTestId('admin-agent-error')).toBeNull()
    expect(cli.posts).toHaveLength(1)
  })

  it('an Admin sees it read-only; a Member never sees it', async () => {
    role.current = 'admin'
    cli.listed = ['ws-ada']
    mount()
    const sw = await screen.findByRole('switch', { name: ADMIN_AGENT_LABEL })
    await waitFor(() => expect(sw.getAttribute('aria-checked')).toBe('true'))
    expect((sw as HTMLButtonElement).disabled).toBe(true)
    fireEvent.click(sw)
    expect(cli.posts).toEqual([])
    cleanup()
    // A Member's app never asks the list (it would be refused) and draws nothing.
    role.current = 'member'
    vi.mocked(daemonCliGet).mockClear()
    mount()
    await waitFor(() => expect(vi.mocked(fetchViewerRole)).toHaveBeenCalled())
    await act(async () => {})
    expect(screen.queryByRole('switch', { name: ADMIN_AGENT_LABEL })).toBeNull()
    expect(vi.mocked(daemonCliGet)).not.toHaveBeenCalled()
    expect(adminAgentRights('member')).toEqual({ show: false, canFlip: false })
    expect(adminAgentRights('admin')).toEqual({ show: true, canFlip: false })
    expect(adminAgentRights('owner')).toEqual({ show: true, canFlip: true })
  })
})

describe('what the switch says about this computer', () => {
  const MAC_OR_WINDOWS = { knowsCaller: false, fenceSuggested: false, refreshNeeded: false }
  const LINUX = { knowsCaller: true, fenceSuggested: true, refreshNeeded: false }
  /** A Linux server that can fence, its agents placed by the daemon. */
  const LINUX_NO_HELPER = { ...LINUX, knowsCaller: false }
  const row = (): string => screen.getByTestId('admin-agent-row').textContent ?? ''

  it('the sentence, word for word', () => {
    expect(ADMIN_AGENT_CALLER_TRUSTED).toBe(
      `On this computer, ${PRODUCT_NAME}'s rules guide this agent like trusted staff; the computer itself can't check which agent is calling.`,
    )
  })

  it('on a Mac or a Windows PC: trusted staff, and no word about a fence', async () => {
    cli.about = MAC_OR_WINDOWS
    mount()
    await screen.findByText(ADMIN_AGENT_CALLER_TRUSTED)
    expect(row()).not.toMatch(/fence/i)
  })

  it('on a Linux server: it knows who is calling, so no line about that; the fence is a setting of its own', async () => {
    cli.about = LINUX
    mount()
    await screen.findByTestId('admin-agent-fence')
    expect(row()).not.toContain(ADMIN_AGENT_CALLER_TRUSTED)
    expect(screen.queryByTestId('admin-agent-caller')).toBeNull()
    expect(screen.getByTestId('admin-agent-fence').textContent).toBe(
      `Its folder fence is off. That's a separate setting, if you want it: ${CLI_NAME} agent isolation ada fence, in a terminal of your own.`,
    )
    expect(screen.getByTestId('admin-agent-fence').querySelector('code')?.textContent).toBe(`${CLI_NAME} agent isolation ada fence`)
    cleanup()
    cli.about = { ...LINUX, fenceSuggested: false }
    mount()
    const sw = await screen.findByRole('switch', { name: ADMIN_AGENT_LABEL })
    await waitFor(() => expect((sw as HTMLButtonElement).disabled).toBe(false))
    expect(screen.queryByTestId('admin-agent-fence')).toBeNull()
  })

  it('on a Linux server without the root helper: the Mac and Windows sentence, and the fence still suggested', async () => {
    cli.about = LINUX_NO_HELPER
    mount()
    await screen.findByText(ADMIN_AGENT_CALLER_TRUSTED)
    expect(screen.getByTestId('admin-agent-fence')).toBeTruthy()
  })

  it('an older server says nothing, so neither does the row', async () => {
    mount()
    const sw = await screen.findByRole('switch', { name: ADMIN_AGENT_LABEL })
    await waitFor(() => expect((sw as HTMLButtonElement).disabled).toBe(false))
    expect(screen.queryByTestId('admin-agent-caller')).toBeNull()
  })

  for (const [system, about] of [['a Mac or a Windows PC', MAC_OR_WINDOWS], ['a Linux server', LINUX]] as const) {
    it(`turns on with a password on ${system}, and never asks for a fence`, async () => {
      cli.about = about
      cli.needCheck = true
      mount()
      const sw = await screen.findByRole('switch', { name: ADMIN_AGENT_LABEL })
      await waitFor(() => expect((sw as HTMLButtonElement).disabled).toBe(false))
      fireEvent.click(sw)
      await waitFor(() => expect(sw.getAttribute('aria-checked')).toBe('true'))
      expect(cli.asks).toHaveLength(1)
      expect(cli.posts.map((p) => p.route)).toEqual(['admin-agent/switch', 'admin-agent/switch'])
      expect(screen.queryByTestId('admin-agent-error')).toBeNull()
    })
  }

  it('says at once that its chat needs a refresh, only while it is on', async () => {
    cli.about = { ...LINUX, refreshNeeded: true }
    mount()
    const sw = await screen.findByRole('switch', { name: ADMIN_AGENT_LABEL })
    await waitFor(() => expect((sw as HTMLButtonElement).disabled).toBe(false))
    expect(screen.queryByTestId('admin-agent-refresh')).toBeNull()
    fireEvent.click(sw)
    const line = await screen.findByTestId('admin-agent-refresh')
    expect(line.textContent).toBe('Refresh its chat first: it started before this server could tell its agents apart, so its admin commands wait for that.')
    fireEvent.click(sw)
    await waitFor(() => expect(screen.queryByTestId('admin-agent-refresh')).toBeNull())
  })

  it('in the drawer: the sentence for an Owner, tied to the switch; an Admin gets only who can change it', async () => {
    cli.about = MAC_OR_WINDOWS
    render(<AgentAdminAgentToggle project={project} scope={scopeWith([ADMIN_AGENTS_FEATURE])} compact />)
    const line = await screen.findByTestId('admin-agent-caller')
    expect(line.textContent).toBe(ADMIN_AGENT_CALLER_TRUSTED)
    expect(screen.getByRole('switch').getAttribute('aria-describedby')).toBe(line.id)
    cleanup()
    role.current = 'admin'
    render(<AgentAdminAgentToggle project={project} scope={scopeWith([ADMIN_AGENTS_FEATURE])} compact />)
    await screen.findByTestId('admin-agent-locked')
    expect(screen.queryByTestId('admin-agent-caller')).toBeNull()
  })
})

describe('the admin-agent row in the Agent drawer (compact)', () => {
  function mountCompact(rows = 1): void {
    render(
      <>
        {Array.from({ length: rows }, (_, i) => (
          <AgentAdminAgentToggle key={i} project={project} scope={scopeWith([ADMIN_AGENTS_FEATURE])} compact />
        ))}
      </>,
    )
  }
  const locked = (): HTMLElement | null => screen.queryByTestId('admin-agent-locked')

  it('says what the switch does, on the label and to a screen reader, with the hint hidden', async () => {
    mountCompact()
    const sw = await screen.findByRole('switch', { name: 'Let this agent manage other agents’ permissions' })
    expect(ADMIN_AGENT_DRAWER_LABEL).toBe('Let this agent manage other agents’ permissions')
    expect(sw.getAttribute('aria-label')).toBe(ADMIN_AGENT_DRAWER_LABEL)
    expect(screen.getByText(ADMIN_AGENT_DRAWER_LABEL)).toBeTruthy()
    expect(screen.queryByText(ADMIN_AGENT_LABEL)).toBeNull()
    expect(screen.getByText(ADMIN_AGENT_HINT).className).toBe('hidden')
  })

  it('an Admin reads who can change it, tied to the switch by an id of its own per row', async () => {
    role.current = 'admin'
    mountCompact(2)
    const lines = await screen.findAllByTestId('admin-agent-locked')
    expect(lines.map((l) => l.textContent)).toEqual(['Only an Owner can change this.', 'Only an Owner can change this.'])
    const ids = lines.map((l) => l.id)
    expect(new Set(ids).size).toBe(2)
    const switches = screen.getAllByRole('switch') as HTMLButtonElement[]
    expect(switches.map((sw) => sw.getAttribute('aria-describedby'))).toEqual(ids)
    await waitFor(() => expect(switches.map((sw) => sw.title)).toEqual(Array(2).fill('Only an Owner turns this on or off')))
    expect(switches.every((sw) => sw.disabled)).toBe(true)
  })

  // Bite: draw the row, or ask the list, before the role is known.
  it('nothing shows and nothing is asked before the role is known; then an Owner gets no line', async () => {
    let answer: (r: 'owner') => void = () => undefined
    vi.mocked(fetchViewerRole).mockReturnValueOnce(new Promise((r) => { answer = r }))
    vi.mocked(daemonCliGet).mockClear()
    mountCompact()
    await act(async () => {})
    expect(screen.queryByRole('switch')).toBeNull()
    expect(vi.mocked(daemonCliGet)).not.toHaveBeenCalled()
    await act(async () => answer('owner'))
    const sw = (await screen.findByRole('switch')) as HTMLButtonElement
    await waitFor(() => expect(sw.disabled).toBe(false))
    expect([locked(), sw.getAttribute('aria-describedby')]).toEqual([null, null])
  })

  it('Settings keeps the label and its hint, and no line for an Admin', async () => {
    role.current = 'admin'
    mount()
    const sw = await screen.findByRole('switch', { name: 'Admin Agent' })
    await waitFor(() => expect(sw.title).toBe('Only an Owner turns this on or off'))
    expect(screen.getByText(ADMIN_AGENT_LABEL)).toBeTruthy()
    expect(screen.getByText(ADMIN_AGENT_HINT).className).not.toContain('hidden')
    expect([locked(), sw.getAttribute('aria-describedby')]).toEqual([null, null])
    expect(screen.queryByText(ADMIN_AGENT_DRAWER_LABEL)).toBeNull()
    expect(ADMIN_AGENT_LOCKED_LINE).toBe('Only an Owner can change this.')
  })
})

// 0.47.5: the server's Kessel while the server switch is off, on a server
// that takes Kessel's setup step: the row shows off, and an Owner turns it
// on with that step (a Kessel made without the sheet's line, because there
// was no way to confirm it's the Owner then).
describe('the setup row on the server\'s Kessel (server switch off)', () => {
  const SCOPE_ID = 'local'
  function seedKessel(id: string | null): void {
    const doc = parseFirstRunDoc({ enabled: true, rows: [], kesselSeat: { exists: id !== null, workspaceId: id, name: 'Kessel' } })
    useFirstRunStore.setState({ entries: { [SCOPE_ID]: { doc, error: null } } })
  }
  function mountSetup(features: string[] = [ADMIN_AGENT_SETUP_FEATURE]): void {
    const scope = { ...scopeWith(features), id: SCOPE_ID } as unknown as ServerScope
    render(<AgentAdminAgentToggle project={project} scope={scope} />)
  }

  it('on a server that names no choices (before 0.47.7) it is drawn only for the server\'s Kessel', async () => {
    expect(adminAgentRowShown(true, false, 'ws-ada', null)).toBe(true)
    expect(adminAgentRowShown(false, true, 'ws-ada', 'ws-ada')).toBe(true)
    expect(adminAgentRowShown(false, true, 'ws-ada', 'ws-other')).toBe(false)
    expect(adminAgentRowShown(false, true, 'ws-ada', null)).toBe(false)
    expect(adminAgentRowShown(false, false, 'ws-ada', 'ws-ada')).toBe(false)
    seedKessel('ws-other')
    mountSetup()
    await waitFor(() => expect(vi.mocked(daemonCliGet).mock.calls.some((c) => c[1] === 'admin-agent/list' && c[2] === undefined)).toBe(true))
    await act(async () => {})
    expect(screen.queryByTestId('admin-agent-setup-row')).toBeNull()
  })

  it('an Owner turns it on with the setup step, through the confirm when asked', async () => {
    seedKessel('ws-ada')
    cli.needCheck = true
    mountSetup()
    const sw = (await screen.findByTestId('admin-agent-setup-toggle')) as HTMLButtonElement
    expect(sw.getAttribute('aria-checked')).toBe('false')
    await waitFor(() => expect(sw.disabled).toBe(false))
    await act(async () => {
      fireEvent.click(sw)
    })
    expect(cli.posts.map((p) => p.route)).toEqual(['admin-agent/setup', 'admin-agent/setup'])
    expect(cli.posts[1].body).toEqual({ confirmToken: 'tok-1' })
    await waitFor(() => expect(sw.getAttribute('aria-checked')).toBe('true'))
  })

  it('shows what comes with it, dimmed, only where the server has the second switch', async () => {
    seedKessel('ws-ada')
    mountSetup()
    await screen.findByTestId('admin-agent-setup-toggle')
    expect(screen.queryByTestId('admin-agent-questions')).toBeNull()
    cleanup()
    mountSetup([ADMIN_AGENT_SETUP_FEATURE, ADMIN_AGENT_QUESTIONS_FEATURE])
    const second = (await screen.findByRole('switch', { name: `Ada: ${QUESTIONS_LABEL}` })) as HTMLButtonElement
    expect([second.getAttribute('aria-checked'), second.disabled]).toEqual(['false', true])
    expect(screen.getByTestId('admin-agent-questions-first').textContent).toBe(QUESTIONS_FIRST)
  })

  // Bite: leave `on`, `refresh` and `error` as they were on a switch.
  it('moving the window to another server starts the row over: off, no refresh line, no error', async () => {
    seedKessel('ws-ada')
    let host = 'local'
    const scope = { ...scopeWith([ADMIN_AGENT_SETUP_FEATURE]), id: SCOPE_ID, isPrimary: true, get connectionKey() { return host } } as unknown as ServerScope
    vi.mocked(daemonCliPost).mockImplementationOnce((async (_s: unknown, route: string, body: unknown) => {
      cli.posts.push({ route, body })
      return { ok: true, adminAgent: { refreshNeeded: true } }
    }) as never)
    render(<AgentAdminAgentToggle project={project} scope={scope} />)
    const sw = (await screen.findByTestId('admin-agent-setup-toggle')) as HTMLButtonElement
    await waitFor(() => expect(sw.disabled).toBe(false))
    await act(async () => {
      fireEvent.click(sw)
    })
    await waitFor(() => expect(screen.getByTestId('admin-agent-setup-toggle').getAttribute('aria-checked')).toBe('true'))
    expect(screen.getByTestId('admin-agent-refresh')).toBeTruthy()
    await act(async () => {
      host = 'other.example'
      useConnectHostStore.setState({ activeHost: { id: 'o', label: 'o', hostname: 'other.example', port: 1, secure: true, token: 't' } as never })
    })
    const again = (await screen.findByTestId('admin-agent-setup-toggle')) as HTMLButtonElement
    expect(again.getAttribute('aria-checked')).toBe('false')
    expect(screen.queryByTestId('admin-agent-refresh')).toBeNull()
    await act(async () => {
      useConnectHostStore.setState({ activeHost: 'local' })
    })
  })

  it('with still no way to confirm, it says so in the daemon\'s words and stays off', async () => {
    seedKessel('ws-ada')
    cli.noProof = true
    mountSetup()
    const sw = (await screen.findByTestId('admin-agent-setup-toggle')) as HTMLButtonElement
    await waitFor(() => expect(sw.disabled).toBe(false))
    await act(async () => {
      fireEvent.click(sw)
    })
    expect(cli.asks).toEqual([])
    expect(screen.getByTestId('admin-agent-error').textContent).toContain('make your own sign-in')
    expect(sw.getAttribute('aria-checked')).toBe('false')
  })
})

// 0.47.7: the row shows, off, for every agent the list names as a choice,
// before the first one is on; the same step as the picker's.
describe('every agent\'s row while the server switch is off (the list names choices)', () => {
  function scopeAt(): ServerScope {
    return { ...scopeWith([ADMIN_AGENT_SETUP_FEATURE]), id: 'local' } as unknown as ServerScope
  }
  beforeEach(() => {
    vi.mocked(daemonCliGet).mockClear()
    vi.mocked(daemonCliPost).mockClear()
    vi.mocked(fetchViewerRole).mockClear()
  })
  function mountOff(scope: ServerScope = scopeAt()): void {
    render(<AgentAdminAgentToggle project={project} scope={scope} />)
  }

  it('an Owner turns another agent on with the switch step and the server switch in it, through the confirm', async () => {
    cli.choices = [{ workspace: 'ws-kessel', suggested: true }, { workspace: 'ws-ada', suggested: false }]
    cli.needCheck = true
    const scope = scopeAt()
    mountOff(scope)
    const sw = (await screen.findByTestId('admin-agent-setup-toggle')) as HTMLButtonElement
    expect(sw.getAttribute('aria-checked')).toBe('false')
    await waitFor(() => expect(sw.disabled).toBe(false))
    await act(async () => {
      fireEvent.click(sw)
    })
    expect(cli.posts).toEqual([
      { route: 'admin-agent/switch', body: { workspace: 'ws-ada', mode: 'on', server: true } },
      { route: 'admin-agent/switch', body: { workspace: 'ws-ada', mode: 'on', server: true, confirmToken: 'tok-1' } },
    ])
    // Bite: post through another server's scope.
    expect(vi.mocked(daemonCliPost).mock.calls.every((c) => c[0] === scope)).toBe(true)
    await waitFor(() => expect(sw.getAttribute('aria-checked')).toBe('true'))
  })

  it('any of them shows the second switch under it, dimmed, where the server has that one', async () => {
    cli.choices = [{ workspace: 'ws-kessel', suggested: true }, { workspace: 'ws-ada', suggested: false }]
    mountOff({ ...scopeWith([ADMIN_AGENT_SETUP_FEATURE, ADMIN_AGENT_QUESTIONS_FEATURE]), id: 'local' } as unknown as ServerScope)
    await screen.findByTestId('admin-agent-setup-toggle')
    const second = screen.getByRole('switch', { name: `Ada: ${QUESTIONS_LABEL}` }) as HTMLButtonElement
    expect([second.disabled, second.getAttribute('aria-checked')]).toEqual([true, 'false'])
    expect(screen.getByTestId('admin-agent-questions-first').textContent).toBe(QUESTIONS_FIRST)
  })

  it('the server\'s own agent turns on with its setup step, as in the picker', async () => {
    cli.choices = [{ workspace: 'ws-ada', suggested: true }]
    mountOff()
    const sw = (await screen.findByTestId('admin-agent-setup-toggle')) as HTMLButtonElement
    await waitFor(() => expect(sw.disabled).toBe(false))
    await act(async () => {
      fireEvent.click(sw)
    })
    expect(cli.posts).toEqual([{ route: 'admin-agent/setup', body: {} }])
  })

  it('cancelling the confirm changes nothing: still off, no error, nothing more sent', async () => {
    cli.choices = [{ workspace: 'ws-ada', suggested: false }]
    cli.needCheck = true
    cli.confirmed = null
    mountOff()
    const sw = (await screen.findByTestId('admin-agent-setup-toggle')) as HTMLButtonElement
    await waitFor(() => expect(sw.disabled).toBe(false))
    await act(async () => {
      fireEvent.click(sw)
    })
    expect(cli.posts.length).toBe(1)
    expect(sw.getAttribute('aria-checked')).toBe('false')
    expect(screen.queryByTestId('admin-agent-error')).toBeNull()
  })

  it('an Admin sees it, off and read only, and a tap sends nothing', async () => {
    cli.choices = [{ workspace: 'ws-ada', suggested: false }]
    role.current = 'admin'
    mountOff()
    const sw = (await screen.findByTestId('admin-agent-setup-toggle')) as HTMLButtonElement
    expect(sw.disabled).toBe(true)
    expect(sw.title).toBe('Only an Owner turns this on or off')
    await act(async () => {
      fireEvent.click(sw)
    })
    expect(cli.posts).toEqual([])
  })

  it('a Member never sees it, and never asks the list', async () => {
    cli.choices = [{ workspace: 'ws-ada', suggested: false }]
    role.current = 'member'
    const { container } = render(<AgentAdminAgentToggle project={project} scope={scopeAt()} />)
    await waitFor(() => expect(vi.mocked(fetchViewerRole)).toHaveBeenCalled())
    await act(async () => {})
    expect(container.innerHTML).toBe('')
    expect(vi.mocked(daemonCliGet).mock.calls.some((c) => c[1] === 'admin-agent/list')).toBe(false)
  })

  it('an agent the list doesn\'t name as a choice gets no row', async () => {
    cli.choices = [{ workspace: 'ws-kessel', suggested: true }]
    mountOff()
    await waitFor(() => expect(vi.mocked(daemonCliGet).mock.calls.some((c) => c[1] === 'admin-agent/list')).toBe(true))
    await act(async () => {})
    expect(screen.queryByTestId('admin-agent-setup-row')).toBeNull()
  })

  it('in Settings the row comes in its own group, titled with the label; for a Member, no group at all', async () => {
    cli.choices = [{ workspace: 'ws-ada', suggested: false }]
    render(<AdminAgentGroup project={project} scope={scopeAt()} />)
    await screen.findByTestId('admin-agent-setup-toggle')
    // The group's title and the row's own label.
    expect(screen.getAllByText(ADMIN_AGENT_LABEL).length).toBe(2)
    cleanup()
    role.current = 'member'
    const { container } = render(<AdminAgentGroup project={project} scope={scopeAt()} />)
    await waitFor(() => expect(vi.mocked(fetchViewerRole)).toHaveBeenCalled())
    await act(async () => {})
    expect(container.innerHTML).toBe('')
  })
})

describe('the server the page is about', () => {
  const at = (hostKey: string): ServerScope =>
    ({
      id: hostKey,
      hostKey,
      isRemote: true,
      creds: async () => ({ token: 't' }),
      httpBase: async () => hostKey,
      serverSupports: (f: string) => (boot.known[hostKey] ?? []).includes(f),
    }) as unknown as ServerScope
  const seeded = (hostKey: string): void => {
    const doc = parseFirstRunDoc({ enabled: true, rows: [], kesselSeat: { exists: true, workspaceId: 'ws-ada', name: 'Kessel' } })
    useFirstRunStore.setState({ entries: { [hostKey]: { doc, error: null } } })
  }
  afterEach(() => {
    Object.assign(role, { on: {} })
    Object.assign(boot, { lists: {}, known: {}, reads: [] })
  })

  // Bite: ask `fetchViewerRole()` for the window's server in either row.
  it.each([
    ['the switch row', [ADMIN_AGENTS_FEATURE]],
    ['the setup row', [ADMIN_AGENT_SETUP_FEATURE]],
  ])('%s asks that server who you are, and again when the page moves to another', async (_what, features) => {
    boot.known = { 'mine.example': features, 'theirs.example': features }
    role.current = 'owner' // on the window's own server
    role.on = { 'mine.example': 'owner', 'theirs.example': 'member' }
    seeded('theirs.example')
    useFirstRunStore.setState((s) => ({ entries: { ...s.entries, 'mine.example': s.entries['theirs.example'] } }))
    const { rerender, container } = render(<AgentAdminAgentToggle project={project} scope={at('theirs.example')} />)
    await waitFor(() => expect(container.innerHTML).toBe(''))
    rerender(<AgentAdminAgentToggle project={project} scope={at('mine.example')} />)
    await waitFor(() => expect((screen.getByRole('switch') as HTMLButtonElement).disabled).toBe(false))
    rerender(<AgentAdminAgentToggle project={project} scope={at('theirs.example')} />)
    await waitFor(() => expect(container.innerHTML).toBe(''))
  })

  // Bite: drop the re-read after a step, and both rows stay as they were.
  it('turning the first one on is seen at once: the server’s own row goes live, and another agent’s row appears', async () => {
    boot.known = { 'mine.example': [ADMIN_AGENT_SETUP_FEATURE] }
    boot.lists = { 'mine.example': [ADMIN_AGENT_SETUP_FEATURE, ADMIN_AGENTS_FEATURE] }
    seeded('mine.example')
    const scope = at('mine.example')
    const other = { ...project, id: 'ws-ada', handle: 'ada' } as ProjectWithWorkspaces
    render(<AgentAdminAgentToggle project={other} scope={scope} />)
    const before = (await screen.findByTestId('admin-agent-setup-toggle')) as HTMLButtonElement
    await waitFor(() => expect(before.disabled).toBe(false))
    cli.listed = ['ws-ada']
    await act(async () => {
      fireEvent.click(before)
    })
    expect(boot.reads).toEqual(['mine.example'])
    const live = (await screen.findByTestId('admin-agent-toggle')) as HTMLButtonElement
    await waitFor(() => expect(live.getAttribute('aria-checked')).toBe('true'))
    expect(screen.queryByTestId('admin-agent-setup-toggle')).toBeNull()
    // Off leaves the server's switch alone: nothing to read again.
    await waitFor(() => expect(live.disabled).toBe(false))
    await act(async () => {
      fireEvent.click(live)
    })
    expect(boot.reads).toEqual(['mine.example'])
  })

  it('a fence that waits for its next chat is said', async () => {
    boot.known = { 'mine.example': [ADMIN_AGENTS_FEATURE] }
    cli.listed = ['ws-ada']
    cli.about = { fenceNextChat: true, fenceSuggested: false, refreshNeeded: false }
    render(<AgentAdminAgentToggle project={project} scope={at('mine.example')} />)
    expect((await screen.findByTestId('admin-agent-fence-next')).textContent).toBe(ADMIN_AGENT_FENCE_NEXT)
  })
})
