// @vitest-environment jsdom
// guard: Home's agents as tiles (HomeTiles.tsx), fail loud:
//   - the open sidebar: the group's first nine entries in Home's order (pins
//     first) as tiles, the rest as rows; tiles carry no pin mark;
//   - the collapsed rail: every entry a tile, the pins first under the rule;
//   - another server's agent always wears its server's pill; this server's
//     agents only while several servers are in play;
//   - a person or a channel is a tile with no status mark and no needs-you
//     ring;
//   - Home with tiles off draws no tile at all (today's rows and icons).

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/components/AgentStatus/useAgentStatus', async (orig) => ({
  ...(await orig<object>()),
  useAgentStatus: () => ({ heartbeat: false, live: null, working: false, status: 'needs-you', title: 'Needs you', workingTitle: '' }),
}))
vi.mock('@/stores/unread', async (orig) => ({ ...(await orig<object>()), useWorkspaceThreadUnread: () => null }))
vi.mock('@/components/Sidebar/ProjectAvatar', async (orig) => ({
  ...(await orig<object>()),
  default: ({ projectName }: { projectName: string }) => <span data-k2-avatar="">{projectName.charAt(0)}</span>,
}))
vi.mock('./other-row-facts', () => ({
  useOtherRowFacts: (row: { label: string }) => ({
    status: { kind: 'live', label: 'Live', people: [] },
    place: 'Harbor',
    onConnected: false,
    isActive: false,
    view: { heartbeat: false, live: true, working: true, status: 'idle', title: '', workingTitle: 'Working' },
    badges: { unread: 2, waiting: 0, muted: false, tickets: 0, ticketsMine: 0 },
    reach: 'live',
    canOpen: true,
    title: `Open ${row.label} from Harbor here`,
    avatarUrl: null,
    peopleScope: null,
    color: '#888888',
  }),
}))

import { HomeRailTiles, HomeTileGrid, homeTileCount, showHereChip } from './HomeTiles'
import { useHomesStore, type Home, type HomeRow } from '@/stores/homes'
import { useProjectsStore } from '@/stores/projects'
import { useConnectHostStore } from '@/stores/connect-host'
import { activeHomeHostKey } from '@/lib/home-address'

afterEach(() => cleanup())

function setup(extraRemote: boolean): { home: Home; rows: HomeRow[] } {
  const here = activeHomeHostKey(useConnectHostStore.getState().activeHost)
  useConnectHostStore.setState({ connectionStatus: 'connected' } as never)
  const names = ['a1', 'a2', 'a3', 'a4', 'a5', 'a6', 'a7', 'a8', 'a9', 'a10', 'a11']
  useProjectsStore.setState({
    projects: names.map((n, i) => ({ id: `p-${n}`, name: n, path: `/w/${n}`, color: '#123456', pinned: 0, tabOrder: i, workspaces: [{ id: `w-${n}` }] })) as never,
  })
  const rows: HomeRow[] = names.map((n) => ({ address: `${n}::${here}`, workspaceId: `p-${n}`, label: n }))
  // a10 pinned: pins first, so it is a tile; a11 past the nine is a row.
  rows[9] = { ...rows[9], pinOrder: 'a0' }
  if (extraRemote) rows.splice(3, 0, { address: 'ledger::harbor.example', workspaceId: 'r-ledger', label: 'ledger' })
  rows.splice(4, 0, { kind: 'person', address: `k2:connect:maya::${here}`, workspaceId: null, label: 'Maya' })
  const home: Home = { id: 'g', name: 'Studio', rows }
  useHomesStore.setState({ homes: [home], selectedId: 'g' } as never)
  return { home, rows }
}

describe('guard: Home tiles', () => {
  it('the first nine entries, pins first, are tiles; tiles carry no pin mark', async () => {
    const { home } = setup(true)
    const { displayRows } = await import('@/lib/home-row-order')
    const shown = displayRows(home)
    expect(shown[0].label).toBe('a10')
    const { container } = render(<HomeTileGrid home={home} rows={shown} />)
    const tiles = Array.from(container.querySelectorAll('[data-home-tile]')).map((t) => t.getAttribute('data-home-tile'))
    expect(tiles).toHaveLength(homeTileCount(shown))
    expect(tiles).toHaveLength(9)
    expect(tiles).toEqual(shown.slice(0, 9).map((r) => r.address))
    expect(container.querySelector('[data-home-row-pin]')).toBeNull()
  })

  it('another server always says its server; this server only when several are in play', () => {
    const { home, rows } = setup(true)
    const { container } = render(<HomeTileGrid home={home} rows={rows} />)
    const remote = container.querySelector('[data-home-tile="ledger::harbor.example"]')!
    expect(remote.querySelector('[data-tile-server]')?.textContent).toBe('Harbor')
    expect(remote.getAttribute('aria-label')).toMatch(/on Harbor$/)
    // Two servers among the rows: this server's agents wear its pill too.
    const here = container.querySelector('[data-home-tile^="a1::"]')!
    expect(here.querySelector('[data-tile-server]')).not.toBeNull()
    expect(showHereChip(new Set(['local']), 0)).toBe(false)
    expect(showHereChip(new Set(['local']), 1)).toBe(false)
    expect(showHereChip(new Set(['local', 'harbor.example']), 0)).toBe(true)
    expect(showHereChip(new Set(['local']), 2)).toBe(true)
  })

  it('one server only: no pills on this server\'s agents', () => {
    const { home, rows } = setup(false)
    useConnectHostStore.setState({ hosts: [] } as never)
    const { container } = render(<HomeTileGrid home={home} rows={rows} />)
    expect(container.querySelectorAll('[data-home-tile] [data-tile-server]')).toHaveLength(0)
  })

  it('a person is a tile with no status mark and no needs-you ring', () => {
    const { home, rows } = setup(true)
    const { container } = render(<HomeTileGrid home={home} rows={rows} />)
    const person = container.querySelector('[data-home-tile-chat="person"]')!
    expect(person).not.toBeNull()
    expect(person.querySelector('[data-tile-mark]')).toBeNull()
    expect(person.querySelector('.dsl-ny-ring')).toBeNull()
    // The agents beside it keep theirs (needs you: the mark and the ring).
    const agent = container.querySelector('[data-home-tile^="a1::"]')!
    expect(agent.querySelector('[data-tile-mark="needs-you"]')).not.toBeNull()
    expect(agent.querySelector('.dsl-ny-ring')).not.toBeNull()
  })

  it('the rail draws every entry as a tile, the pins first under the rule', async () => {
    const { home } = setup(true)
    const { displayRows } = await import('@/lib/home-row-order')
    const shown = displayRows(home)
    const { container } = render(<HomeRailTiles home={home} rows={shown} />)
    expect(container.querySelectorAll('[data-home-tile]')).toHaveLength(shown.length)
    const kids = Array.from(container.querySelector('[data-home-rail-tiles]')!.children)
    expect(kids[1].hasAttribute('data-home-rail-pin-rule')).toBe(true)
  })
})

describe('guard: Home with tiles off is today\'s', () => {
  it('HomeSidebar and HomeIconRail draw tiles only when asked', async () => {
    const { readFileSync } = await import('node:fs')
    const { fileURLToPath } = await import('node:url')
    const read = (f: string): string => readFileSync(fileURLToPath(new URL(f, import.meta.url)), 'utf8')
    const side = read('./HomeSidebar.tsx')
    const rail = read('./HomeIconRail.tsx')
    expect(side).toContain('export default function HomeSidebar({ tiles = false }')
    expect(side).toMatch(/\{tiles \? \([\s\S]*<HomeTileGrid[\s\S]*\) : \([\s\S]*<HomeRowItems home=\{home\} drag=\{\{ reorder: rowDrag, listRef, onDrop: dropHomeRow \}\} \/>/)
    expect(rail).toContain('export default function HomeIconRail({ tiles = false }')
    expect(rail).toContain("width: tiles ? TILE_RAIL_WIDTH : `var(--k2-rail-w, ${RAIL_WIDTH}px)`")
    expect(rail).toMatch(/tiles && home\.rows\.length > 0 \? <HomeRailTiles[^:]*: <RailRows home=\{home\} \/>/)
  })
})
