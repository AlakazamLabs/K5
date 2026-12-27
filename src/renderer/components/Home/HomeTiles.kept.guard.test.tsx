// @vitest-environment jsdom
//
// Home's tiles, an agent whose server can't be asked right now: what that
// server last said stands (as its row's bar and the edge's line). A waiting
// terminal kept that way is the tiles' triangle, with "needs you" in its
// words; no ring any more, so without the triangle it would show nothing.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/stores/unread', async (orig) => ({ ...(await orig<object>()), useWorkspaceThreadUnread: () => null }))
vi.mock('@/components/Sidebar/ProjectAvatar', async (orig) => ({ ...(await orig<object>()), default: ({ projectName }: { projectName: string }) => <span data-k2-avatar="">{projectName.charAt(0)}</span> }))
const facts = vi.hoisted(() => ({ kept: true, status: 'idle' as string }))
vi.mock('./other-row-facts', async (orig) => ({
  ...(await orig<object>()),
  useOtherRowFacts: () => ({
    status: { kind: 'offline' },
    place: 'Depot',
    isActive: false,
    view: { heartbeat: false, live: null, working: false, status: facts.status, title: facts.status === 'needs-you' ? 'Needs you' : '', workingTitle: '' },
    badges: null,
    kept: facts.kept,
    canOpen: false,
    title: 'Depot is offline',
    why: 'Depot is offline',
    avatarUrl: null,
    color: '#123456',
  }),
}))

import { HomeTileGrid } from './HomeTiles'
import type { Home, HomeRow } from '@/stores/homes'

afterEach(() => {
  cleanup()
  facts.kept = true
  facts.status = 'idle'
})

const row: HomeRow = { address: 'warehouse::depot.example.invalid', workspaceId: 'r-warehouse', label: 'warehouse' }
const home: Home = { id: 'g', name: 'Studio', rows: [row] }
const tile = (): HTMLElement => document.querySelector<HTMLElement>(`[data-home-tile="${row.address}"]`)!

describe('Home tiles: a waiting terminal its server last told of, out of reach now', () => {
  it('guard: kept, it is the triangle and its words say needs you', () => {
    render(<HomeTileGrid home={home} rows={[row]} />)
    const mark = tile().querySelector('[data-tile-mark]')
    expect(mark?.getAttribute('data-tile-mark')).toBe('needs-you')
    expect(mark?.getAttribute('aria-label')).toBe('Needs you')
    expect(tile().querySelector('.dsl-ny-ring')).toBeNull()
  })

  it('guard: not kept and not waiting: no mark at all', () => {
    facts.kept = false
    render(<HomeTileGrid home={home} rows={[row]} />)
    expect(tile().querySelector('[data-tile-mark]')).toBeNull()
  })
})
