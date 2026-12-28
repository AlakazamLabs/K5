// @vitest-environment jsdom
//
// Settings → Permission Cards → "<product> Admin Agent": the server's own
// agent is the suggested choice and the first row; nothing is on until the
// Owner turns it on, with their own password; an Admin only reads it.

import React from 'react'
import { afterEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/daemon-reconnect', () => ({ onDaemonConnected: vi.fn() }))

type Choice = { workspace: string; name: string; handle: string; on: boolean; suggested: boolean; answersQuestions?: boolean }
const cli = vi.hoisted(() => ({
  list: {} as Record<string, unknown>,
  gets: 0,
  posts: [] as { route: string; body: Record<string, unknown> }[],
  confirmed: 'tok-1' as string | null,
  refuse: null as string | null,
  refreshNeeded: false,
  answer: null as ((scope: unknown) => Promise<Record<string, unknown>>) | null,
  hold: null as Promise<void> | null,
}))
vi.mock('@/lib/daemon-cli', async () => {
  const { DaemonHttpError } = await import('@/lib/daemon-http-error')
  return {
    daemonCliGet: async (scope: unknown, route: string) => {
      if (route !== 'admin-agent/list') throw new Error(`unexpected GET ${route}`)
      cli.gets += 1
      return cli.answer ? cli.answer(scope) : cli.list
    },
    presenceConfirm: async () => cli.confirmed,
    daemonCliPost: async (_s: unknown, route: string, body: Record<string, unknown>) => {
      cli.posts.push({ route, body })
      if (cli.hold) await cli.hold
      if (cli.refuse) {
        const error = { code: 'refused', hint: cli.refuse }
        throw new DaemonHttpError(error.hint, 409, error.code, error, { ok: false, error })
      }
      if (body.mode !== 'off' && !body.confirmToken) {
        const error = { code: 'vault_presence_required', hint: 'confirm' }
        throw new DaemonHttpError(error.hint, 403, error.code, error, { ok: false, error, confirm: { action: 'admin-agent', secretId: 'x:on' } })
      }
      const ws = (body.workspace as string | undefined) ?? 'ws-own'
      if (route === 'admin-agent/questions') {
        const on = body.mode !== 'off'
        cli.list = { ...cli.list, choices: (cli.list.choices as Choice[]).map((c) => (c.workspace === ws ? { ...c, answersQuestions: on } : c)) }
        return { ok: true, workspace: ws, on, changed: true }
      }
      cli.list = { ...cli.list, choices: (cli.list.choices as Choice[]).map((c) => (c.workspace === ws ? { ...c, on: body.mode !== 'off' } : c)) }
      return route === 'admin-agent/setup' ? { ok: true, adminAgent: { on: true, refreshNeeded: cli.refreshNeeded } } : { ok: true, refreshNeeded: cli.refreshNeeded }
    },
  }
})
// The re-read of what the server lists has its own test (AgentAdminAgentToggle).
vi.mock('@/lib/reread-features', async (actual) => ({ ...(await actual<object>()), rereadServerFeatures: vi.fn(async () => undefined), useServerFeatures: () => 0 }))

import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { ADMIN_AGENT_SWITCH_HINT, AdminAgentPicker, parseAdminAgentChoices } from './AdminAgentPicker'
import { ADMIN_AGENT_QUESTIONS_FEATURE, ADMIN_AGENT_QUESTIONS_MANIFEST, QUESTIONS_FIRST, QUESTIONS_LABEL, adminAgentQuestionsShown, questionsHint } from './AdminAgentQuestionsRow'
import { ADMIN_AGENT_CALLER_TRUSTED, ADMIN_AGENT_LABEL, ADMIN_AGENT_LOCKED_LINE, ADMIN_AGENT_REFRESH, ADMIN_AGENT_SETUP_FEATURE } from './AgentAdminAgentToggle'
import { noteServerVersion, type ServerScope } from '@/kessel/server-scope'
import { useConnectHostStore } from '@/stores/connect-host'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const choice = (name: string, over: Partial<Choice> = {}): Choice => ({ workspace: `ws-${name.toLowerCase()}`, name, handle: name.toLowerCase(), on: false, suggested: false, ...over })
const OWN = choice('Helper', { workspace: 'ws-own', suggested: true })

function mount(choices: Choice[] | undefined, role: 'owner' | 'admin' | 'member' | null = 'owner', more: Record<string, unknown> = {}): void {
  cli.list = { ok: true, on: false, agents: [], ...(choices ? { choices } : {}), ...more }
  const scope = { serverSupports: (f: string) => f === ADMIN_AGENT_SETUP_FEATURE } as unknown as ServerScope
  render(<AdminAgentPicker scope={scope} role={role} />)
}
const rows = (): string[] => screen.queryAllByTestId(/^admin-agent-choice-(?!error)/).map((r) => (r.getAttribute('data-testid') ?? '').replace('admin-agent-choice-', ''))
const sw = (name: string): HTMLButtonElement => screen.getByRole('switch', { name: `${name} is this server's ${ADMIN_AGENT_LABEL}` }) as HTMLButtonElement
const checked = (name: string): string | null => sw(name).getAttribute('aria-checked')

afterEach(() => {
  cleanup()
  Object.assign(cli, { list: {}, gets: 0, posts: [], confirmed: 'tok-1', refuse: null, refreshNeeded: false, answer: null, hold: null })
})

describe('choosing the admin agent', () => {
  it("shows the server's own agent first, suggested and off; the others one click away, in the daemon's order", async () => {
    mount([OWN, choice('Ada'), choice('Bee')])
    await screen.findByText('Suggested')
    expect(rows()).toEqual(['helper'])
    expect(checked('Helper')).toBe('false')
    fireEvent.click(screen.getByTestId('admin-agent-picker-more'))
    expect(rows()).toEqual(['helper', 'ada', 'bee'])
    expect(screen.getAllByText('Suggested')).toHaveLength(1)
    expect(cli.posts).toEqual([])
  })

  it('an agent that is on shows without a click; with no agent of its own every agent shows', async () => {
    mount([OWN, choice('Ada'), choice('Bee', { on: true })])
    await screen.findByText('Suggested')
    expect(rows()).toEqual(['helper', 'bee'])
    cleanup()
    mount([choice('Ada'), choice('Bee')])
    await waitFor(() => expect(rows()).toEqual(['ada', 'bee']))
    expect(screen.queryByText('Suggested')).toBeNull()
    expect(screen.queryByTestId('admin-agent-picker-more')).toBeNull()
  })

  it("turns the server's own agent on with the setup step, after the owner's password", async () => {
    cli.refreshNeeded = true
    mount([OWN, choice('Ada')])
    await screen.findByText('Suggested')
    fireEvent.click(sw('Helper'))
    await waitFor(() => expect(checked('Helper')).toBe('true'))
    expect(cli.posts).toEqual([
      { route: 'admin-agent/setup', body: {} },
      { route: 'admin-agent/setup', body: { confirmToken: 'tok-1' } },
    ])
    expect(screen.getByText(ADMIN_AGENT_REFRESH)).toBeTruthy()
  })

  it('turns another agent on with the server switch in one step, and off with one click and no password', async () => {
    mount([OWN, choice('Ada')])
    await screen.findByText('Suggested')
    fireEvent.click(screen.getByTestId('admin-agent-picker-more'))
    fireEvent.click(sw('Ada'))
    await waitFor(() => expect(checked('Ada')).toBe('true'))
    expect(cli.posts[1]).toEqual({ route: 'admin-agent/switch', body: { workspace: 'ws-ada', mode: 'on', server: true, confirmToken: 'tok-1' } })
    await waitFor(() => expect(sw('Ada').disabled).toBe(false))
    cli.posts = []
    fireEvent.click(sw('Ada'))
    await waitFor(() => expect(checked('Ada')).toBe('false'))
    expect(cli.posts).toEqual([{ route: 'admin-agent/switch', body: { workspace: 'ws-ada', mode: 'off' } }])
  })

  it('a cancelled password changes nothing and says nothing; a refusal shows in the daemon’s words', async () => {
    cli.confirmed = null
    mount([OWN])
    await screen.findByText('Suggested')
    fireEvent.click(sw('Helper'))
    await waitFor(() => expect(cli.posts).toHaveLength(1))
    await waitFor(() => expect(sw('Helper').disabled).toBe(false))
    expect(checked('Helper')).toBe('false')
    expect(screen.queryByTestId('admin-agent-choice-error')).toBeNull()
    cli.refuse = 'nobody here can confirm it is you'
    fireEvent.click(sw('Helper'))
    expect((await screen.findByTestId('admin-agent-choice-error')).textContent).toContain('nobody here can confirm it is you')
    expect(checked('Helper')).toBe('false')
  })

  it('says what this computer can check, to the owner; an Admin reads it only; a Member sees nothing', async () => {
    mount([OWN], 'owner', { knowsCaller: false })
    await screen.findByText(ADMIN_AGENT_CALLER_TRUSTED)
    cleanup()
    mount([OWN], 'owner', { knowsCaller: true })
    await screen.findByText(ADMIN_AGENT_SWITCH_HINT)
    expect(screen.queryByTestId('admin-agent-picker-note')).toBeNull()
    cleanup()
    mount([OWN], 'admin', { knowsCaller: true })
    await screen.findByText(ADMIN_AGENT_LOCKED_LINE)
    expect(sw('Helper').disabled).toBe(true)
    expect(screen.queryByText(ADMIN_AGENT_SWITCH_HINT)).toBeNull()
    cleanup()
    const before = cli.gets
    mount([OWN], 'member')
    mount([OWN], null)
    expect(rows()).toEqual([])
    expect(cli.gets).toBe(before)
  })

  it('an older server that names no choices draws nothing; a choice in another form is an error, never a guess', async () => {
    mount(undefined)
    await waitFor(() => expect(cli.gets).toBe(1))
    expect(rows()).toEqual([])
    expect(screen.queryByText(ADMIN_AGENT_LABEL)).toBeNull()
    expect(parseAdminAgentChoices({ ok: true })).toBeNull()
    expect(() => parseAdminAgentChoices({ choices: [{ workspace: 'a' }] })).toThrow(/not in the form/)
    expect(() => parseAdminAgentChoices({ choices: 'x' })).toThrow(/not a list/)
  })
})

describe('the server the list is about', () => {
  const scopeOf = (): ServerScope => ({ serverSupports: (f: string) => f === ADMIN_AGENT_SETUP_FEATURE }) as unknown as ServerScope
  // Bite: drop the newest-read guard, and the first server's late answer
  // replaces the second's.
  it('another server’s late answer never lands', async () => {
    let late: () => void = () => undefined
    const [first, second] = [scopeOf(), scopeOf()]
    cli.answer = async (scope: unknown) => {
      if (scope === first) await new Promise<void>((done) => (late = done))
      return { ok: true, choices: [scope === first ? choice('Theirs', { suggested: true }) : OWN] }
    }
    const { rerender } = render(<AdminAgentPicker scope={first} role="owner" />)
    rerender(<AdminAgentPicker scope={second} role="owner" />)
    await waitFor(() => expect(rows()).toEqual(['helper']))
    await act(async () => late())
    expect(rows()).toEqual(['helper'])
  })

  it('a server that doesn’t say who vouches for the caller gets no empty line', async () => {
    mount([OWN])
    await screen.findByText('Suggested')
    expect(screen.queryByTestId('admin-agent-picker-note')).toBeNull()
  })

  // The window's scope is one object for every server: what it is about
  // changes under it when the window moves.
  describe('when the window moves to another server', () => {
    let host = 'a.example'
    const windowScope = { id: 'primary', isPrimary: true, get connectionKey() { return host }, serverSupports: (f: string) => f === ADMIN_AGENT_SETUP_FEATURE } as unknown as ServerScope
    const move = async (to: string): Promise<void> => {
      await act(async () => {
        host = to
        useConnectHostStore.setState({ activeHost: { id: to, label: to, hostname: to, port: 1, secure: true, token: 't' } as never })
      })
    }
    afterEach(async () => {
      host = 'a.example'
      useConnectHostStore.setState({ activeHost: 'local' })
    })

    // Bite: key the reset on `scope` alone, and A's rows stay on B's page.
    it('the rows start over and B is asked; A’s late answer never lands', async () => {
      let late: () => void = () => undefined
      cli.answer = async () => {
        const at = host
        if (at === 'a.example') await new Promise<void>((done) => (late = done))
        return { ok: true, choices: [at === 'a.example' ? choice('Theirs', { suggested: true }) : OWN] }
      }
      render(<AdminAgentPicker scope={windowScope} role="owner" />)
      await waitFor(() => expect(cli.gets).toBe(1))
      await move('b.example')
      await waitFor(() => expect(rows()).toEqual(['helper']))
      expect(cli.gets).toBe(2)
      await act(async () => late())
      expect(rows()).toEqual(['helper'])
    })

    // Bite: drop the check after the step, and A's step reads the list again
    // onto B's page.
    it('a step still running on A changes nothing on B', async () => {
      let go: () => void = () => undefined
      cli.hold = new Promise<void>((done) => (go = done))
      cli.answer = async () => ({ ok: true, choices: [host === 'a.example' ? OWN : choice('Bee', { workspace: 'ws-own', suggested: true })] })
      render(<AdminAgentPicker scope={windowScope} role="owner" />)
      await screen.findByText('Suggested')
      fireEvent.click(sw('Helper'))
      await waitFor(() => expect(cli.posts).toHaveLength(1))
      await move('b.example')
      await waitFor(() => expect(rows()).toEqual(['bee']))
      const asked = cli.gets
      await act(async () => go())
      await act(async () => {})
      expect(cli.posts).toHaveLength(1)
      expect(cli.gets).toBe(asked)
      expect(checked('Bee')).toBe('false')
      expect(screen.queryByText(ADMIN_AGENT_REFRESH)).toBeNull()
    })
  })
})

describe('the second switch: answer other agents\u2019 questions', () => {
  const second = (name: string): HTMLButtonElement => screen.getByRole('switch', { name: `${name}: ${QUESTIONS_LABEL}` }) as HTMLButtonElement
  const own = { ...OWN, answersQuestions: false }

  it('is in view from the start: off, dimmed, and it says what comes first', async () => {
    mount([own, choice('Ada', { answersQuestions: false })])
    await screen.findByText('Suggested')
    expect(second('Helper').getAttribute('aria-checked')).toBe('false')
    expect(second('Helper').disabled).toBe(true)
    expect(screen.getByTestId('admin-agent-questions-first').textContent).toBe(QUESTIONS_FIRST)
    expect(screen.getByText(questionsHint('Helper'))).toBeTruthy()
    fireEvent.click(second('Helper'))
    expect(cli.posts).toEqual([])
  })

  it('stays off when the Admin Agent is turned on, and takes the owner\u2019s check of its own', async () => {
    mount([own])
    await screen.findByText('Suggested')
    fireEvent.click(sw('Helper'))
    await waitFor(() => expect(checked('Helper')).toBe('true'))
    expect(second('Helper').getAttribute('aria-checked')).toBe('false')
    expect(screen.queryByTestId('admin-agent-questions-first')).toBeNull()
    cli.posts = []
    fireEvent.click(second('Helper'))
    await waitFor(() => expect(second('Helper').getAttribute('aria-checked')).toBe('true'))
    expect(cli.posts).toEqual([
      { route: 'admin-agent/questions', body: { workspace: 'ws-own', mode: 'on' } },
      { route: 'admin-agent/questions', body: { workspace: 'ws-own', mode: 'on', confirmToken: 'tok-1' } },
    ])
    await waitFor(() => expect(second('Helper').disabled).toBe(false))
    cli.posts = []
    fireEvent.click(second('Helper'))
    await waitFor(() => expect(second('Helper').getAttribute('aria-checked')).toBe('false'))
    expect(cli.posts).toEqual([{ route: 'admin-agent/questions', body: { workspace: 'ws-own', mode: 'off' } }])
  })

  it('a cancelled check changes nothing; a refusal shows in the daemon\u2019s words', async () => {
    cli.confirmed = null
    mount([{ ...own, on: true }])
    await screen.findByText('Suggested')
    fireEvent.click(second('Helper'))
    await waitFor(() => expect(cli.posts).toHaveLength(1))
    await waitFor(() => expect(second('Helper').disabled).toBe(false))
    expect(second('Helper').getAttribute('aria-checked')).toBe('false')
    expect(screen.queryByTestId('admin-agent-questions-error')).toBeNull()
    cli.refuse = 'the Admin Agent switch went off meanwhile'
    fireEvent.click(second('Helper'))
    expect((await screen.findByTestId('admin-agent-questions-error')).textContent).toContain('went off meanwhile')
  })

  it('sits under the agent that is on; an Admin reads it only; an older server shows none', async () => {
    mount([own, choice('Bee', { on: true, answersQuestions: true })], 'admin')
    await screen.findByText('Suggested')
    expect(screen.getAllByTestId('admin-agent-questions')).toHaveLength(1)
    expect([second('Bee').getAttribute('aria-checked'), second('Bee').disabled]).toEqual(['true', true])
    cleanup()
    mount([OWN])
    await screen.findByText('Suggested')
    expect(screen.queryByTestId('admin-agent-questions')).toBeNull()
  })

  it('is found in Settings search only where the server said it has it', () => {
    noteServerVersion('local', '0.47.8', [ADMIN_AGENT_SETUP_FEATURE])
    expect(adminAgentQuestionsShown()).toBe(false)
    noteServerVersion('local', '0.47.8', [ADMIN_AGENT_SETUP_FEATURE, ADMIN_AGENT_QUESTIONS_FEATURE])
    expect(adminAgentQuestionsShown()).toBe(true)
    noteServerVersion('local', '0.47.8', [])
  })

  it('names the agent it is about, and says that it may read and type in terminals', () => {
    for (const text of [QUESTIONS_LABEL, QUESTIONS_FIRST]) expect(text).not.toMatch(/terminal/i)
    expect(questionsHint('Harbor')).toContain('Harbor looks after your other agents: it may read and type in their terminals, to answer what they ask or to help one that is stuck. You still see every question and can answer first')
  })

  it('says what it is told to leave to you, in both places', () => {
    const told = 'It is told to leave password, key and sign-in prompts to you.'
    for (const text of [questionsHint('Harbor'), ADMIN_AGENT_QUESTIONS_MANIFEST[0].description]) expect(text).toContain(told)
  })
})
