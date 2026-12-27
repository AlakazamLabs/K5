// @vitest-environment jsdom
//
// The tiles' status mark on the collapsed sidebar's pictures, and no ring.
// Every state of one agent in every place of the Server view (its row slim,
// slid out and pinned open; its Active row; its tile), Home's rows from
// another server (their own view, the status their server last showed, a
// stale one) and Grok Bots:
//   - slim, exactly one mark, the tiles' own for that state; idle and "no
//     update" none; the picture's name and tip say it in the open rows' words;
//   - not slim, the open row's own status says it (the slim mark is drawn but
//     shown only slim: pictures-rail.css; the browser checks see it);
//   - the bar (data-needs-you) only when stuck, and no ring anywhere.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async () => ({})),
  daemonCliPost: vi.fn(async () => ({})),
  withHostCliSlot: async <T,>(_scope: unknown, fn: () => Promise<T>): Promise<T> => fn(),
}))
vi.mock('@/lib/daemon-settings', () => ({ settingsGet: vi.fn(async () => ({})), settingsUpdate: vi.fn(async () => undefined) }))

import { AgentRowButton, AgentRowStatus } from '@/components/Sidebar/Sidebar'
import { ActiveBarItem } from '@/components/Sidebar/ActiveBar'
import { AgentTile } from '@/components/DesktopMode/SidebarTile'
import { gridPicture, tileMetrics } from '@/lib/desktop-mode/sidebar-tiles'
import { grokAgentStatus } from '@/lib/home-agent-status'
import { EMPTY_AGENT_STATUS } from '@/lib/agent-status'
import { PicturesRailContext } from './pictures-rail-context'
import { __seedActivityForTests } from '@/stores/activity'
import { useConnectHostStore } from '@/stores/connect-host'
import { useProjectsStore } from '@/stores/projects'
import { primaryScope } from '@/kessel/server-scope'

const project = { id: 'pd', name: 'docs', path: '/w/docs', handle: 'docs', color: '#888888', iconUrl: null, heartbeatEnabled: 0, workspaces: [] } as never
const noop = (): void => {}

/** Each state as the daemon sends it, the mark it gets, and its words. */
const STATES = [
  { state: 'needs you', display: 'waiting', busy: 0, unseen: null, mark: 'needs-you', words: 'needs you' },
  { state: 'working', display: 'working', busy: 1, unseen: null, mark: 'working', words: 'working' },
  { state: 'monitoring', display: 'monitoring', busy: 0, unseen: null, mark: 'monitoring', words: 'monitoring' },
  { state: 'failed', display: 'idle', busy: 0, unseen: 'failure', mark: 'failed', words: 'failed' },
  { state: 'done', display: 'idle', busy: 0, unseen: 'success', mark: 'done', words: 'done' },
  { state: 'idle', display: 'idle', busy: 0, unseen: null, mark: null, words: '' },
  { state: 'no update', display: 'unverifiable', busy: 0, unseen: null, mark: null, words: '' },
] as const

function seed(s: (typeof STATES)[number]): void {
  useConnectHostStore.setState({ activeHost: 'local', connectionStatus: 'connected' } as never)
  useProjectsStore.setState({ projects: [project] } as never)
  const counts = { working: 0, monitoring: 0, waiting: 0, unverifiable: 0, idle: 0, [s.display]: 1 }
  __seedActivityForTests(primaryScope(), {
    workspaces: [{ projectId: 'pd', workspacePath: '/w/docs', display: s.display, counts, since: null, busy: s.busy } as never],
    unseenDone: new Map(s.unseen ? [['s-pd', { at: Date.now() - 60_000, agentName: 'docs', projectId: 'pd', workspacePath: '/w/docs', outcome: s.unseen } as never]] : []),
  })
}

const marks = (el: Element): string[] => Array.from(el.querySelectorAll('[data-slim-mark]'), (m) => m.getAttribute('data-slim-mark')!)

afterEach(cleanup)

describe('the status mark on a collapsed picture: every state, every place', () => {
  for (const s of STATES)
    it(`guard: ${s.state}: slim one mark and its words, the bar only when stuck, no ring; not slim the row says it`, () => {
      seed(s)
      const row = <AgentRowStatus projectId="pd" path="/w/docs" row={{ isActive: false, color: '#888888', avatar: <b />, name: 'docs', onClick: noop, onContextMenu: noop }} />
      const active = <ActiveBarItem project={project} index={0} isCurrentProject={false} onClick={noop} onContextMenu={noop} />
      const rail = (slim: boolean, child: React.JSX.Element): React.JSX.Element => <PicturesRailContext.Provider value={{ slim }}>{child}</PicturesRailContext.Provider>
      const { container } = render(
        <>
          <div data-place="slim">{rail(true, row)}</div>
          <div data-place="slid out">{rail(false, row)}</div>
          <div data-place="open">{row}</div>
          <div data-place="active slim">{rail(true, active)}</div>
          <div data-place="active open">{active}</div>
          <div data-place="tile">
            <AgentTile project={project} onOpen={noop} onContextMenu={noop} m={tileMetrics(gridPicture(240))} named selected={false} width={72} nameGap={4} padY={4} />
          </div>
        </>,
      )
      const at = (p: string): Element => container.querySelector(`[data-place="${p}"]`)!
      const want = s.mark ? [s.mark] : []
      // Slim: exactly that mark, on the 32px picture and on Active's 18px.
      expect(marks(at('slim'))).toEqual(want)
      expect(marks(at('active slim'))).toEqual(want)
      // Slid out it is drawn under the row (shown only slim); pinned open there is no rail and no mark.
      expect(marks(at('slid out'))).toEqual(want)
      expect(marks(at('open'))).toEqual([])
      expect(marks(at('active open'))).toEqual([])
      // The tile: exactly one mark, its own.
      expect(Array.from(at('tile').querySelectorAll('[data-tile-mark]'), (m) => m.getAttribute('data-tile-mark'))).toEqual(want)
      // Names and tips say it, slim, in the open rows' words.
      const slimRow = at('slim').querySelector('[data-agent-row]')!
      expect(slimRow.getAttribute('aria-label')).toBe(['docs', s.words].filter(Boolean).join(', '))
      expect(slimRow.getAttribute('title')).toBe(slimRow.getAttribute('aria-label'))
      const activeRow = at('active slim').querySelector('[data-active-row]')!
      expect(activeRow.getAttribute('aria-label')).toBe(['docs', 'Shortcut 1', s.words].filter(Boolean).join(', '))
      // Open, the row's own status says it: the cluster's slot.
      const cluster = at('open').querySelector(s.mark === 'working' ? '[data-slot="working"][data-working]' : '[data-slot="status"]')!
      if (s.mark && s.mark !== 'working') expect(cluster.getAttribute('data-agent-status')).toBe(s.mark)
      if (s.mark === 'working') expect(cluster).not.toBeNull()
      // The bar only when stuck; no ring drawn anywhere.
      for (const p of ['slim', 'slid out', 'open', 'active slim', 'active open']) expect([p, !!at(p).querySelector('[data-needs-you]')]).toEqual([p, s.mark === 'needs-you'])
      expect(container.querySelector('.dsl-ny-ring')).toBeNull()
    })
})

describe('Home\'s other-server rows and Grok Bots: the same mark from the same flag', () => {
  const slim = (props: Partial<React.ComponentProps<typeof AgentRowButton>>): Element =>
    render(
      <PicturesRailContext.Provider value={{ slim: true }}>
        <AgentRowButton isActive={false} color="#888888" avatar={<b />} name="ledger" onClick={noop} onContextMenu={noop} {...props} />
      </PicturesRailContext.Provider>,
    ).container.querySelector('[data-agent-row]')!

  it('guard: the status its server last showed (kept) is the triangle; a stale one never says it needs you', () => {
    const kept = slim({ needsYou: true, status: EMPTY_AGENT_STATUS, picture: { server: 'Harbor' } })
    expect(marks(kept)).toEqual(['needs-you'])
    expect(kept.getAttribute('aria-label')).toBe('ledger, on Harbor, needs you')
    cleanup()
    const stale = slim({ needsYou: true, status: { ...EMPTY_AGENT_STATUS, status: 'needs-you' }, picture: { server: 'Harbor', stale: true } })
    expect(marks(stale)).toEqual([])
    expect(stale.hasAttribute('data-needs-you')).toBe(false)
    cleanup()
    const working = slim({ needsYou: false, status: { ...EMPTY_AGENT_STATUS, status: 'needs-you', working: true }, picture: { stale: true } })
    expect(marks(working)).toEqual(['working'])
  })

  it('guard: Grok Bots: working and needs you, each its mark and words; idle none', () => {
    for (const [state, want] of [['working', 'working'], ['needs-you', 'needs-you'], ['idle', null], ['not-running', null]] as const) {
      const view = grokAgentStatus(state)
      const b = slim({ needsYou: view.status === 'needs-you', status: view })
      expect([state, marks(b)]).toEqual([state, want ? [want] : []])
      cleanup()
    }
  })
})

describe('a row out of reach whose server\'s last word stands (kept)', () => {
  it('guard: its status says needs you (the triangle with its bar); not kept, the view as it is', async () => {
    const { keptView } = await import('@/components/Sidebar/rail-picture')
    const idle = { ...EMPTY_AGENT_STATUS, title: '' }
    expect(keptView(idle, true)).toMatchObject({ status: 'needs-you', title: 'Needs you' })
    expect(keptView(idle, false)).toBe(idle)
    const working = { ...EMPTY_AGENT_STATUS, working: true }
    expect(keptView(working, true)).toMatchObject({ status: 'needs-you', working: true })
  })
})
