// @vitest-environment jsdom
// guard: the tiles in the rail and the rows, each red without its fix:
//   - the collapsed rail's own width feeds the pages beside it (Layout:
//     useFirstChildWidth into useSidebarMovesPages), so a rail swapped or
//     widened places Browser pages and the resize strip again;
//   - offline, gone or unreachable tiles dim (the picture faded, the name
//     in the secondary ink);
//   - a person's tile reads that server's people, as its row does;
//   - Glass's fade mask on the rail's foot sits on a layer behind it, so it
//     never clips the group name that flashes beside the rail;
//   - a neighbouring group drawn beside a swipe redraws when the list turns
//     to tiles or back;
//   - a Grok Bot tile keeps its row's rules: no opening another server's
//     from the web page, its row's own menu, another server's pill.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { useRef } from 'react'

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
import { useFirstChildWidth } from '../Layout/first-child-width'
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

describe('guard: the collapsed rail\'s width re-places the pages beside it', () => {
  it('Layout hands the rail\'s own width to the pages while collapsed', () => {
    const layout = read('../Layout/Layout.tsx')
    expect(layout).toContain('const railWidth = useFirstChildWidth(rowRef, isCollapsed)')
    expect(layout).toContain('useSidebarMovesPages(isCollapsed, isCollapsed ? railWidth : sidebarWidth)')
    expect(layout).toMatch(/<div\s+ref=\{rowRef\}/)
  })

  it('the width follows the row\'s first child, swapped or not', () => {
    const widths: number[] = []
    function Probe({ wide }: { wide: boolean }): React.JSX.Element {
      const row = useRef<HTMLDivElement>(null)
      widths.push(useFirstChildWidth(row, true))
      return <div ref={row}>{wide ? <span key="tiles" data-w="92" /> : <span key="icons" data-w="48" />}</div>
    }
    const rect = vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      const w = Number(this.getAttribute('data-w') ?? 0)
      return { width: w, height: 10, top: 0, left: 0, right: w, bottom: 10, x: 0, y: 0, toJSON: () => ({}) } as DOMRect
    })
    const r = render(<Probe wide={false} />)
    expect(widths.at(-1)).toBe(48)
    r.rerender(<Probe wide />)
    // The swap is heard (MutationObserver), then read.
    return new Promise<void>((done) => setTimeout(() => {
      expect(widths.at(-1)).toBe(92)
      rect.mockRestore()
      done()
    }, 0))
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

describe('guard: Glass\'s fade mask never clips the flashing group name', () => {
  it('the fill, frost and mask are a layer behind the foot', () => {
    const css = noComments(read('home-rail-foot.css'))
    expect(rule(css, 'html[data-style="glass"] [data-rail-foot-frost]')).toBeNull()
    expect(rule(css, 'html[data-style="glass"] [data-rail-foot-frost]::before')).toMatch(/mask-image:/)
    expect(css).not.toMatch(/\[data-rail-foot-frost\]\s*\{[^}]*mask-image/)
    expect(rule(css, '[data-rail-foot-frost]::before')).toMatch(/z-index:\s*-1/)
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
