// @vitest-environment jsdom
// guard: the tiles in the rail and the rows, each red without its fix:
//   - collapsed, the pages beside it are told what the sidebar takes: 0
//     hidden (it peeks over the page), the slim rail's width as pictures;
//   - offline, gone or unreachable tiles dim (the picture faded, the name
//     in the secondary ink);
//   - a person's tile reads that server's people, as its row does;
//   - a neighbouring group drawn beside a swipe redraws when the list turns
//     to tiles or back;
//   - a Grok Bot tile keeps its row's rules: no opening another server's
//     from the web page, its row's own menu, another server's pill.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const fake = vi.hoisted(() => ({ web: false, menu: [] as unknown[] }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/is-web', async (orig) => ({ ...(await orig<object>()), isWebClient: () => fake.web }))
vi.mock('@/lib/context-menu', async (orig) => ({ ...(await orig<object>()), showContextMenu: vi.fn(async (items: unknown[]) => { fake.menu = items; return null }) }))
const refresh = vi.hoisted(() => vi.fn(async () => undefined))
vi.mock('@/stores/home-chat', async (orig) => {
  const real = await orig<typeof import('@/stores/home-chat')>()
  return {
    ...real,
    refreshHomeChatPeople: refresh,
    useHomeChatHost: () => ({ status: { on: true, reason: null, flags: {} }, statusError: null, summary: { chat: 'live', convs: [] }, people: null, peopleAt: 0, link: true, dms: {}, notify: {}, pushPrefs: null }),
  }
})
vi.mock('@/components/Sidebar/ProjectAvatar', async (orig) => ({ ...(await orig<object>()), default: ({ projectName }: { projectName: string }) => <span data-k2-avatar="">{projectName.charAt(0)}</span> }))

import { HomeTileGrid } from './HomeTiles'
import { GroupSwipeStrip } from './groups/GroupSwipeSlide'
import { useHomesStore, type Home, type HomeRow } from '@/stores/homes'
import { useConnectHostStore } from '@/stores/connect-host'
import { useGrokBotsStore } from '@/stores/grokbots'
import { activeHomeHostKey } from '@/lib/home-address'

const HERE = dirname(fileURLToPath(import.meta.url))
const read = (rel: string): string => readFileSync(join(HERE, rel), 'utf8')
const noComments = (s: string): string => s.replace(/\/\*[\s\S]*?\*\//g, ' ')
const rule = (css: string, sel: string): string | null => {
  const at = css.indexOf(`${sel} {`)
  return at < 0 ? null : css.slice(at, css.indexOf('}', at))
}

afterEach(() => {
  cleanup()
  fake.web = false
  fake.menu = []
})

describe('guard: collapsed, the pages beside the sidebar are told what it takes', () => {
  it('Layout hands 0 while it is hidden, the slim rail\'s width as pictures, and the open width otherwise', () => {
    const layout = read('../Layout/Layout.tsx')
    expect(layout).toContain('useSidebarMovesPages(collapsedShown, railHidden ? 0 : railPictures ? PICTURES_RAIL_PX : sidebarWidth)')
    expect(layout).not.toContain('useFirstChildWidth')
  })
})

describe('guard: offline, gone or unreachable tiles dim', () => {
  it('the picture fades and the name takes the secondary ink', () => {
    const css = noComments(read('../DesktopMode/desktop-sidebar-tiles.css'))
    expect(rule(css, '.dsl-root .dsl-tile[data-tile-dimmed] [data-tile-avatar]')).toMatch(/opacity:\s*0\.55/)
    expect(rule(css, '.dsl-root .dsl-tile[data-tile-dimmed] .dsl-name')).toMatch(/color:\s*var\(--color-text-secondary\)/)
  })
})

describe('guard: a person\'s tile reads that server\'s people', () => {
  it('calls refreshHomeChatPeople for its server, as the row does', () => {
    const here = activeHomeHostKey(useConnectHostStore.getState().activeHost)
    const person: HomeRow = { kind: 'person', address: `k2:connect:maya::${here}`, workspaceId: null, label: 'Maya' }
    const home: Home = { id: 'g', name: 'Studio', rows: [person] }
    useHomesStore.setState({ homes: [home], selectedId: 'g' } as never)
    refresh.mockClear()
    render(<HomeTileGrid home={home} rows={[person]} />)
    expect(refresh).toHaveBeenCalledWith(here)
  })
})

describe('guard: a neighbouring group redraws when the list turns to tiles', () => {
  it('a new renderKey draws the neighbour again', () => {
    const a: Home = { id: 'a', name: 'A', rows: [] }
    const b: Home = { id: 'b', name: 'B', rows: [] }
    useHomesStore.setState({ homes: [a, b], selectedId: 'a' } as never)
    const r = render(<GroupSwipeStrip variant="nav" groupId="a" renderKey="list" renderNeighbour={(g) => <span data-n="">{`list ${g.id}`}</span>}><div /></GroupSwipeStrip>)
    expect(r.container.querySelector('[data-n]')!.textContent).toBe('list b')
    r.rerender(<GroupSwipeStrip variant="nav" groupId="a" renderKey="tiles" renderNeighbour={(g) => <span data-n="">{`tiles ${g.id}`}</span>}><div /></GroupSwipeStrip>)
    expect(r.container.querySelector('[data-n]')!.textContent).toBe('tiles b')
  })
})

describe('guard: a Grok Bot tile keeps its row\'s rules', () => {
  const grokRow = (host: string): HomeRow => ({ address: `grokbot-helper::${host}`, workspaceId: null, label: 'helper' })
  it('another server\'s: never opened from the web page; its pill names that server; its menu is the row\'s', async () => {
    const remote = grokRow('harbor.example')
    const home: Home = { id: 'g', name: 'Studio', rows: [remote] }
    useHomesStore.setState({ homes: [home], selectedId: 'g' } as never)
    fake.web = true
    const openChat = vi.spyOn(useGrokBotsStore.getState(), 'openChat')
    const r = render(<HomeTileGrid home={home} rows={[remote]} />)
    const tile = r.container.querySelector('[data-home-tile-grok]') as HTMLElement | null
    // A Grok Bot address the app recognises draws the Grok tile.
    if (!tile) throw new Error('no Grok tile drawn for ' + remote.address)
    fireEvent.click(tile)
    expect(openChat).not.toHaveBeenCalled()
    expect(tile.querySelector('[data-tile-server]')?.textContent).toBe('harbor.example')
    await act(async () => { fireEvent.contextMenu(tile) })
    const ids = (fake.menu as Array<{ id: string }>).map((i) => i.id)
    expect(ids).toContain('home-remove')
    expect(ids).not.toContain('home-open')
  })
})
