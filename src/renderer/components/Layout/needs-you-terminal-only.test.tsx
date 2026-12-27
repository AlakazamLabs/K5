// @vitest-environment jsdom
//
// The needs-you mark means a terminal that waits. The same agent in every
// place of the Server view that can wear it: its row (open, slid out, slim),
// its tile, its Active row, the sidebar's edge and its tip.

import { useRef } from 'react'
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

import { AgentRowStatus } from '@/components/Sidebar/Sidebar'
import { ActiveBarItem } from '@/components/Sidebar/ActiveBar'
import { AgentTile } from '@/components/DesktopMode/SidebarTile'
import { useGridSnap, type GridSnap } from '@/components/DesktopMode/useGridSnap'
import { gridPicture, tileMetrics } from '@/lib/desktop-mode/sidebar-tiles'
import { PicturesRailContext } from './pictures-rail-context'
import { needsYouTip, useIdsNeedingYou, useNeedsYouNames } from './edge-peek-needs-you'
import { __seedActivityForTests } from '@/stores/activity'
import { useConnectHostStore } from '@/stores/connect-host'
import { useProjectsStore } from '@/stores/projects'
import { useUnreadStore } from '@/stores/unread'
import { primaryScope } from '@/kessel/server-scope'

const project = { id: 'pd', name: 'docs', path: '/w/docs', handle: 'docs', color: '#888888', iconUrl: null, heartbeatEnabled: 0, workspaces: [] } as never
const noop = (): void => {}

function Edge(): React.JSX.Element {
  return <i data-edge={useIdsNeedingYou([{ id: 'pd', path: '/w/docs' }])} data-tip={needsYouTip(useNeedsYouNames()) ?? ''} />
}

/** Which places wear the mark, and the slim row, with this agent in them. */
function draw(display: 'waiting' | 'idle', cards: number, messages = 0, muted = false): { marked: string[]; tip: string; slim: Element; tile: Element } {
  useConnectHostStore.setState({ activeHost: 'local', connectionStatus: 'connected' } as never)
  useProjectsStore.setState({ projects: [project] } as never)
  const counts = { working: 0, monitoring: 0, waiting: display === 'waiting' ? 1 : 0, unverifiable: 0, idle: display === 'idle' ? 1 : 0 }
  __seedActivityForTests(primaryScope(), { workspaces: [{ projectId: 'pd', workspacePath: '/w/docs', display, counts, since: null }] })
  const card = { kind: 'thread', id: 'c1', projectId: 'pd', lastReadSeq: 0, lastSeq: 9, unread: messages, waiting: cards, muted, mutedUntil: null } as const
  useUnreadStore.setState({ byKey: cards || messages ? { 'thread:c1': card } : {} })
  const row = <AgentRowStatus projectId="pd" path="/w/docs" row={{ isActive: false, color: '#888888', avatar: <b />, name: 'docs', onClick: noop, onContextMenu: noop }} />
  const rail = (slim: boolean): React.JSX.Element => <PicturesRailContext.Provider value={{ slim }}>{row}</PicturesRailContext.Provider>
  const { container } = render(
    <>
      <div data-place="row">{row}</div>
      <div data-place="slid out">{rail(false)}</div>
      <div data-place="slim">{rail(true)}</div>
      <div data-place="tile">
        <AgentTile project={project} onOpen={noop} onContextMenu={noop} m={tileMetrics(gridPicture(240))} named selected={false} width={72} nameGap={4} padY={4} />
      </div>
      <div data-place="active"><ActiveBarItem project={project} index={0} isCurrentProject={false} onClick={noop} onContextMenu={noop} /></div>
      <Edge />
    </>,
  )
  const at = (place: string): Element => container.querySelector(`[data-place="${place}"]`)!
  const marked = ['row', 'slid out', 'slim', 'tile', 'active'].filter((p) => at(p).querySelector('[data-needs-you], [data-tile-mark="needs-you"]'))
  const edge = container.querySelector('[data-edge]')!
  if (edge.getAttribute('data-edge')) marked.push('edge')
  return { marked, tip: edge.getAttribute('data-tip')!, slim: at('slim'), tile: at('tile') }
}

afterEach(cleanup)

describe('needs you', () => {
  it('guard: a terminal that waits marks every place, and the tip names its agent', () => {
    const { marked, tip } = draw('waiting', 0)
    expect(marked).toEqual(['row', 'slid out', 'slim', 'tile', 'active', 'edge'])
    expect(tip).toBe('Needs you: docs')
  })

  it('guard: a card marks none; where no count stands it has the unread dot, blue in a muted Thread too', () => {
    for (const [messages, muted] of [[0, false], [0, true], [3, false], [3, true]] as const) {
      const { marked, tip, slim, tile } = draw('idle', 2, messages, muted)
      expect(marked).toEqual([])
      expect(tip).toBe('')
      expect(slim.querySelector('[data-rail-unread="unread"]')).not.toBeNull()
      expect(slim.querySelector('button')!.getAttribute('aria-label')).toBe('docs, unread')
      expect(tile.querySelector('[data-tile-unread="unread"]')).not.toBeNull()
      expect(tile.innerHTML).toContain('2 waiting on you')
      cleanup()
    }
  })

  it('guard: only muted messages unread: the grey dot', () => {
    const { slim, tile } = draw('idle', 0, 3, true)
    expect(slim.querySelector('[data-rail-unread="muted"]')).not.toBeNull()
    expect(tile.querySelector('[data-tile-unread="muted"]')).not.toBeNull()
  })

  it('guard: a tile with a card below the visible rows: the cue says unread', () => {
    const { tile } = draw('idle', 1)
    const html = tile.innerHTML
    cleanup()
    // Two rows of 90px, one visible.
    const rect = vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      const at = this.hasAttribute('data-second') ? 90 : 0
      return new DOMRect(0, at, 80, 90)
    })
    const tall = vi.spyOn(HTMLElement.prototype, 'scrollHeight', 'get').mockReturnValue(180)
    let snap: GridSnap | null = null
    function Grid(): React.JSX.Element {
      const area = useRef<HTMLDivElement>(null)
      snap = useGridSnap(area, area, null)
      return (
        <div ref={area}>
          <div data-scroll-edges-list="">
            <div data-desktop-sidebar-grid="">
              <div data-dsl-grid-cell="" />
              <div data-dsl-grid-cell="" data-second="" dangerouslySetInnerHTML={{ __html: html }} />
            </div>
          </div>
        </div>
      )
    }
    render(<Grid />)
    expect(snap).toMatchObject({ mark: 'unread', marked: 1 })
    rect.mockRestore()
    tall.mockRestore()
  })

  it('guard: nothing waits, nothing is marked', () => {
    const { marked, slim, tile } = draw('idle', 0)
    expect(marked).toEqual([])
    expect(slim.querySelector('[data-rail-unread]')).toBeNull()
    expect(tile.querySelector('[data-tile-unread]')).toBeNull()
  })
})
