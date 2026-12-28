// @vitest-environment jsdom
//
// The "Needs you" triangle and window, with the shared dialog and the real
// list: how it opens, the gate (when the terminal takes input, and what a
// key pressed right then reaches), Esc in the terminal and in the list, the
// × and a press outside, ↑ and ↓, "Answered", access or login gone, another
// login, a stuck sidecar's name, a question this login can't open. The
// agent's view stands in for the Projects page's (it has its own tests): a
// terminal that hears only what the gate lets through.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import type { StoreApi } from 'zustand'

const h = vi.hoisted(() => ({
  roster: [] as Array<Record<string, unknown>>,
  keys: {} as Record<string, string[]>,
  props: {} as Record<string, Record<string, unknown>>,
  delay: 0,
  notRunning: false,
  /** What the second look at a not-running session says (an Error: it fails). */
  lookup: { sessionAlive: false, sessionId: null } as { sessionAlive: boolean; sessionId: string | null } | Error,
}))
vi.mock('@/lib/daemon-cli', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => {
    if (route !== 'sessions/lookup-by-agent') throw new Error('offline in tests')
    if (h.lookup instanceof Error) throw h.lookup
    return h.lookup
  }),
}))
vi.mock('@/lib/browser-overlay', () => ({ useBrowserOverlay: () => {} }))
vi.mock('@/lib/needs-you/stalled-agents', async () => {
  const { create } = await import('zustand')
  const store = create<{ list: unknown[] }>(() => ({ list: [] }))
  return { useStalledAgents: () => store((s) => s.list), __store: store }
})
vi.mock('@/components/Projects/AgentTileFrame', async () => {
  const { useEffect, useRef, useState } = await import('react')
  // A stand-in for the agent's view: a terminal that hears only what its
  // gate lets through (TerminalPane `takesInput`, read on every key), a view
  // picker, and the props the window hands it.
  function Frame(p: {
    title: string
    session: { name: string | null } | null
    notRunning?: React.ReactNode
    view: string
    onView: (v: string, how?: 'pointer' | 'keyboard') => void
    takesInput?: boolean
    composeBars?: boolean
    terminalComposeBar?: boolean
    syncSizeOnShow?: boolean
    claimOn?: number
  }): React.JSX.Element {
    const { title, session, notRunning } = p
    const gate = useRef(p.takesInput !== false)
    gate.current = p.takesInput !== false
    h.props[title] = { composeBars: p.composeBars, terminalComposeBar: p.terminalComposeBar, syncSizeOnShow: p.syncSizeOnShow, takesInput: p.takesInput, claimOn: p.claimOn }
    const [there, setThere] = useState(h.delay === 0)
    useEffect(() => {
      if (there) return
      const t = setTimeout(() => setThere(true), h.delay)
      return () => clearTimeout(t)
    }, [there])
    // What a browser does by itself: a box that turns inert drops the cursor.
    useEffect(() => {
      const at = document.activeElement
      if (p.takesInput === false && at instanceof HTMLElement && at.closest('[inert]')) at.blur()
    }, [p.takesInput])
    const hear = (what: string): void => {
      if (gate.current) (h.keys[title] ??= []).push(what)
    }
    return (
      <div data-testid="agent-view">
        <span data-testid="agent-title">{session?.name ? `${title} · ${session.name}` : title}</span>
        {/* As the picker and its folded menu report it: a click with a press behind it, or the keyboard. */}
        <button type="button" data-testid="pick-thread" onClick={(e) => p.onView('thread', e.detail > 0 ? 'pointer' : 'keyboard')}>Thread</button>
        <button type="button" data-testid="pick-terminal" onClick={(e) => p.onView('terminal', e.detail > 0 ? 'pointer' : 'keyboard')}>Terminal</button>
        {h.notRunning ? notRunning : there && p.view === 'terminal' ? (
          // As the pane draws it with pictureWhenShut: shut, the box is
          // inert under a clear layer beside it.
          <div data-terminal-picture="">
            <div data-terminal-container="" inert={p.takesInput === false}>
              <textarea data-testid={`terminal-${title}`} onKeyDown={(e) => hear(e.key)} onPaste={() => hear('paste')} />
            </div>
            {p.takesInput === false && <div data-testid={`layer-${title}`} data-terminal-shut-layer="" />}
          </div>
        ) : null}
      </div>
    )
  }
  return { AgentTileFrame: Frame }
})
vi.mock('@/components/Room/PrimaryRoom', () => ({ PrimaryRoom: ({ children }: { children: React.ReactNode }) => <>{children}</> }))
vi.mock('@/components/Room/RoomContext', () => ({ useRoom: () => ({ scope: { id: 'primary' } }), useOptionalRoom: () => null }))
vi.mock('@/stores/session-roster', () => ({
  attachSessionRoster: () => () => {},
  useSessionRoster: (_s: unknown, id: string | null) => ({ loaded: true, rows: id ? h.roster : [], ended: [], sidecars: null, error: null }),
}))
vi.mock('@/lib/page-selection', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/page-selection')>()),
  openOnAgentsPage: vi.fn(),
}))
vi.mock('@/components/Sidebar/ProjectAvatar', () => ({ default: () => <span data-testid="avatar" /> }))

import * as stalled from '@/lib/needs-you/stalled-agents'
import type { StalledAgent } from '@/lib/needs-you/stalled-agents'
import { NeedsYouWindow } from './NeedsYouWindow'
import { NeedsYouInBar } from './NeedsYouInBar'
import { closeNeedsYou, openNeedsYou, useNeedsYouWindowStore, windowLogin } from './needs-you-window-store'
import { KEY_PAUSE_MS, MOUSE_PAUSE_MS, NOT_OPENED_RECHECK_MS } from './NeedsYouWindow'
import { useSettingsStore } from '@/stores/settings'
import { openOnAgentsPage } from '@/lib/page-selection'
import { useConnectHostStore } from '@/stores/connect-host'
import { DialogFrame } from '@/components/ui'
import { useProjectsStore } from '@/stores/projects'
import { activeHomeHostKey } from '@/lib/home-address'

const list = (stalled as unknown as { __store: StoreApi<{ list: unknown[] }> }).__store
const HOST = activeHomeHostKey('local')
const agent = (id: string, rest: Partial<StalledAgent> = {}): StalledAgent => ({
  key: `${HOST}|p-${id}`, hostKey: HOST, projectId: `p-${id}`, name: id, path: `/home/alex/projects/${id}`, serverLabel: 'Studio',
  avatar: { color: '#3b82f6', iconUrl: null, address: null }, homeGroup: null, since: null, on: 'permission', session: null, ...rest,
})
const WEBSITE = agent('website'), SUPPORT = agent('support', { on: 'question' }), DOCS = agent('docs', { on: null })
const setList = (a: StalledAgent[]): void => {
  act(() => {
    list.setState({ list: a })
  })
}
const setProjects = (ids: string[]): void => {
  act(() => {
    useProjectsStore.setState({ projects: ids.map((id) => ({ id, name: id, path: `/home/alex/projects/${id}` })) as never })
  })
}
const rowKeys = (): string[] => [...document.querySelectorAll('[data-ny-row]')].map((r) => r.getAttribute('data-ny-row')!.split('|')[1])
const flush = async (ms = 250): Promise<void> => {
  await act(async () => {
    await new Promise((r) => setTimeout(r, ms))
  })
}

function App(): React.JSX.Element {
  return (
    <>
      <NeedsYouInBar home />
      <NeedsYouWindow />
    </>
  )
}

beforeEach(() => {
  // The window is in front, wherever the cursor is (jsdom says no once it is
  // on nothing).
  Object.defineProperty(document, 'hasFocus', { configurable: true, value: () => true })
  // Nothing here goes over the network.
  vi.stubGlobal('fetch', vi.fn(async () => {
    throw new Error('offline in tests')
  }))
  useConnectHostStore.setState({ activeHost: 'local', hosts: [], sessionEpoch: 0 } as never)
  setProjects(['p-website', 'p-support', 'p-docs'])
  h.roster = []
  h.keys = {}
  h.props = {}
  h.delay = 0
  useNeedsYouWindowStore.setState({ notOpened: new Map() })
  h.notRunning = false
  h.lookup = { sessionAlive: false, sessionId: null }
})
afterEach(() => {
  Reflect.deleteProperty(document, 'hasFocus')
  vi.unstubAllGlobals()
  act(() => closeNeedsYou())
  cleanup()
  list.setState({ list: [] })
})

/** Opened with the pointer (a click with a press behind it), or from the
 *  keyboard (Enter on the triangle: a click with none). */
async function open(by: 'pointer' | 'keyboard' = 'pointer'): Promise<HTMLElement> {
  const t = screen.getByRole('button', { name: / needs? you: / })
  t.focus()
  fireEvent.click(t, { detail: by === 'pointer' ? 1 : 0 })
  await flush()
  return t
}
/** A key pressed now, where the cursor is: down and up. */
const press = (key: string, repeat = false): void => {
  const at = document.activeElement ?? document.body
  fireEvent.keyDown(at, { key, repeat })
  fireEvent.keyUp(at, { key })
}
const rowButton = (id: string): HTMLElement => document.querySelector<HTMLElement>(`[data-ny-row$="|${id}"] button`)!

/** Opened, and nothing waited out. */
async function openNow(by: 'pointer' | 'keyboard' = 'pointer'): Promise<HTMLElement> {
  const t = screen.getByRole('button', { name: / needs? you: / })
  t.focus()
  fireEvent.click(t, { detail: by === 'pointer' ? 1 : 0 })
  await flush(0)
  return t
}
const term = (id: string): HTMLElement => screen.getByTestId(`terminal-${id}`)
/** Typed into the terminal, whatever holds the cursor (the gate decides). */
const typeInto = (id: string, key: string): void => {
  fireEvent.keyDown(term(id), { key })
}
const heard = (id: string): string[] => h.keys[id] ?? []
const clickRow = (id: string): void => {
  fireEvent.pointerDown(rowButton(id), { button: 0 })
  fireEvent.click(rowButton(id), { detail: 1 })
}
const clickIn = (el: HTMLElement, init: Record<string, unknown> = {}): void => {
  fireEvent.pointerDown(el, { button: 0, ...init })
  fireEvent.click(el, { detail: 1, button: 0, ...init })
}
const line = (): string | null => document.querySelector('[data-ny-gate-line]')?.getAttribute('data-ny-gate-line') ?? null
const focusedRow = (): string | null => document.activeElement?.closest('[data-ny-row]')?.getAttribute('data-ny-row')?.split('|')[1] ?? null

describe('the "Needs you" triangle', () => {
  it('guard: nobody waiting: nothing in the bar; then its name says how many and who', () => {
    render(<App />)
    expect(document.querySelector('[data-ny-triangle]')).toBeNull()
    expect(document.querySelector('[data-top-bar-pipe]')).toBeNull()
    setList([WEBSITE, SUPPORT, DOCS])
    const t = screen.getByRole('button', { name: '3 agents need you: website, support, docs' })
    expect(t.textContent).toContain('3')
  })

  it('guard: not drawn where the window isn\'t (a Focus, Ticket or Call window)', () => {
    setList([WEBSITE])
    render(<NeedsYouInBar home />)
    expect(document.querySelector('[data-ny-triangle]')).toBeNull()
  })
})

describe('the "Needs you" window', () => {
  it('guard: opens on the triangle, in the list\'s order, the first agent shown, the cursor in its terminal', async () => {
    setList([WEBSITE, SUPPORT, DOCS])
    render(<App />)
    await open()
    expect(screen.getByRole('dialog')).toBeTruthy()
    expect(rowKeys()).toEqual(['p-website', 'p-support', 'p-docs'])
    expect(screen.getByTestId('agent-title').textContent).toBe('website')
    expect(document.activeElement).toBe(term('website'))
  })

  it('guard: for reading here: no message box anywhere; the session isn\'t sized to the window until the gate first opens', async () => {
    setList([WEBSITE])
    render(<App />)
    await openNow('keyboard')
    expect(h.props.website).toMatchObject({ composeBars: false, terminalComposeBar: false, syncSizeOnShow: false, takesInput: false })
    await flush(KEY_PAUSE_MS + 100) // the opening Enter counts: another one right after it chooses nothing
    press('Enter')
    await flush(KEY_PAUSE_MS + 100)
    expect(h.props.website).toMatchObject({ composeBars: false, syncSizeOnShow: true, takesInput: true })
  })

  it('guard: the second line says what it waits for; "Waiting for you" only when the server doesn\'t say', async () => {
    setList([WEBSITE, SUPPORT, DOCS])
    render(<App />)
    await open()
    const text = (k: string): string => document.querySelector(`[data-ny-row$="|${k}"]`)!.textContent ?? ''
    expect(text('p-website')).toContain('Waiting for your permission')
    expect(text('p-support')).toContain('Waiting for your answer')
    expect(text('p-docs')).toContain('Waiting for you')
  })

  it('guard: Esc in the terminal is the agent\'s; Esc in the list closes the window and the cursor goes back to the triangle', async () => {
    setList([WEBSITE, SUPPORT])
    render(<App />)
    const t = await open()
    typeInto('website', 'Escape')
    expect(heard('website')).toEqual(['Escape'])
    expect(screen.queryByRole('dialog')).not.toBeNull()
    const row = rowButton('p-support')
    row.focus()
    fireEvent.keyDown(row, { key: 'Escape' })
    await flush(50)
    expect(screen.queryByRole('dialog')).toBeNull()
    expect(document.activeElement).toBe(t)
  })

  it('guard: the × and a press outside close it', async () => {
    setList([WEBSITE])
    render(<App />)
    await open()
    fireEvent.click(screen.getByRole('button', { name: /close/i }))
    expect(screen.queryByRole('dialog')).toBeNull()
    await open()
    fireEvent.pointerDown(document.body, { button: 0 })
    expect(screen.queryByRole('dialog')).toBeNull()
  })

  it('guard: answered while selected: "Answered" with no bar, until another is picked; answered elsewhere while not selected: gone at once', async () => {
    setList([WEBSITE, SUPPORT, DOCS])
    render(<App />)
    await open()
    setList([SUPPORT, DOCS])
    expect(rowKeys()).toEqual(['p-website', 'p-support', 'p-docs'])
    const answered = document.querySelector('[data-ny-row$="|p-website"]')!
    expect(answered.textContent).toContain('Answered')
    expect(answered.hasAttribute('data-ny-answered')).toBe(true)
    expect(answered.querySelector('[data-needs-you]')).toBeNull()
    expect(screen.getByRole('button', { name: / needs? you: / }).textContent).toContain('2')
    setList([SUPPORT])
    expect(rowKeys()).toEqual(['p-website', 'p-support'])
    clickRow('p-support')
    await flush()
    expect(rowKeys()).toEqual(['p-support'])
  })

  it('guard: nobody waiting any more: the window says so and stays until closed', async () => {
    setList([WEBSITE])
    render(<App />)
    await open()
    setList([])
    expect(screen.getByRole('status').textContent).toBe('Nobody needs you now.')
    expect(screen.queryByRole('dialog')).not.toBeNull()
  })

  it('guard: access taken away while it is open on the agent: row, number and view go at once', async () => {
    setList([WEBSITE, SUPPORT])
    render(<App />)
    await open()
    setProjects(['p-support'])
    setList([SUPPORT])
    expect(rowKeys()).toEqual(['p-support'])
    expect(screen.getByTestId('agent-title').textContent).toBe('support')
  })

  it('guard: the login gone while it is open: the window goes', async () => {
    setList([WEBSITE, SUPPORT])
    render(<App />)
    await open()
    act(() => useConnectHostStore.setState({ activeHost: { id: 'h', label: 'Studio', hostname: 'studio.example.invalid', port: 443, secure: true, token: '', remember: false, lastConnectedAt: null } } as never))
    expect(screen.queryByRole('dialog')).toBeNull()
    expect(screen.queryByTestId('agent-view')).toBeNull()
  })

  it('guard: another person signs in on the same server while it is open: everything of the first goes at once, and it stays closed', async () => {
    const host = (token: string) => ({ id: 'h', label: 'Studio', hostname: 'studio.example.invalid', port: 443, secure: true, token, remember: false, lastConnectedAt: null })
    act(() => useConnectHostStore.setState({ activeHost: host('tok-alice') } as never))
    const key = activeHomeHostKey(host('tok-alice') as never)
    const a = agent('website', { key: `${key}|p-website`, hostKey: key })
    setList([a])
    render(<App />)
    await open()
    expect(screen.queryByTestId('agent-view')).not.toBeNull()
    act(() => useConnectHostStore.setState({ activeHost: host('tok-bob') } as never))
    expect(screen.queryByRole('dialog')).toBeNull()
    expect(screen.queryByTestId('agent-view')).toBeNull()
    await flush(50)
    expect(screen.queryByRole('dialog')).toBeNull()
  })

  // The same person signing in again (sign-in with Enter, pressed again at once, the window open under that screen):
  // the window belongs to the login and its session epoch, so it closes, opens nothing, and the Enter reaches no row.
  for (const how of ['session ended, then signed in again', 'old token straight to a new one'] as const)
    it(`guard: the same person signs in again (${how}): the window closes, no gate opened, nothing chosen, an Enter after reaches nothing`, async () => {
      const host = (token: string) => ({ id: 'h', label: 'Studio', hostname: 'studio.example.invalid', port: 443, secure: true, token, username: 'alice', remember: false, lastConnectedAt: null })
      act(() => useConnectHostStore.setState({ hosts: [host('tok-1')], activeHost: host('tok-1') } as never))
      const key = activeHomeHostKey(host('tok-1') as never)
      const a = agent('website', { key: `${key}|p-website`, hostKey: key })
      setList([a])
      render(<App />)
      await openNow('keyboard')
      expect(screen.queryByRole('dialog')).not.toBeNull()
      const epoch = useConnectHostStore.getState().sessionEpoch
      const claims = h.props.website?.claimOn
      if (how === 'session ended, then signed in again') {
        act(() => useConnectHostStore.getState().setHostToken('h', ''))
        expect(screen.queryByRole('dialog')).toBeNull()
        act(() => useConnectHostStore.getState().setHostToken('h', 'tok-2', { signIn: true }))
      } else {
        act(() => useConnectHostStore.getState().setHostToken('h', 'tok-2', { signIn: true }))
        expect(useConnectHostStore.getState().sessionEpoch).toBe(epoch + 1)
      }
      // The same login (the same name), signed in anew.
      expect(windowLogin()).not.toBeNull()
      expect(screen.queryByRole('dialog')).toBeNull()
      expect(screen.queryByTestId('agent-view')).toBeNull()
      press('Enter')
      await flush(KEY_PAUSE_MS + 200)
      expect(screen.queryByRole('dialog')).toBeNull()
      expect(screen.queryByTestId('agent-view')).toBeNull()
      expect(useNeedsYouWindowStore.getState().open).toBe(false)
      // Nothing chosen: no claim asked for since, nothing heard.
      expect(h.props.website?.claimOn).toBe(claims)
      expect(heard('website')).toEqual([])
    })

  it('guard: the app mounting anew (another server or login) closes it: nothing opens by itself after', async () => {
    setList([WEBSITE])
    const first = render(<App />)
    await open()
    first.unmount()
    expect(useNeedsYouWindowStore.getState()).toMatchObject({ open: false, by: 'pointer', openedFor: null })
    render(<App />)
    await flush()
    expect(screen.queryByRole('dialog')).toBeNull()
  })

  it('guard: opening it takes the cursor from a terminal at once, before anything is drawn', () => {
    setList([WEBSITE])
    render(<App />)
    const behind = document.createElement('div')
    behind.setAttribute('data-terminal-container', '')
    const field = document.createElement('textarea')
    behind.appendChild(field)
    document.body.appendChild(behind)
    try {
      field.focus()
      expect(document.activeElement).toBe(field)
      openNeedsYou('pointer')
      expect(document.activeElement).not.toBe(field)
    } finally {
      behind.remove()
    }
  })

  it('guard: a stuck sidecar: its own terminal, the bar names it from the roster, else just the agent', async () => {
    const side = agent('website', { session: { agentName: 'p-website:sc:reviewer', name: null, sidecar: true } })
    setList([side])
    render(<App />)
    await open()
    expect(screen.getByTestId('agent-title').textContent).toBe('website')
    expect(document.body.textContent).not.toContain('p-website:sc:reviewer')
    cleanup()
    act(() => closeNeedsYou())
    h.roster = [{ agentName: 'p-website:sc:reviewer', handle: 'website/reviewer', role: 'sidecar' }]
    render(<App />)
    await open()
    expect(screen.getByTestId('agent-title').textContent).toBe('website · reviewer')
  })

  it('guard: a question this login can\'t open: says who can answer, no "asleep"; told twice, not "Waiting for you", not counted, no Open agent', async () => {
    h.notRunning = true
    h.lookup = { sessionAlive: false, sessionId: null }
    setList([WEBSITE, SUPPORT])
    render(<App />)
    await open()
    // Told once: still counted (a restart says it once too).
    expect(screen.getByLabelText('2 waiting')).toBeTruthy()
    await flush(NOT_OPENED_RECHECK_MS + 100)
    const view = screen.getByTestId('agent-view').textContent ?? ''
    expect(view).toContain('You can’t answer website from here')
    expect(view).toContain('Studio didn’t open this session for you. Someone on Studio who can use website has to answer it.')
    expect(screen.queryByText('Wake')).toBeNull()
    const row = document.querySelector('[data-ny-row$="|p-website"]')!
    expect(row.textContent).toContain('Not opened for you')
    // No bar (not even its own colour, which can be orange): like an answered row.
    expect(row.hasAttribute('data-ny-not-opened')).toBe(true)
    expect(row.textContent).not.toContain('Waiting for')
    expect(row.querySelector('[data-needs-you]')).toBeNull()
    expect(screen.getByLabelText('1 waiting')).toBeTruthy()
    expect(screen.getByRole('button', { name: '1 agent needs you: support' })).toBeTruthy()
    expect(screen.queryByRole('button', { name: 'Open agent' })).toBeNull()
  })

  it('guard: not running, then the second look fails: counted as waiting all the same', async () => {
    h.notRunning = true
    h.lookup = new Error('server restarting')
    setList([WEBSITE, SUPPORT])
    render(<App />)
    await open()
    await flush(NOT_OPENED_RECHECK_MS + 100)
    expect(screen.getByLabelText('2 waiting')).toBeTruthy()
    expect(document.querySelector('[data-ny-row$="|p-website"]')!.textContent).toContain('Waiting for')
  })

  it('guard: a mark "not opened for you" lapses: after five minutes, and when its session is found running', async () => {
    const { markNotOpened: mark, notOpenedKey: keyOf, clearNotOpenedFor: running, NOT_OPENED_MS } = await import('./needs-you-window-store')
    vi.useFakeTimers()
    try {
      mark(keyOf('L', 'a', 1))
      expect(useNeedsYouWindowStore.getState().notOpened.size).toBe(1)
      vi.advanceTimersByTime(NOT_OPENED_MS + 1)
      expect(useNeedsYouWindowStore.getState().notOpened.size).toBe(0)
      mark(keyOf('L', 'a', 2))
      running('L', 'a')
      expect(useNeedsYouWindowStore.getState().notOpened.size).toBe(0)
    } finally {
      vi.useRealTimers()
    }
  })

  it('guard: "Open agent" closes Settings with the window, and goes by the agent\'s id', async () => {
    setList([WEBSITE])
    render(<App />)
    await open()
    act(() => useSettingsStore.setState({ settingsOpen: true }))
    fireEvent.click(screen.getByRole('button', { name: 'Open agent' }))
    expect(screen.queryByRole('dialog')).toBeNull()
    expect(useSettingsStore.getState().settingsOpen).toBe(false)
    expect(openOnAgentsPage).toHaveBeenCalledWith('p-website')
  })
})

// The gate: a key the person pressed for something else must never reach a
// terminal with an open question (Enter there means "yes, run it").
describe('the "Needs you" window: the gate', () => {
  it('guard: a terminal behind the window never holds the cursor while it is open', async () => {
    setList([WEBSITE, SUPPORT])
    const behind = document.createElement('div')
    behind.setAttribute('data-terminal-container', '')
    const field = document.createElement('textarea')
    behind.appendChild(field)
    document.body.appendChild(behind)
    try {
      render(<App />)
      await open('keyboard')
      act(() => field.focus())
      await flush(20)
      expect(document.activeElement).not.toBe(field)
      expect(focusedRow()).toBe('p-website')
    } finally {
      behind.remove()
    }
  })

  it('guard: Enter again and again, and the shown agent goes under it: the next row is never chosen', async () => {
    setList([WEBSITE, SUPPORT])
    render(<App />)
    await open()
    for (let i = 0; i < 6; i++) {
      press('Enter')
      await flush(50)
    }
    setProjects(['p-support'])
    setList([SUPPORT])
    for (let i = 0; i < 10; i++) {
      press('Enter')
      await flush(50)
    }
    // Opened by the triangle's click, the first agent was chosen (by
    // design); the next one, shown because it went, never is.
    await flush(1100)
    expect(screen.getByTestId('agent-title').textContent).toBe('support')
    expect(line()).toBe('shut')
    expect(document.activeElement).not.toBe(term('support'))
    typeInto('support', '1')
    typeInto('support', 'y')
    expect(heard('support')).toEqual([])
  })

  it('guard: opened with a click: the first agent takes input only after the click\'s pause', async () => {
    setList([WEBSITE, SUPPORT])
    render(<App />)
    await openNow()
    typeInto('website', 'y')
    expect(heard('website')).toEqual([])
    await flush(MOUSE_PAUSE_MS + 60)
    typeInto('website', 'y')
    expect(heard('website')).toEqual(['y'])
    // The key typed during the wait ended it: the cursor stays out.
    expect(line()).toBe('shut')
  })

  it('guard: opened from the keyboard: the cursor on the row, the terminal shut and saying so; a held Enter goes nowhere; a let-go one opens it, after its pause', async () => {
    setList([WEBSITE, SUPPORT])
    render(<App />)
    await openNow('keyboard')
    await flush()
    expect(focusedRow()).toBe('p-website')
    expect(line()).toBe('shut')
    expect(document.querySelector('[data-ny-gate-line]')!.textContent).toBe('Click into the terminal to answer.')
    typeInto('website', 'Enter')
    fireEvent.keyDown(rowButton('p-website'), { key: 'Enter', repeat: true })
    fireEvent.keyUp(rowButton('p-website'), { key: 'Enter' })
    await flush(KEY_PAUSE_MS + 100)
    expect(document.activeElement).not.toBe(term('website'))
    typeInto('website', 'Enter')
    expect(heard('website')).toEqual([])
    // A pause with no Enter first: Enter again and again chooses nothing.
    await flush(KEY_PAUSE_MS + 50)
    rowButton('p-website').focus()
    press('Enter')
    await flush(150)
    // The pause first: the cursor rests on the agent's side, not the row.
    expect(document.activeElement?.hasAttribute('data-ny-agent')).toBe(true)
    expect(term('website').closest('[inert]')).not.toBeNull()
    await flush(KEY_PAUSE_MS + 150)
    expect(document.activeElement).toBe(term('website'))
    typeInto('website', 'Enter')
    expect(heard('website')).toEqual(['Enter'])
  })

  it('guard: every choice of the person\'s asks the terminal to claim its size; a reopening by itself doesn\'t', async () => {
    setList([WEBSITE])
    render(<App />)
    await open('keyboard')
    const before = h.props.website.claimOn as number
    clickRow('p-website')
    await flush()
    expect(h.props.website.claimOn).toBe(before + 1)
    setList([agent('website', { since: 4_000 })])
    await flush(KEY_PAUSE_MS + 100)
    expect(h.props.website.claimOn).toBe(before + 1)
    clickIn(screen.getByTestId('pick-thread'))
    await flush(20)
    clickIn(screen.getByTestId('pick-terminal'))
    await flush()
    expect(h.props.website.claimOn).toBe(before + 2)
  })

  it('guard: the line under the terminal says typing goes in only while the cursor is there', async () => {
    setList([WEBSITE])
    render(<App />)
    await open()
    expect(document.activeElement).toBe(term('website'))
    expect(line()).toBe('open')
    act(() => screen.getByRole('button', { name: /close/i }).focus())
    await flush(20)
    expect(line()).toBe('shut')
    expect(document.querySelector('[data-ny-gate-line]')!.textContent).toBe('Click into the terminal to answer.')
  })

  // On the guard's own clock: a busy computer's 450 ms are easily more than its pause.
  for (const gap of [50, 200, 450])
    it(`guard: opened from the keyboard, Enter again ${gap} ms later (and once more): the first row is not chosen`, async () => {
      vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'requestAnimationFrame', 'cancelAnimationFrame', 'performance', 'Date'] })
      try {
        const wait = (ms: number): Promise<void> => act(async () => void (await vi.advanceTimersByTimeAsync(ms)))
        setList([WEBSITE, SUPPORT])
        render(<App />)
        const t = screen.getByRole('button', { name: / needs? you: / })
        t.focus()
        fireEvent.click(t, { detail: 0 })
        await wait(gap)
        press('Enter')
        await wait(gap)
        press('Enter')
        await wait(1100)
        expect(line()).toBe('shut')
        typeInto('website', '1')
        typeInto('website', 'y')
        expect(heard('website')).toEqual([])
      } finally {
        vi.useRealTimers()
      }
    })

  it('guard: opened from the keyboard, Enter pressed every 50 ms for 2 s: nothing reaches a terminal', async () => {
    setList([WEBSITE, SUPPORT])
    render(<App />)
    await openNow('keyboard')
    const until = Date.now() + 2000
    while (Date.now() < until) {
      press('Enter')
      if (document.querySelector('[data-testid="terminal-website"]')) typeInto('website', 'Enter')
      await flush(50)
    }
    await flush(1100)
    expect(line()).toBe('shut')
    typeInto('website', '1')
    typeInto('website', 'y')
    expect(heard('website')).toEqual([])
    expect(heard('support')).toEqual([])
  })

  it('guard: ↑ and ↓ move through the list and never open; Space selects without opening', async () => {
    setList([WEBSITE, SUPPORT, DOCS])
    render(<App />)
    await open('keyboard')
    fireEvent.keyDown(rowButton('p-website'), { key: 'ArrowDown' })
    await flush()
    expect(screen.getByTestId('agent-title').textContent).toBe('support')
    expect(focusedRow()).toBe('p-support')
    typeInto('support', 'Enter')
    expect(heard('support')).toEqual([])
    fireEvent.click(rowButton('p-docs'), { detail: 0 })
    await flush()
    expect(screen.getByTestId('agent-title').textContent).toBe('docs')
    typeInto('docs', 'Enter')
    expect(heard('docs')).toEqual([])
  })

  it('guard: Tab to another row, then Enter: that row is chosen, not the selected one', async () => {
    setList([WEBSITE, SUPPORT])
    render(<App />)
    await open('keyboard')
    await flush(KEY_PAUSE_MS + 100)
    rowButton('p-support').focus()
    press('Enter')
    await flush(KEY_PAUSE_MS + 100)
    expect(screen.getByTestId('agent-title').textContent).toBe('support')
    typeInto('support', 'y')
    expect(heard('support')).toEqual(['y'])
    expect(heard('website')).toEqual([])
  })

  it('guard: a click on a row opens it; the next agent moving up (the one shown went) doesn\'t, and the cursor goes to its row', async () => {
    setList([WEBSITE, SUPPORT])
    render(<App />)
    await open('keyboard')
    clickRow('p-website')
    await flush()
    typeInto('website', 'y')
    expect(heard('website')).toEqual(['y'])
    setProjects(['p-support'])
    setList([SUPPORT])
    await flush()
    expect(screen.getByTestId('agent-title').textContent).toBe('support')
    expect(focusedRow()).toBe('p-support')
    typeInto('support', 'Enter')
    expect(heard('support')).toEqual([])
    expect(line()).toBe('shut')
  })

  it('guard: the asking session changes under the same agent: shut, the cursor on the row', async () => {
    setList([WEBSITE])
    render(<App />)
    await open()
    typeInto('website', 'y')
    expect(heard('website')).toEqual(['y'])
    setList([agent('website', { session: { agentName: 'p-website:sc:reviewer', name: null, sidecar: true } })])
    await flush()
    expect(focusedRow()).toBe('p-website')
    typeInto('website', 'Enter')
    expect(heard('website')).toEqual(['y'])
  })

  it('guard: Enter goes down on a row, the asking session changes, Enter comes up: nothing opens', async () => {
    setList([WEBSITE])
    render(<App />)
    await open('keyboard')
    fireEvent.keyDown(rowButton('p-website'), { key: 'Enter' })
    setList([agent('website', { session: { agentName: 'p-website:sc:reviewer', name: null, sidecar: true } })])
    await flush(20)
    fireEvent.keyUp(rowButton('p-website'), { key: 'Enter' })
    await flush(KEY_PAUSE_MS + 100)
    typeInto('website', 'Enter')
    expect(heard('website')).toEqual([])
  })

  it('guard: a new question in the same session: a second Enter 100 ms later is dropped; one 700 ms later arrives', async () => {
    setList([WEBSITE])
    render(<App />)
    await open()
    typeInto('website', 'Enter')
    setList([agent('website', { since: 5_000 })])
    await flush(100)
    typeInto('website', 'Enter')
    expect(heard('website')).toEqual(['Enter'])
    await flush(600)
    typeInto('website', 'Enter')
    expect(heard('website')).toEqual(['Enter', 'Enter'])
    expect(line()).toBe('open')
  })

  const Over = (): React.JSX.Element => (
    <DialogFrame role="dialog" aria-modal="true" aria-label="Over it" asked onCancel={() => {}}><button type="button">OK</button></DialogFrame>
  )
  for (const after of ['a choice', 'a new question'] as const)
    it(`guard: a dialog opens over the window while the terminal waits after ${after}: the cursor isn't taken from it, nothing typed reaches the agent, and once it has gone ${after === 'a choice' ? "it isn't pulled in" : 'the dialog itself puts it back where it was'}`, async () => {
      setList([WEBSITE])
      render(<App />)
      if (after === 'a choice') await openNow()
      else {
        await open()
        expect(document.activeElement).toBe(term('website'))
        setList([agent('website', { since: 5_000 })])
        await flush(50)
      }
      const over = render(<Over />)
      await flush(Math.max(KEY_PAUSE_MS, MOUSE_PAUSE_MS) + 200)
      expect(h.props.website.takesInput).toBe(true)
      expect(document.activeElement).not.toBe(term('website'))
      press('y')
      over.unmount()
      await flush(300)
      // After a new question the person's own place was the terminal: any
      // dialog gives the cursor back to where it was.
      expect(document.activeElement === term('website')).toBe(after === 'a new question')
      expect(heard('website')).toEqual([])
    })

  for (const after of ['a click on the row', 'a new question'] as const)
    it(`guard: 2, a pause, Enter, all right after ${after}: the agent receives neither, and the line says to click`, async () => {
      setList([WEBSITE])
      render(<App />)
      await open()
      if (after === 'a click on the row') clickRow('p-website')
      else setList([agent('website', { since: 5_000 })])
      await flush(50)
      press('Shift')
      press('2')
      await flush(KEY_PAUSE_MS + 200)
      expect(h.props.website.takesInput).toBe(true)
      expect(document.activeElement?.hasAttribute('data-ny-agent')).toBe(true)
      press('Enter')
      await flush(KEY_PAUSE_MS + 200)
      press('Enter')
      expect(heard('website')).toEqual([])
      expect([line(), document.querySelector('[data-ny-gate-line]')!.textContent]).toEqual(['shut', 'Click into the terminal to answer.'])
    })

  it('guard: an arrow where the cursor rests after a choice ends the wait; one in the list shows the other agent and opens nothing, and Enter there is a choice with its own wait', async () => {
    setList([WEBSITE, SUPPORT])
    render(<App />)
    await openNow()
    press('ArrowDown')
    await flush(MOUSE_PAUSE_MS + 200)
    expect([screen.getByTestId('agent-title').textContent, document.activeElement?.hasAttribute('data-ny-agent')]).toEqual(['website', true])
    act(() => rowButton('p-website').focus())
    press('ArrowDown')
    await flush(KEY_PAUSE_MS + 200)
    expect([screen.getByTestId('agent-title').textContent, focusedRow(), h.props.support.takesInput]).toEqual(['support', 'p-support', false])
    press('Enter')
    await flush(100)
    expect(document.activeElement).not.toBe(term('support'))
    await flush(KEY_PAUSE_MS + 200)
    expect(document.activeElement).toBe(term('support'))
    expect([heard('website'), heard('support')]).toEqual([[], []])
  })

  it('guard: Enter again after the choice is no typing: the cursor still goes in, after its pause', async () => {
    setList([WEBSITE])
    render(<App />)
    await open()
    clickRow('p-website')
    await flush(50)
    press('Enter')
    await flush(KEY_PAUSE_MS + 200)
    expect(document.activeElement).toBe(term('website'))
    expect(heard('website')).toEqual([])
  })

  it('guard: something small that stood there before the choice, and covers nothing, keeps no cursor away', async () => {
    const call = document.body.appendChild(document.createElement('div'))
    call.setAttribute('role', 'dialog')
    try {
      setList([WEBSITE])
      render(<App />)
      await open()
      expect(document.activeElement).toBe(term('website'))
    } finally {
      call.remove()
    }
  })

  it('guard: typing steadily across a new question: nothing lands in it until the typing pauses', async () => {
    setList([WEBSITE])
    render(<App />)
    await open()
    typeInto('website', 'a')
    expect(heard('website')).toEqual(['a'])
    setList([agent('website', { since: 8_000 })])
    for (let i = 0; i < 10; i++) {
      typeInto('website', 'b')
      await flush(100)
    }
    expect(heard('website')).toEqual(['a'])
    await flush(KEY_PAUSE_MS + 100)
    typeInto('website', '1')
    expect(heard('website')).toEqual(['a', '1'])
  })

  it('guard: after the person\'s own choice the wait is restarted by Enter only, not by other keys', async () => {
    setList([WEBSITE])
    render(<App />)
    await open('keyboard')
    clickRow('p-website')
    typeInto('website', 'x')
    await flush(60)
    typeInto('website', 'x')
    expect(heard('website')).toEqual([])
    // The click's wait ends on time: those keys didn't make it longer.
    await flush(MOUSE_PAUSE_MS)
    typeInto('website', '1')
    expect(heard('website')).toEqual(['1'])
  })

  it('guard: the person pressed somewhere outside the terminal: a new question doesn\'t pull the cursor back into it', async () => {
    setList([WEBSITE])
    render(<App />)
    await open()
    expect(document.activeElement).toBe(term('website'))
    fireEvent.pointerDown(document.querySelector('[data-ny-header]')!, { button: 0 })
    act(() => (document.activeElement as HTMLElement | null)?.blur())
    setList([agent('website', { since: 9_500 })])
    await flush(KEY_PAUSE_MS + 200)
    expect(document.activeElement).not.toBe(term('website'))
  })

  it('guard: answered, then asked again (no time from the server): a new question all the same', async () => {
    setList([WEBSITE])
    render(<App />)
    await open()
    setList([])
    setList([WEBSITE])
    await flush(50)
    typeInto('website', 'Enter')
    expect(heard('website')).toEqual([])
    await flush(KEY_PAUSE_MS)
    typeInto('website', 'Enter')
    expect(heard('website')).toEqual(['Enter'])
  })

  it('guard: another view shuts it; Terminal again from the keyboard leaves it shut, by a click opens it', async () => {
    setList([WEBSITE])
    render(<App />)
    await open()
    fireEvent.click(screen.getByTestId('pick-thread'))
    await flush(20)
    fireEvent.keyDown(screen.getByTestId('pick-terminal'), { key: 'Enter' })
    fireEvent.click(screen.getByTestId('pick-terminal'), { detail: 0 })
    await flush()
    typeInto('website', 'y')
    expect(heard('website')).toEqual([])
    expect(line()).toBe('shut')
    fireEvent.click(screen.getByTestId('pick-thread'))
    await flush(20)
    clickIn(screen.getByTestId('pick-terminal'))
    await flush()
    typeInto('website', 'y')
    expect(heard('website')).toEqual(['y'])
  })

  it('guard: a plain left click on the picture opens it; right, middle, a modifier, a drag, a double click or a question changed mid-press don\'t', async () => {
    setList([WEBSITE])
    render(<App />)
    await open('keyboard')
    const layer = (): HTMLElement => screen.getByTestId('layer-website')
    fireEvent.pointerDown(layer(), { button: 2 })
    fireEvent.contextMenu(layer())
    fireEvent.pointerDown(layer(), { button: 1 })
    fireEvent.click(layer(), { detail: 1, button: 1 })
    clickIn(layer(), { metaKey: true })
    fireEvent.pointerDown(layer(), { button: 0, clientX: 10, clientY: 10 })
    fireEvent.click(layer(), { detail: 1, button: 0, clientX: 30, clientY: 10 })
    fireEvent.pointerDown(layer(), { button: 0 })
    fireEvent.click(layer(), { detail: 2, button: 0 })
    fireEvent.pointerDown(layer(), { button: 0 })
    setList([agent('website', { since: 7_000 })])
    fireEvent.click(layer(), { detail: 1, button: 0 })
    await flush()
    typeInto('website', 'y')
    expect(heard('website')).toEqual([])
    expect(line()).toBe('shut')
    clickIn(layer())
    typeInto('website', 'y')
    expect(heard('website')).toEqual([])
    await flush()
    expect(document.activeElement).toBe(term('website'))
    typeInto('website', 'y')
    expect(heard('website')).toEqual(['y'])
    expect(screen.queryByTestId('layer-website')).toBeNull()
  })

  it('guard: the app losing focus shuts it; back to the same question it opens after a pause; to a new one it stays shut', async () => {
    setList([WEBSITE])
    render(<App />)
    await open()
    act(() => {
      window.dispatchEvent(new Event('blur'))
    })
    typeInto('website', 'y')
    expect(heard('website')).toEqual([])
    act(() => {
      window.dispatchEvent(new Event('focus'))
    })
    typeInto('website', 'y')
    expect(heard('website')).toEqual([])
    await flush(KEY_PAUSE_MS + 50)
    typeInto('website', 'y')
    expect(heard('website')).toEqual(['y'])
    act(() => {
      window.dispatchEvent(new Event('blur'))
    })
    setList([agent('website', { since: 9_000 })])
    act(() => {
      window.dispatchEvent(new Event('focus'))
    })
    await flush(KEY_PAUSE_MS + 50)
    typeInto('website', 'y')
    expect(heard('website')).toEqual(['y'])
    expect(line()).toBe('shut')
  })

  it('guard: narrow, a click on the triangle opens the list, nothing takes input; a row picked opens it; its agent gone, back to the list', async () => {
    const was = window.innerWidth
    Object.defineProperty(window, 'innerWidth', { configurable: true, value: 800 })
    try {
      setList([WEBSITE, SUPPORT])
      render(<App />)
      await open()
      expect(screen.queryByTestId('agent-view')).toBeNull()
      clickRow('p-website')
      await flush()
      typeInto('website', 'y')
      expect(heard('website')).toEqual(['y'])
      setProjects([])
      setList([])
      await flush(50)
      expect(screen.queryByTestId('agent-view')).toBeNull()
      expect(screen.getByRole('status').textContent).toBe('Nobody needs you now.')
    } finally {
      Object.defineProperty(window, 'innerWidth', { configurable: true, value: was })
    }
  })
})
