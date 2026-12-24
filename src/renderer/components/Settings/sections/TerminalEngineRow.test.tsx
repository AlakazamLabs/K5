// @vitest-environment jsdom
// "New terminal engine" (Settings → Terminal → Engine):
//   - its state is GET terminal/engine (`on`, `canChange`), never a guess;
//   - the owner or an admin flips it with POST terminal/engine/set?on=…, and
//     the row shows what the server answered;
//   - anyone else sees it read-only and sends nothing;
//   - a server without the route (404), a refused read (403) or a build
//     without the new engine (`available: false`): nothing;
//   - a refused write says why and leaves the switch as the server has it.
import { afterEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/daemon-reconnect', () => ({ onDaemonConnected: vi.fn() }))

type Engine = { on: boolean; canChange: boolean; note?: string; available?: boolean; identityNote?: string | null }

const cli = vi.hoisted(() => ({
  engine: { on: false, canChange: true } as Engine,
  readError: null as unknown,
  posts: [] as { route: string; params: Record<string, unknown> }[],
  answer: null as ((params: Record<string, unknown>) => unknown) | null,
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_s: unknown, route: string) => {
    if (route !== 'terminal/engine') throw new Error(`unexpected GET ${route}`)
    if (cli.readError) throw cli.readError
    return cli.engine
  }),
  daemonCliPostQuery: vi.fn(async (_s: unknown, route: string, params: Record<string, unknown>) => {
    cli.posts.push({ route, params })
    if (!cli.answer) throw new Error(`unexpected POST ${route}`)
    return cli.answer(params)
  }),
  isHostSwitchedError: () => false,
}))

import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import {
  TERMINAL_ENGINE_HINT,
  TERMINAL_ENGINE_LABEL,
  TERMINAL_ENGINE_MANAGERS_ONLY,
  TERMINAL_ENGINE_MANIFEST,
  TerminalEngineRow,
  useTerminalEngineShown,
} from './TerminalEngineRow'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { PRODUCT_NAME } from '@/lib/brand'
import type { ServerScope } from '@/kessel/server-scope'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const scope = {} as ServerScope

function toggle(): HTMLElement {
  return screen.getByRole('switch', { name: TERMINAL_ENGINE_LABEL })
}

afterEach(() => {
  cleanup()
  cli.engine = { on: false, canChange: true }
  cli.readError = null
  cli.posts = []
  cli.answer = null
})

describe('New terminal engine', () => {
  it('reads the server: off, with the one plain sentence', async () => {
    render(<TerminalEngineRow scope={scope} />)
    await waitFor(() => expect(toggle()).toBeTruthy())
    expect(toggle().getAttribute('aria-checked')).toBe('false')
    expect(TERMINAL_ENGINE_HINT).toBe(`New terminals use the new engine; running ones keep theirs. ${PRODUCT_NAME} Agent sessions keep the current engine for now.`)
    expect(screen.getByText(TERMINAL_ENGINE_HINT)).toBeTruthy()
    expect(screen.queryByText(TERMINAL_ENGINE_MANAGERS_ONLY)).toBeNull()
    expect(cli.posts).toEqual([])
  })

  it('shows the server line when its workspace terminals keep the current engine, and keeps it across a flip', async () => {
    const line = 'On this server, terminals in a workspace keep the current engine for now: it gives each agent its own identity.'
    cli.engine = { on: false, canChange: true, identityNote: line }
    cli.answer = (params) => ({ on: params.on === true, canChange: true, changed: true, identityNote: line })
    render(<TerminalEngineRow scope={scope} />)
    await waitFor(() => expect(screen.getByTestId('terminal-engine-identity-note').textContent).toBe(line))
    expect(screen.getByText(TERMINAL_ENGINE_HINT)).toBeTruthy()
    await act(async () => void fireEvent.click(toggle()))
    await waitFor(() => expect(toggle().getAttribute('aria-checked')).toBe('true'))
    expect(screen.getByTestId('terminal-engine-identity-note').textContent).toBe(line)
  })

  for (const none of [null, '', undefined]) {
    it(`no server line (${JSON.stringify(none)}): only the hint`, async () => {
      cli.engine = { on: false, canChange: true, identityNote: none }
      render(<TerminalEngineRow scope={scope} />)
      await waitFor(() => expect(toggle()).toBeTruthy())
      expect(screen.queryByTestId('terminal-engine-identity-note')).toBeNull()
    })
  }

  it('the owner or an admin turns it on: one write, the server answer shown', async () => {
    cli.answer = (params) => ({ on: params.on === true, canChange: true, changed: true })
    render(<TerminalEngineRow scope={scope} />)
    await waitFor(() => expect(toggle()).toBeTruthy())
    await act(async () => void fireEvent.click(toggle()))
    expect(cli.posts).toEqual([{ route: 'terminal/engine/set', params: { on: true } }])
    await waitFor(() => expect(toggle().getAttribute('aria-checked')).toBe('true'))
  })

  it('and off again', async () => {
    cli.engine = { on: true, canChange: true }
    cli.answer = (params) => ({ on: params.on === true, canChange: true, changed: true })
    render(<TerminalEngineRow scope={scope} />)
    await waitFor(() => expect(toggle().getAttribute('aria-checked')).toBe('true'))
    await act(async () => void fireEvent.click(toggle()))
    expect(cli.posts).toEqual([{ route: 'terminal/engine/set', params: { on: false } }])
    await waitFor(() => expect(toggle().getAttribute('aria-checked')).toBe('false'))
  })

  it('anyone else sees it read-only and sends nothing', async () => {
    cli.engine = { on: true, canChange: false }
    render(<TerminalEngineRow scope={scope} />)
    await waitFor(() => expect(screen.getByText(TERMINAL_ENGINE_MANAGERS_ONLY)).toBeTruthy())
    expect(toggle().getAttribute('aria-checked')).toBe('true')
    expect(toggle().hasAttribute('disabled') || toggle().getAttribute('aria-disabled') === 'true').toBe(true)
    act(() => void fireEvent.click(toggle()))
    expect(cli.posts).toEqual([])
  })

  it('a refused write says why and keeps the server value', async () => {
    cli.answer = () => {
      throw new DaemonHttpError('raw', 403, null, null, { error: 'Only the owner or an admin of this server can change the terminal engine.' })
    }
    render(<TerminalEngineRow scope={scope} />)
    await waitFor(() => expect(toggle()).toBeTruthy())
    await act(async () => void fireEvent.click(toggle()))
    await waitFor(() => expect(screen.getByText(/can change the terminal engine/)).toBeTruthy())
    expect(toggle().getAttribute('aria-checked')).toBe('false')
  })

  for (const [what, set] of [
    ['an older server (404)', () => (cli.readError = new DaemonHttpError('raw', 404, null, null, null))],
    ['a refused read (403)', () => (cli.readError = new DaemonHttpError('raw', 403, null, null, null))],
    ['an answer that is not one', () => (cli.engine = { on: 'yes' } as unknown as Engine)],
    ['a read that fails (a server still starting)', () => (cli.readError = new DaemonHttpError('raw', 503, null, null, null))],
    ['a build without the new engine', () => (cli.engine = { on: false, canChange: false, available: false } as Engine)],
  ] as const) {
    it(`shows nothing for ${what}`, async () => {
      set()
      const { container } = render(<TerminalEngineRow scope={scope} />)
      await act(async () => undefined)
      await act(async () => undefined)
      expect(container.innerHTML).toBe('')
    })
  }

  it('useTerminalEngineShown: true only where the server shows the switch', async () => {
    let seen: boolean[] = []
    function Probe(): null {
      seen.push(useTerminalEngineShown())
      return null
    }
    cli.engine = { on: false, canChange: true, available: false } as Engine
    render(<Probe />)
    await act(async () => undefined)
    await act(async () => undefined)
    expect(seen.at(-1)).toBe(false)
    cleanup()
    seen = []
    cli.engine = { on: false, canChange: true }
    render(<Probe />)
    await waitFor(() => expect(seen.at(-1)).toBe(true))
  })

  it('is in the settings search under Terminal → Engine', () => {
    expect(TERMINAL_ENGINE_MANIFEST).toEqual([
      expect.objectContaining({ id: 'terminal.engine', section: 'terminal', group: 'Engine', label: 'New terminal engine' }),
    ])
  })
})
