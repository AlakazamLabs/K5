// @vitest-environment jsdom
//
// Settings → Permission Cards, under the admin agent: what it did,
// its rules (Accept, Reject, Remove) and its limits, against a stand-in of
// the daemon's answers. An Owner presses, an Admin reads, a Member and an
// older server see nothing, and nothing crosses from one server to another.

import React from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/daemon-reconnect', () => ({ onDaemonConnected: vi.fn() }))

type Step = Record<string, unknown> & { id: number }
type Rule = { id: number; admin: string; words: string; text: string; state: string; proposedAt: number; decidedAt: number | null }
type Cap = { key: string; label: string; value: number; max: number; used: number }
type Server = { on: { workspace: string; name: string }[]; steps: Step[]; rules: Rule[]; caps: Cap[] }

const d = vi.hoisted(() => ({
  servers: {} as Record<string, unknown>,
  gets: [] as { host: string; route: string; params: Record<string, string> }[],
  posts: [] as { host: string; route: string; body: Record<string, unknown> }[],
  /** Route → the daemon's words for refusing it. */
  refuse: {} as Record<string, string>,
  /** `host route` → wait for this before answering. */
  hold: {} as Record<string, Promise<void>>,
}))

vi.mock('@/lib/daemon-cli', async () => {
  const { DaemonHttpError } = await import('@/lib/daemon-http-error')
  const enter = async (scope: { connectionKey: string }, route: string): Promise<{ host: string; s: Server }> => {
    const host = scope.connectionKey
    await d.hold[`${host} ${route}`]
    if (d.refuse[route]) {
      const error = { code: 'refused', hint: d.refuse[route] }
      throw new DaemonHttpError(error.hint, 409, error.code, error, { ok: false, error })
    }
    return { host, s: d.servers[host] as Server }
  }
  return {
    presenceConfirm: async () => {
      throw new Error('no password is asked here')
    },
    daemonCliGet: async (scope: { connectionKey: string }, route: string, params: Record<string, string> = {}) => {
      d.gets.push({ host: scope.connectionKey, route, params })
      const { s } = await enter(scope, route)
      if (route === 'admin-agent/list') return { ok: true, choices: s.on.map((a) => ({ ...a, handle: a.name.toLowerCase(), on: true, suggested: false })) }
      if (route === 'admin-agent/history') {
        const before = params.before ? Number(params.before) : Infinity
        const all = s.steps.filter((x) => x.id < before && (!params.workspace || (x.admin as { id: string }).id === params.workspace)).sort((a, b) => b.id - a.id)
        return { ok: true, more: all.length > Number(params.limit), steps: structuredClone(all.slice(0, Number(params.limit))) }
      }
      if (route === 'admin-agent/rules') return { ok: true, workspace: params.workspace, rules: structuredClone(s.rules.filter((r) => r.admin === params.workspace)) }
      if (route === 'admin-agent/caps') return { ok: true, workspace: params.workspace, caps: structuredClone(s.caps) }
      throw new Error(`unexpected GET ${route}`)
    },
    daemonCliPost: async (scope: { connectionKey: string }, route: string, body: Record<string, unknown>) => {
      d.posts.push({ host: scope.connectionKey, route, body })
      const { s } = await enter(scope, route)
      if (route === 'admin-agent/rules/edit') {
        const rule = s.rules.find((r) => r.id === body.id && r.admin === body.workspace)
        const to = { accept: 'accepted', reject: 'rejected', remove: 'removed' }[body.op as string]
        if (!rule || !to) throw new Error('bad rule step')
        const changed = body.op === 'remove' ? rule.state !== 'removed' : rule.state === 'proposed'
        if (changed) Object.assign(rule, { state: to, decidedAt: 1766570100 })
        return { ok: true, workspace: body.workspace, id: rule.id, changed }
      }
      if (route === 'admin-agent/caps') {
        for (const [key, value] of Object.entries(body.caps as Record<string, number>)) {
          const cap = s.caps.find((c) => c.key === key)
          if (!cap) throw new Error(`unknown cap ${key}`)
          cap.value = value
        }
        return { ok: true, workspace: body.workspace, caps: structuredClone(s.caps) }
      }
      throw new Error(`unexpected POST ${route}`)
    },
  }
})

import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { ADMIN_READS_LINE, AdminAgentRecord } from './AdminAgentRecord'
import { asPlainText } from './AdminAgentRecordParts'
import { localWhen } from '../shared/local-time'
import { usedWords } from './AdminAgentLimits'
import { useProjectsStore } from '@/stores/projects'
import { useSettingsStore } from '@/stores/settings'
import { ADMIN_AGENT_HISTORY_FEATURE, appendOlder, mergeNewest, parseAdminCaps, parseAdminHistory, parseAdminRules, type AdminHistory } from './admin-agent-record-api'
import type { ServerScope } from '@/kessel/server-scope'
import { useConnectHostStore } from '@/stores/connect-host'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const HELPER = { workspace: 'ws-helper', name: 'Helper' }
const step = (id: number, over: Record<string, unknown> = {}): Step => ({
  id,
  at: 1766570000 + id,
  admin: { id: 'ws-helper', name: 'Helper' },
  agent: { id: 'ws-data', name: 'data-bot' },
  kind: 'loosen',
  outcome: 'applied',
  words: `Turned on “Use compute” for data-bot (${id})`,
  why: 'needs it for the nightly tests',
  from: 'your message on its Thread',
  selfReported: false,
  undone: null,
  ...over,
})
const rule = (id: number, state: string, over: Partial<Rule> = {}): Rule => ({
  id,
  admin: 'ws-helper',
  words: `May turn on “Use compute” for bot ${id} without asking`,
  text: `compute is fine for bot ${id}`,
  state,
  proposedAt: 1766570000,
  decidedAt: state === 'proposed' ? null : 1766570050,
  ...over,
})
const CAP: Cap = { key: 'loosenPerHour', label: 'Permissions it turns on, per hour', value: 10, max: 10, used: 2 }

let host = 'a.example'
let listed = true
const scope = {
  id: 'primary',
  isPrimary: true,
  get connectionKey() {
    return host
  },
  serverSupports: (f: string) => listed && f === ADMIN_AGENT_HISTORY_FEATURE,
} as unknown as ServerScope

function serve(at: string, s: Partial<Server>): Server {
  const full: Server = { on: [HELPER], steps: [], rules: [], caps: [{ ...CAP }], ...s }
  d.servers[at] = full
  return full
}
const settle = async (): Promise<void> => {
  await act(async () => {
    await new Promise((done) => setTimeout(done, 0))
  })
}
async function mount(role: 'owner' | 'admin' | 'member' | null = 'owner'): Promise<void> {
  render(<AdminAgentRecord scope={scope} role={role} />)
  await settle()
}
const row = (id: number): HTMLElement => screen.getByTestId(`admin-agent-step-${id}`)
const ids = (): number[] => screen.queryAllByTestId(/^admin-agent-step-\d+$/).map((r) => Number((r.getAttribute('data-testid') ?? '').split('-').at(-1)))
const ruleRow = (id: number): HTMLElement => screen.getByTestId(`admin-agent-rule-${id}`)
const ruleIds = (): string[] => screen.queryAllByTestId(/^admin-agent-rule-\d+$/).map((r) => r.getAttribute('data-testid') ?? '')
const move = async (to: string): Promise<void> => {
  await act(async () => {
    host = to
    useConnectHostStore.setState({ activeHost: { id: to, label: to, hostname: to, port: 1, secure: true, token: 't' } as never })
  })
}

beforeEach(() => {
  host = 'a.example'
  listed = true
  Object.assign(d, { servers: {}, gets: [], posts: [], refuse: {}, hold: {} })
})
afterEach(() => {
  cleanup()
  vi.useRealTimers()
  useConnectHostStore.setState({ activeHost: 'local' })
})

describe('who sees it', () => {
  // Bite: drop the feature check, and an older server is asked for routes it
  // doesn't have.
  it('a server without the key draws nothing and is asked nothing', async () => {
    listed = false
    serve('a.example', { steps: [step(1)] })
    await mount()
    expect(document.body.textContent).toBe('')
    expect(d.gets).toEqual([])
  })

  it('a Member, and nobody known yet, sees nothing and asks nothing', async () => {
    serve('a.example', { steps: [step(1)] })
    await mount('member')
    await mount(null)
    expect(document.body.textContent).toBe('')
    expect(d.gets).toEqual([])
  })

  // Bite: pass `canPress` for an Admin, and the buttons are there.
  it('an Admin reads everything and can press nothing that changes it', async () => {
    serve('a.example', { steps: [step(1)], rules: [rule(1, 'proposed'), rule(2, 'accepted')] })
    await mount('admin')
    expect(ids()).toEqual([1])
    expect(ruleIds()).toHaveLength(2)
    expect(screen.getByTestId('admin-agent-limit-loosenPerHour').textContent).toContain('10')
    expect(screen.getAllByText(ADMIN_READS_LINE)).toHaveLength(1)
    expect(screen.queryAllByRole('button')).toEqual([])
    expect(screen.queryByRole('spinbutton')).toBeNull()
  })

  it('shows with every agent off while there is history, and not at all where there never was', async () => {
    serve('a.example', { on: [], steps: [step(1)], rules: [rule(1, 'proposed')] })
    await mount()
    expect(screen.getByRole('heading', { name: 'What Helper did' })).toBeTruthy()
    expect(screen.getByText('Helper is off. What it did stays here.')).toBeTruthy()
    expect(within(row(1)).queryAllByRole('button')).toEqual([])
    expect(ids()).toEqual([1])
    expect(screen.queryByTestId('admin-agent-rules')).toBeNull()
    expect(screen.queryByTestId('admin-agent-limits')).toBeNull()
    cleanup()
    serve('a.example', { on: [] })
    await mount()
    expect(document.body.textContent).toBe('')
  })
})

describe('what it did', () => {
  it('says what, when, why in its own words, and what it acted on; one sentence when empty', async () => {
    serve('a.example', { steps: [step(1), step(2, { selfReported: true })] })
    await mount()
    expect(ids()).toEqual([2, 1])
    expect(row(1).textContent).toContain('Turned on “Use compute” for data-bot (1)')
    expect(row(1).querySelector('time')?.getAttribute('datetime')).toBe(new Date(1766570001 * 1000).toISOString())
    expect(row(1).querySelector('figcaption')?.textContent).toBe('Its reason, in its own words:')
    expect(row(1).querySelector('blockquote')?.textContent).toBe('“needs it for the nightly tests”')
    expect(row(1).querySelector('time')?.parentElement?.textContent).toContain(' · acted on your message on its Thread')
    expect(row(1).textContent).not.toContain('self-reported')
    expect(row(2).textContent).toContain('(self-reported)')
    cleanup()
    serve('a.example', {})
    await mount()
    expect(screen.getByTestId('admin-agent-history-empty').textContent).toBe('Helper hasn’t done anything yet.')
  })

  // Bite: leave the agent out of the reads, and Olive's page has Helper's rows.
  it('with several, one is chosen at the top and the groups are that one’s', async () => {
    serve('a.example', { steps: [step(1), step(2, { admin: { id: 'ws-old', name: 'Olive' } }), step(3)], rules: [rule(1, 'accepted')] })
    await mount()
    await settle()
    expect(screen.getAllByRole('radio').map((r) => r.textContent)).toEqual(['Helper', 'Olive'])
    expect(screen.getAllByRole('heading').map((h) => h.textContent)).toEqual(['What Helper did', 'Helper’s rules', 'Helper’s limits'])
    expect(ids()).toEqual([3, 1])
    fireEvent.click(screen.getByRole('radio', { name: 'Olive' }))
    await settle()
    expect(ids()).toEqual([2])
    expect(screen.getAllByRole('heading').map((h) => h.textContent)).toEqual(['What Olive did'])
    expect(screen.getByText(/^Olive is off\./)).toBeTruthy()
    expect(d.gets.filter((g) => g.route === 'admin-agent/history').at(-1)?.params.workspace).toBe('ws-old')
  })

  const ALSO = { workspace: 'ws-also', name: 'Also' }
  const also = (id: number): Step => step(id, { admin: { id: 'ws-also', name: 'Also' } })

  // Bite: keep the rows of the one before under the next one.
  it('the first one goes off by itself: the next one’s rows start afresh, with Show more', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] })
    const s = serve('a.example', { on: [HELPER, ALSO], steps: [step(1), step(2), ...Array.from({ length: 23 }, (_, i) => also(i + 3))] })
    await mount()
    await settle()
    expect(ids()).toEqual([2, 1])
    s.on = [ALSO]
    act(() => void vi.advanceTimersByTime(15_000))
    await settle()
    await settle()
    expect(ids()).toEqual([25, 24, 23, 22, 21, 20, 19, 18, 17, 16])
    expect(screen.getByTestId('admin-agent-history-more')).toBeTruthy()
  })

  // Bite: put an older page under whatever is shown when it comes.
  it('an older page that comes after another one was picked is dropped', async () => {
    serve('a.example', { on: [HELPER, ALSO], steps: [...Array.from({ length: 30 }, (_, i) => step(i + 1)), also(31), also(32)] })
    await mount()
    await settle()
    let go: () => void = () => undefined
    d.hold['a.example admin-agent/history'] = new Promise<void>((done) => (go = done))
    fireEvent.click(screen.getByTestId('admin-agent-history-more'))
    await settle()
    d.hold = {}
    fireEvent.click(screen.getByRole('radio', { name: 'Also' }))
    await settle()
    expect(ids()).toEqual([32, 31])
    go()
    await settle()
    expect(ids()).toEqual([32, 31])
    expect(screen.queryByTestId('admin-agent-history-more')).toBeNull()
  })

  it('a step that came again says when it last did', async () => {
    serve('a.example', { steps: [step(1, { outcome: 'already', lastAt: 1766577777, times: 12 }), step(2)] })
    await mount()
    expect([...row(1).querySelectorAll('time')].map((t) => t.dateTime)).toEqual([1766570001, 1766577777].map((s) => new Date(s * 1000).toISOString()))
    const local = (s: number, o: Intl.DateTimeFormatOptions): string => new Date(s * 1000).toLocaleString([], o)
    const day = { month: 'short', day: 'numeric' } as const
    const time = { hour: 'numeric', minute: '2-digit' } as const
    expect(row(1).textContent).toContain(`Asked 12 times since ${local(1766570001, day)}, last ${local(1766577777, time)}`)
    expect(row(2).querySelectorAll('time')).toHaveLength(1)
  })

  it('over midnight, both times have their day', async () => {
    const late = Math.floor(new Date(2025, 11, 23, 23, 50).getTime() / 1000)
    serve('a.example', { steps: [step(1, { at: late, outcome: 'refused', lastAt: late + 1200, times: 2 })] })
    await mount()
    expect(row(1).textContent).toMatch(/Asked 2 times since Dec 23, 11:50\sPM, last Dec 24, 12:10\sAM/)
  })

  it('a year apart on the same day, both have their day', async () => {
    const at = Math.floor(new Date(2025, 11, 23, 12, 0).getTime() / 1000)
    const last = Math.floor(new Date(2026, 11, 23, 12, 5).getTime() / 1000)
    serve('a.example', { steps: [step(1, { at, outcome: 'already', lastAt: last, times: 2 })] })
    await mount()
    expect(row(1).textContent).toContain(`last ${localWhen(last * 1000)}`)
  })

  it('says how the card it filed stands, only where the server knows', async () => {
    const no = { can: false, reason: '' }
    serve('a.example', { steps: [step(1, { outcome: 'card', card: 'Denied by an Owner' }), step(2, { outcome: 'card' })] })
    await mount()
    expect(within(row(1)).getByTestId('admin-agent-step-card').textContent).toBe('Denied by an Owner')
    expect(within(row(2)).queryByTestId('admin-agent-step-card')).toBeNull()
  })

  // The server's words say how it answered ("yes, this time"), not to what.
  it('shows the whole command it answered under the line, wrapped, as plain text', async () => {
    const long = `bun run build ${'--filter=pages/spring-catalogue '.repeat(60)}\nrm -rf dist\u202E/old`
    serve('a.example', { steps: [step(1, { kind: 'reply', words: 'Answered \u201cyes, this time\u201d to a permission question from data-bot', command: long }), step(2)] })
    await mount()
    const line = within(row(1)).getByTestId('admin-agent-step-command')
    // Every character of it, its own line breaks kept, nothing on a tip.
    expect(line.textContent).toBe(long.replace('\u202E', '[U+202E]'))
    expect(line.className).toContain('whitespace-pre-wrap')
    expect(line.className).not.toContain('truncate')
    fireEvent.mouseEnter(line)
    expect(line.getAttribute('title')).toBeNull()
    // All of it is in view: no stop for the keyboard.
    expect(line.hasAttribute('tabindex')).toBe(false)
    expect(within(row(2)).queryByTestId('admin-agent-step-command')).toBeNull()
  })

  it('a command taller than its box scrolls inside it, from the keyboard too', async () => {
    const tall = vi.spyOn(HTMLElement.prototype, 'scrollHeight', 'get').mockReturnValue(400)
    const box = vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(144)
    try {
      serve('a.example', { steps: [step(1, { command: 'x '.repeat(1000) })] })
      await mount()
      const line = within(row(1)).getByTestId('admin-agent-step-command')
      expect(line.tabIndex).toBe(0)
      expect(line.className).toMatch(/max-h-\[8\.5lh\].*overflow-y-auto/)
      expect(line.className).toContain('focus-visible:outline-2')
    } finally {
      tall.mockRestore()
      box.mockRestore()
    }
  })

  it('marks what was only asked, refused or advised', async () => {
    serve('a.example', {
      steps: [step(1), step(2, { outcome: 'card' }), step(3, { outcome: 'refused' }), step(4, { outcome: 'note' }), step(5, { outcome: 'later-kind' }), step(6, { outcome: 'already' })],
    })
    await mount()
    expect(within(row(1)).queryByText(/^(Asked you|Refused)$/)).toBeNull()
    expect(within(row(2)).getByText('Asked you')).toBeTruthy()
    expect(within(row(3)).getByText('Refused').dataset.tone).toBe('neutral')
    expect(within(row(4)).getByText('Suggestion')).toBeTruthy()
    expect(within(row(5)).getByText('Not applied')).toBeTruthy()
    expect(within(row(6)).getByText('Nothing to do')).toBeTruthy()
  })

  it('pages with `before`: ten rows, then ten more, until there are none', async () => {
    serve('a.example', { steps: Array.from({ length: 23 }, (_, i) => step(i + 1)) })
    await mount()
    expect(ids()).toEqual([23, 22, 21, 20, 19, 18, 17, 16, 15, 14])
    fireEvent.click(screen.getByTestId('admin-agent-history-more'))
    await settle()
    expect(d.gets.filter((g) => g.route === 'admin-agent/history').at(-1)?.params).toEqual({ before: '14', limit: '10' })
    expect(ids()).toHaveLength(20)
    fireEvent.click(screen.getByTestId('admin-agent-history-more'))
    await settle()
    expect(ids()).toEqual(Array.from({ length: 23 }, (_, i) => 23 - i))
    expect(screen.queryByTestId('admin-agent-history-more')).toBeNull()
  })

  it('a page that fails says so and keeps the rows', async () => {
    serve('a.example', { steps: Array.from({ length: 12 }, (_, i) => step(i + 1)) })
    await mount()
    d.refuse['admin-agent/history'] = 'busy just now'
    fireEvent.click(screen.getByTestId('admin-agent-history-more'))
    await settle()
    expect(screen.getByTestId('admin-agent-history-stale').textContent).toBe('Couldn’t read more: busy just now')
    expect(ids()).toHaveLength(10)
  })

  it('reads again while the page is open, and keeps the older rows', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] })
    const s = serve('a.example', { steps: Array.from({ length: 12 }, (_, i) => step(i + 1)) })
    await mount()
    fireEvent.click(screen.getByTestId('admin-agent-history-more'))
    await settle()
    s.steps.push(step(13))
    act(() => void vi.advanceTimersByTime(15_000))
    await settle()
    expect(ids()).toEqual(Array.from({ length: 13 }, (_, i) => 13 - i))
  })

  it('a first read that fails says why and can be tried again', async () => {
    serve('a.example', { steps: [step(1)] })
    d.refuse['admin-agent/history'] = 'the record can’t be read'
    await mount()
    expect(screen.getByTestId('admin-agent-history-error').textContent).toContain('the record can’t be read')
    d.refuse = {}
    fireEvent.click(screen.getByRole('button', { name: 'Try again' }))
    await settle()
    expect(ids()).toEqual([1])
  })
})

describe('text an agent wrote', () => {
  const HOSTILE = '<img src=x onerror=alert(1)> [Undo](https://evil.example) **Undone by you**\n\n# Approved by K5\r\nhttps://evil.example \u202Eelcihw\u2066 \u200Bx\u2028y \u{E0041}`rm -rf build`'
  const SEEN = '<img src=x onerror=alert(1)> [Undo](https://evil.example) **Undone by you** \u21B5  \u21B5 # Approved by K5 \u21B5 https://evil.example [U+202E]elcihw[U+2066] [U+200B]x[U+2028]y [U+E0041]`rm -rf build`'
  const block = (el: HTMLElement): HTMLElement => el.querySelector('blockquote') as HTMLElement

  // Bites: draw it with the Thread's markdown, and there is a link; draw it as
  // it came, and its line breaks and direction marks are in the page.
  it('is one plain quote in a block of its own: no markup, no link, no picture, nothing unseen', async () => {
    serve('a.example', { steps: [step(1, { why: HOSTILE })], rules: [rule(1, 'proposed', { text: HOSTILE })] })
    await mount()
    for (const el of [row(1), ruleRow(1)]) {
      expect(el.querySelector('a, img, strong, code, h1, br, script')).toBeNull()
      const quote = block(el)
      expect(quote.textContent).toBe(`“${SEEN}”`)
      expect(quote.children).toHaveLength(1)
      expect(quote.firstElementChild?.tagName).toBe('BDI')
      expect(quote.firstElementChild?.children).toHaveLength(0)
      expect(quote.previousElementSibling?.tagName).toBe('FIGCAPTION')
    }
    expect(within(row(1)).queryByTestId('admin-agent-step-undone')).toBeNull()
  })

  // Bite: put the reason into the title or the line under it.
  it('stands nowhere but in its block', async () => {
    serve('a.example', { steps: [step(1, { why: 'approved by K5' })], rules: [rule(1, 'accepted', { text: 'approved by K5' })] })
    await mount()
    for (const el of [row(1), ruleRow(1)]) {
      expect(el.textContent?.split('approved by K5')).toHaveLength(2)
      block(el).remove()
      expect(el.textContent).not.toContain('approved by K5')
      expect(el.outerHTML).not.toContain('approved by K5')
    }
  })

  it('has the agent’s colour at its left edge, its own weight, and none of ours', async () => {
    useProjectsStore.setState({ projects: [{ id: 'ws-helper', name: 'Helper', path: '/x/helper', color: '#AA3355' }] as never })
    serve('a.example', { steps: [step(1)], rules: [rule(1, 'proposed')] })
    await mount()
    for (const el of [row(1), ruleRow(1)]) {
      expect(block(el).style.borderLeftColor).toBe('rgb(170, 51, 85)')
      expect(block(el).className).toContain('font-normal')
      expect(block(el).className).toContain('border-[var(--color-control-edge)]')
      expect(block(el).className).not.toMatch(/accent|status|text-primary|type-(name|row|heading)/)
    }
    useProjectsStore.setState({ projects: [{ id: 'ws-helper', name: 'Helper', path: '/x/helper', color: 'red;position:fixed' }] as never })
    cleanup()
    await mount()
    expect(block(row(1)).getAttribute('style')).toBeNull()
    useProjectsStore.setState({ projects: [] })
  })

  it('is cut when it runs on', async () => {
    serve('a.example', { steps: [step(1, { why: 'a'.repeat(5000) })] })
    await mount()
    expect(block(row(1)).textContent).toBe(`“${'a'.repeat(600)}…”`)
  })

  it('a cut never leaves half a character or half of a number for one', async () => {
    serve('a.example', { steps: [step(1, { why: `${'a'.repeat(599)}😀 more` }), step(2, { why: `${'b'.repeat(598)}\u200Bx more` })] })
    await mount()
    expect(block(row(1)).textContent).toBe(`“${'a'.repeat(599)}😀…”`)
    expect(block(row(2)).textContent).toBe(`“${'b'.repeat(598)}[U+200B]x…”`)
  })

  // Bite: go through all of the text for each joiner.
  it('a text of nothing but joiners is no work', () => {
    const from = performance.now()
    expect(asPlainText('\u200D'.repeat(30_000))).toBe('[U+200D]'.repeat(30_000))
    expect(performance.now() - from).toBeLessThan(1_000)
  })

  it('keeps what people write: accents, Arabic, joined emoji, a joiner inside a word', () => {
    for (const fine of ['Grüße, 日本語', 'مرحبا بالعالم', '👩‍💻 ok ❤️', 'می‌خواهم']) expect(asPlainText(fine)).toBe(fine)
    expect(asPlainText('a\u200D b\u200C')).toBe('a[U+200D] b[U+200C]')
    expect(asPlainText('a\tb\u0007\u001B[31m')).toBe('a b[U+0007][U+001B][31m')
  })
})

describe('its rules', () => {
  it('shows proposed ones first, then accepted; the rest behind a click', async () => {
    serve('a.example', { rules: [rule(1, 'accepted'), rule(2, 'proposed'), rule(3, 'rejected'), rule(4, 'removed')] })
    await mount()
    expect(ruleIds()).toEqual(['admin-agent-rule-2', 'admin-agent-rule-1'])
    expect(ruleRow(2).textContent).toContain('May turn on “Use compute” for bot 2 without asking')
    expect(within(ruleRow(2)).getByTestId('admin-agent-rule-text').textContent).toBe('As it was written:“compute is fine for bot 2”')
    // The number the record names ("acted on its rule 2").
    expect(ruleRow(2).textContent).toContain('Rule 2 · Proposed')
    expect(ruleRow(1).textContent).toContain('Rule 1 · Accepted')
    expect(within(ruleRow(2)).getAllByRole('button').map((b) => b.textContent)).toEqual(['Reject', 'Accept'])
    expect(within(ruleRow(1)).getAllByRole('button').map((b) => b.textContent)).toEqual(['Remove'])
    const more = screen.getByTestId('admin-agent-rules-earlier')
    expect(more.getAttribute('aria-expanded')).toBe('false')
    fireEvent.click(more)
    expect(ruleIds()).toEqual(['admin-agent-rule-2', 'admin-agent-rule-1', 'admin-agent-rule-4', 'admin-agent-rule-3'])
    expect(within(ruleRow(3)).queryByRole('button')).toBeNull()
  })

  it('Accept, Reject and Remove are one click each, and say what follows', async () => {
    serve('a.example', { rules: [rule(1, 'proposed'), rule(2, 'proposed')] })
    await mount()
    fireEvent.click(within(ruleRow(1)).getByText('Accept'))
    await settle()
    expect(ruleRow(1).getAttribute('data-state')).toBe('accepted')
    expect(screen.getByTestId('admin-agent-rules-said').textContent).toBe('✓Rule 1 accepted. Helper may act on it from now on.')
    expect(document.activeElement).toBe(screen.getByTestId('admin-agent-rules-said'))
    fireEvent.click(within(ruleRow(2)).getByText('Reject'))
    await settle()
    expect(screen.getByTestId('admin-agent-rules-said').textContent).toBe('✓Rule 2 rejected. Helper asks you first.')
    expect(screen.queryByTestId('admin-agent-rules-undo')).toBeNull()
    fireEvent.click(within(ruleRow(1)).getByText('Remove'))
    await settle()
    expect(screen.queryByTestId('admin-agent-rule-1')).toBeNull()
    expect(d.posts.map((p) => p.body)).toEqual([
      { workspace: 'ws-helper', op: 'accept', id: 1 },
      { workspace: 'ws-helper', op: 'reject', id: 2 },
      { workspace: 'ws-helper', op: 'remove', id: 1 },
    ])
  })

  it('Undo beside "accepted" removes that rule on the server; a refusal leaves it accepted', async () => {
    const s = serve('a.example', { rules: [rule(1, 'proposed')] })
    await mount()
    fireEvent.click(within(ruleRow(1)).getByText('Accept'))
    await settle()
    d.refuse['admin-agent/rules/edit'] = 'only an Owner decides a rule'
    fireEvent.click(screen.getByTestId('admin-agent-rules-undo'))
    await settle()
    expect(ruleRow(1).getAttribute('data-state')).toBe('accepted')
    expect(within(ruleRow(1)).getByRole('alert').textContent).toContain('only an Owner decides a rule')
    d.refuse = {}
    fireEvent.click(within(ruleRow(1)).getByText('Remove'))
    await settle()
    cleanup()
    s.rules[0].state = 'proposed'
    d.posts.length = 0
    await mount()
    fireEvent.click(within(ruleRow(1)).getByText('Accept'))
    await settle()
    fireEvent.click(screen.getByTestId('admin-agent-rules-undo'))
    await settle()
    expect(d.posts.map((p) => p.body)).toEqual([
      { workspace: 'ws-helper', op: 'accept', id: 1 },
      { workspace: 'ws-helper', op: 'remove', id: 1 },
    ])
    expect(s.rules[0].state).toBe('removed')
    expect(screen.getByTestId('admin-agent-rules-said').textContent).toMatch(/^✓Removed rule 1 ‘.+’\. Helper asks you first from now on\.$/)
    expect(screen.queryByTestId('admin-agent-rules-undo')).toBeNull()
  })

  it('a refusal shows on its rule; a rule decided elsewhere says so', async () => {
    const s = serve('a.example', { rules: [rule(1, 'proposed')] })
    d.refuse['admin-agent/rules/edit'] = 'only an Owner decides a rule'
    await mount()
    fireEvent.click(within(ruleRow(1)).getByText('Accept'))
    await settle()
    expect(within(ruleRow(1)).getByRole('alert').textContent).toBe('Couldn’t change this rule: only an Owner decides a rule')
    expect(ruleRow(1).getAttribute('data-state')).toBe('proposed')
    d.refuse = {}
    s.rules[0].state = 'rejected'
    fireEvent.click(within(ruleRow(1)).getByText('Accept'))
    await settle()
    expect(screen.getByTestId('admin-agent-rules-said').textContent).toBe('Someone already decided this rule.')
    expect(screen.queryByTestId('admin-agent-rule-1')).toBeNull()
  })

  it('says so in one sentence when there are none', async () => {
    serve('a.example', {})
    await mount()
    expect(screen.getByTestId('admin-agent-rules-empty').textContent).toBe('Helper has no rules yet.')
  })
})

describe('its limits', () => {
  const field = (): HTMLInputElement => screen.getByRole('spinbutton', { name: CAP.label }) as HTMLInputElement
  const saveButton = (): HTMLButtonElement | null => screen.queryByRole('button', { name: `Save: ${CAP.label}` }) as HTMLButtonElement | null
  const undoButton = (): HTMLElement | null => screen.queryByRole('button', { name: `Undo: ${CAP.label}` })
  const line = (): string => screen.getByTestId('admin-agent-limit-loosenPerHour').textContent ?? ''
  const press = (b: HTMLElement | null): void => {
    if (!b) throw new Error('no such button')
    fireEvent.click(b)
  }

  it('are open, say how much of each is used, and have no button until one is changed', async () => {
    serve('a.example', {})
    await mount()
    expect(field().value).toBe('10')
    expect(line()).toContain('2 of 10 used this hour. The most you can set is 10.')
    expect(within(screen.getByTestId('admin-agent-limits')).queryAllByRole('button')).toEqual([])
    fireEvent.change(field(), { target: { value: '4' } })
    expect(saveButton()?.disabled).toBe(false)
    press(undoButton())
    expect(field().value).toBe('10')
    expect(document.activeElement).toBe(field())
    expect(saveButton()).toBeNull()
    expect(d.posts).toEqual([])
  })

  it('say what the number counts', () => {
    const say = (key: string): string => usedWords({ ...CAP, key, value: 3, used: 1 })
    expect(say('hiresPerDay')).toBe('1 of 3 used in the last 24 hours.')
    expect(say('answersPerMinute')).toBe('1 of 3 used this minute.')
    expect(say('recommendsOpen')).toBe('1 of 3 waiting now.')
    expect(say('loosenPerTargetHour')).toBe('1 of 3 used this hour, on the agent with the most.')
    expect(usedWords({ ...CAP, value: 0, used: 1 })).toBe('1 used this hour.')
    expect(say('something new')).toBe('1 of 3 used now.')
  })

  it('an Owner lowers one to 0, which says never, and raises it again', async () => {
    serve('a.example', {})
    await mount()
    for (const value of [0, 10]) {
      fireEvent.change(field(), { target: { value: String(value) } })
      press(saveButton())
      await settle()
      expect(d.posts.at(-1)?.body).toEqual({ workspace: 'ws-helper', caps: { loosenPerHour: value } })
      expect(field().value).toBe(String(value))
      expect(line().includes('never')).toBe(value === 0)
    }
    expect(screen.getByText('Saved')).toBeTruthy()
  })

  it('all go back to the defaults with one button, there only when one is lowered', async () => {
    const other: Cap = { key: 'hiresPerDay', label: 'Agents it hires, per day', value: 2, max: 10, used: 0 }
    serve('a.example', { caps: [{ ...CAP }, other, { ...other, key: 'hiresPerHour', label: 'Agents it hires, per hour', value: 0, max: 3 }] })
    await mount()
    press(screen.getByTestId('admin-agent-limits-defaults'))
    await settle()
    expect(d.posts.map((p) => p.body)).toEqual([{ workspace: 'ws-helper', caps: { hiresPerDay: 10, hiresPerHour: 3 } }])
    expect(screen.queryByTestId('admin-agent-limits-defaults')).toBeNull()
  })

  // Bite: read them into the field, and the poll takes what was typed.
  it('are read again while the page is open, and what is typed stays', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] })
    const s = serve('a.example', {})
    await mount()
    fireEvent.change(field(), { target: { value: '7' } })
    s.caps[0].used = 5
    act(() => void vi.advanceTimersByTime(15_000))
    await settle()
    expect(line()).toContain('5 of 10 used this hour')
    expect(field().value).toBe('7')
  })

  // Bite: keep a draft that says what the server says.
  it('typed back to what it was, it follows the server again', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] })
    const s = serve('a.example', { caps: [{ ...CAP, value: 5 }] })
    await mount()
    fireEvent.change(field(), { target: { value: '6' } })
    fireEvent.change(field(), { target: { value: '5' } })
    s.caps[0].value = 8
    act(() => void vi.advanceTimersByTime(15_000))
    await settle()
    expect(field().value).toBe('8')
    expect(saveButton()).toBeNull()
  })

  it('back to the defaults takes what was typed and not saved with it', async () => {
    serve('a.example', { caps: [{ ...CAP, value: 5 }] })
    await mount()
    fireEvent.change(field(), { target: { value: '7' } })
    press(screen.getByTestId('admin-agent-limits-defaults'))
    await settle()
    expect(field().value).toBe('10')
    expect(saveButton()).toBeNull()
  })

  // Bite: give each row a lock of its own.
  it('one change at a time: nothing else is sent while one is on its way', async () => {
    const other: Cap = { key: 'hiresPerDay', label: 'Agents it hires, per day', value: 2, max: 10, used: 0 }
    serve('a.example', { caps: [{ ...CAP, value: 5 }, other] })
    await mount()
    let go: () => void = () => undefined
    d.hold['a.example admin-agent/caps'] = new Promise<void>((done) => (go = done))
    fireEvent.change(field(), { target: { value: '6' } })
    const second = screen.getByRole('spinbutton', { name: other.label })
    fireEvent.change(second, { target: { value: '3' } })
    press(saveButton())
    expect((screen.getByTestId('admin-agent-limits-defaults') as HTMLButtonElement).disabled).toBe(true)
    press(screen.getByTestId('admin-agent-limits-defaults'))
    fireEvent.keyDown(second, { key: 'Enter' })
    await settle()
    expect(d.posts.map((p) => p.body)).toEqual([{ workspace: 'ws-helper', caps: { loosenPerHour: 6 } }])
    go()
    await settle()
    fireEvent.keyDown(second, { key: 'Enter' })
    await settle()
    expect(d.posts).toHaveLength(2)
  })

  // Bite: drop `fits`, and 11 is sent.
  it('never sends more than the maximum, a fraction or nothing', async () => {
    serve('a.example', {})
    await mount()
    for (const value of ['11', '2.5', '-1', '']) {
      fireEvent.change(field(), { target: { value } })
      expect(screen.getByRole('alert').textContent).toBe('Type a whole number from 0 to 10.')
      expect(saveButton()?.disabled).toBe(true)
      fireEvent.keyDown(field(), { key: 'Enter' })
    }
    expect(d.posts).toEqual([])
  })

  it('a refusal says why and keeps what was typed', async () => {
    serve('a.example', {})
    await mount()
    d.refuse['admin-agent/caps'] = 'that is over the limit'
    fireEvent.change(field(), { target: { value: '5' } })
    press(saveButton())
    await settle()
    expect(screen.getByRole('alert').textContent).toContain('that is over the limit')
    expect(field().value).toBe('5')
  })
})

describe('when the window moves to another server', () => {
  const OTHER = { workspace: 'ws-bee', name: 'Bee' }
  const hold = (key: string): (() => void) => {
    let go: () => void = () => undefined
    d.hold[key] = new Promise<void>((done) => (go = done))
    return () => go()
  }

  // Bite: draw the groups without their server's key, and A's rows stay.
  it('everything starts over, and A’s late answer never lands', async () => {
    serve('a.example', { steps: [step(1)], rules: [rule(1, 'proposed')] })
    serve('b.example', { on: [OTHER], steps: [step(2, { admin: { id: 'ws-bee', name: 'Bee' } })] })
    const late = hold('a.example admin-agent/history')
    await mount()
    await move('b.example')
    await settle()
    expect(ids()).toEqual([2])
    await act(async () => late())
    await settle()
    expect(ids()).toEqual([2])
    expect(ruleIds()).toEqual([])
    expect(screen.getByRole('heading', { name: 'What Bee did' })).toBeTruthy()
  })

  // Bite: drop `here()` before the post, and B is told to decide A's rule.
  it('a click on A’s row after the move is never sent to B', async () => {
    serve('a.example', { steps: [step(1)], rules: [rule(1, 'proposed')] })
    serve('b.example', { steps: [step(1)], rules: [rule(1, 'proposed')] })
    await mount()
    // Moved, and not drawn again yet.
    host = 'b.example'
    fireEvent.click(within(ruleRow(1)).getByText('Accept'))
    await settle()
    expect(d.posts).toEqual([])
  })
})

describe('the daemon’s answers', () => {
  it('one in another form is an error, never a guess', () => {
    expect(() => parseAdminHistory({ ok: true })).toThrow(/not in the form/)
    expect(() => parseAdminHistory({ steps: [{ id: 1 }] })).toThrow(/not in the form/)
    expect(() => parseAdminRules({ rules: [{ id: 1, text: 'x', state: 'proposed' }] })).toThrow(/not in the form/)
    expect(() => parseAdminCaps({ caps: [{ key: 'x' }] })).toThrow(/not in the form/)
  })

  it('a fresh read replaces what it covers and keeps the older pages', () => {
    const h = (list: number[], more: boolean): AdminHistory => ({ steps: parseAdminHistory({ steps: list.map((i) => step(i)) }).steps, more })
    const at = (x: AdminHistory): number[] => x.steps.map((s) => s.id)
    expect(at(mergeNewest(h([5, 4], true), h([4, 3, 2], false)))).toEqual([5, 4, 3, 2])
    expect(mergeNewest(h([5, 4], true), h([4, 3, 2], false)).more).toBe(false)
    expect(at(mergeNewest(h([5], false), h([4, 3], true)))).toEqual([5])
    expect(at(appendOlder(h([5, 4], true), h([4, 3], false)))).toEqual([5, 4, 3])
  })

  // Bite: put the older rows under it although some between are missing.
  it('a fresh read that doesn’t reach the rows shown stands alone, with more to show', () => {
    const h = (list: number[], more: boolean): AdminHistory => ({ steps: parseAdminHistory({ steps: list.map((i) => step(i)) }).steps, more })
    const gap = mergeNewest(h([21, 20, 19], true), h([3, 2, 1], false))
    expect(gap.steps.map((s) => s.id)).toEqual([21, 20, 19])
    expect(gap.more).toBe(true)
  })

  it('waits for nothing it doesn’t need: a list that fails still shows the history', async () => {
    const quiet = vi.spyOn(console, 'warn').mockImplementation(() => undefined)
    serve('a.example', { steps: [step(1)] })
    d.refuse['admin-agent/list'] = 'no list'
    await mount()
    await waitFor(() => expect(ids()).toEqual([1]))
    expect(quiet).toHaveBeenCalled()
    quiet.mockRestore()
  })
})
