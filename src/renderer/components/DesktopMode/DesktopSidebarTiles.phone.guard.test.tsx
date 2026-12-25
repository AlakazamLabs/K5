// @vitest-environment jsdom
// Desktop mode's agent tiles are the phone's Home tiles, fail loud:
//   - the picture: no project-colour border, a rim layer (Glass: the tile
//     edge and sheen, a slight lift), white letters, two by the phone's rule;
//     with the mode off ProjectAvatar draws as it always did;
//   - working is a plain green dot with the phone's pulse, still under
//     Reduce motion; monitoring a plain accent dot; done and failed keep a
//     check and a cross; needs-you the phone's rounded triangle in Glass;
//   - the unread dot is a plain dot (no ring) in the gap left of the
//     picture, clear of it, centred on it;
//   - the name is semibold whatever is unread, with no tracking;
//   - the needs-you ring is one variable away from gone.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const fake = vi.hoisted(() => ({
  status: {} as Record<string, { status: string; working: boolean }>,
  unread: {} as Record<string, { unread: number; waiting: number; muted: boolean }>,
}))

vi.mock('@/components/AgentStatus/useAgentStatus', async (orig) => ({
  ...(await orig<object>()),
  useAgentStatus: (_scope: unknown, q: { projectId: string }) => ({
    heartbeat: false,
    live: null,
    working: fake.status[q.projectId]?.working ?? false,
    status: fake.status[q.projectId]?.status ?? 'idle',
    title: fake.status[q.projectId]?.status ?? '',
    workingTitle: 'Working',
  }),
}))
vi.mock('@/stores/unread', async (orig) => ({ ...(await orig<object>()), useWorkspaceThreadUnread: (id: string) => fake.unread[id] ?? null }))
vi.mock('@/lib/daemon-cli', async (orig) => ({ ...(await orig<object>()), daemonCliGet: vi.fn(async () => ({ found: false, dataUrl: null })) }))
vi.mock('@/lib/room-covered', async (orig) => ({ ...(await orig<object>()), useRoomCovered: () => false }))
vi.mock('@/components/Sidebar/agent-row-menu', () => ({ openAgentRowMenu: vi.fn(async () => {}) }))
vi.mock('@/components/Sidebar/ActiveBar', async (orig) => ({ ...(await orig<object>()), default: () => null, useActiveBarItems: () => [] }))
vi.mock('@/components/Sidebar/ResizeHandle', () => ({ default: () => null }))
vi.mock('@/components/Sidebar/WorktreeDialog', () => ({ default: () => null }))
vi.mock('@/components/Sidebar/FocusGroupDropdown', () => ({ default: () => <div data-testid="focus-picker" /> }))
vi.mock('@/components/Sidebar/SidebarCollapseButton', async (orig) => ({
  ...(await orig<object>()),
  SidebarCollapseButton: () => <button type="button" data-testid="collapse" />,
}))
vi.mock('@/components/Sidebar/add-menu', async (orig) => ({ ...(await orig<object>()), AddMenu: () => null }))
vi.mock('@/components/Sidebar/Sidebar', async (orig) => ({
  ...(await orig<object>()),
  NavRowDivider: () => <hr />,
  SingleProjectItem: ({ project }: { project: { id: string } }) => <button type="button" data-agent-row="" data-testid={`row-${project.id}`} />,
}))
vi.mock('@/components/GrokBots/GrokBotRows', async (orig) => ({ ...(await orig<object>()), GrokBotSidebarSection: () => null }))
vi.mock('@/components/SetupChecklist/SetupChecklist', async (orig) => ({
  ...(await orig<object>()),
  SetupChecklist: () => null,
  SetupChecklistRailButton: () => null,
}))

import { DesktopRailTiles } from './DesktopSidebarTiles'
import ProjectAvatar from '@/components/Sidebar/ProjectAvatar'
import { useProjectsStore } from '@/stores/projects'
import { useFocusGroupsStore } from '@/stores/focus-groups'
import { railPicture, tileMetrics } from '@/lib/desktop-mode/sidebar-tiles'

const HERE = dirname(fileURLToPath(import.meta.url))
const read = (rel: string): string => readFileSync(join(HERE, rel), 'utf8')
const noComments = (s: string): string => s.replace(/\/\*[\s\S]*?\*\//g, ' ').replace(/(^|\s)\/\/.*$/gm, '$1')
const css = noComments(read('desktop-sidebar-tiles.css'))
/** [selector, body] for every plain rule (keyframe steps included, harmless). */
const rules = css
  .split('}')
  .map((r) => r.split('{'))
  .filter((r) => r.length >= 2)
  .map((r) => [r[r.length - 2].trim(), r[r.length - 1]] as [string, string])
const rule = (sel: string): string | undefined => rules.find(([s]) => s === sel)?.[1]

const PICTURE = 'data:image/svg+xml,%3Csvg xmlns="http://www.w3.org/2000/svg"/%3E'
const project = (id: string, tabOrder: number, iconUrl: string | null = null) => ({
  id,
  name: id,
  handle: id,
  path: `/sample/${id}`,
  color: '#0f766e',
  pinned: 0,
  tabOrder,
  focusGroupId: null,
  iconUrl,
  heartbeatEnabled: 0,
  manuallyActive: 0,
  workspaces: [{ id: `w-${id}`, projectId: id }],
})

beforeEach(() => {
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null)
  fake.status = {
    'work-bot': { status: 'idle', working: true },
    'watch-bot': { status: 'monitoring', working: false },
    'ask-bot': { status: 'needs-you', working: false },
    'done-bot': { status: 'done', working: false },
    'fail-bot': { status: 'failed', working: false },
  }
  fake.unread = { 'new-notes': { unread: 3, waiting: 0, muted: false }, 'quiet-bot': { unread: 2, waiting: 0, muted: true } }
  useFocusGroupsStore.setState({ focusGroupsEnabled: false, activeFocusGroupId: null, focusGroups: [] })
  useProjectsStore.setState({
    projects: ['work-bot', 'watch-bot', 'ask-bot', 'done-bot', 'fail-bot', 'new-notes', 'quiet-bot'].map((id, i) => project(id, i)).concat([project('pic-bot', 9, PICTURE)]),
    activeProjectId: 'work-bot',
  } as unknown as Partial<ReturnType<typeof useProjectsStore.getState>>)
})
afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
})

const tile = (c: ParentNode, id: string): HTMLElement => c.querySelector<HTMLElement>(`[data-sidebar-tile="${id}"]`)!

describe("desktop tiles: the phone's picture", () => {
  it('guard: a tile picture draws no project-colour border and wears the rim layer; letters white, two by the phone\'s rule', () => {
    useProjectsStore.setState({
      projects: [{ ...project('design-system-library', 0), name: 'design-system-library' }, project('pic-bot', 1, PICTURE)],
    } as unknown as Partial<ReturnType<typeof useProjectsStore.getState>>)
    const { container } = render(<DesktopRailTiles />)
    const letters = tile(container, 'design-system-library').querySelector<HTMLElement>('[data-k2-avatar]')!
    expect(letters.getAttribute('data-tile-avatar')).toBe('letter')
    expect(letters.textContent).toBe('DS')
    expect(letters.style.color).toBe('white')
    expect(letters.querySelector('.dsl-rim')).not.toBeNull()
    const pic = tile(container, 'pic-bot').querySelector<HTMLElement>('[data-k2-avatar]')!
    expect(pic.getAttribute('data-tile-avatar')).toBe('picture')
    expect(pic.style.border).toBe('')
    expect(pic.style.getPropertyValue('--k2-ch-bw')).toBe('1px')
    expect(pic.querySelector('img')).not.toBeNull()
    expect(pic.querySelector('.dsl-rim')).not.toBeNull()
  })

  it('guard: with the mode off (no tile) ProjectAvatar is as it was: the 2px colour border, one letter, no rim', () => {
    const { container } = render(
      <>
        <ProjectAvatar projectPath="/sample/a" projectName="design-system-library" projectColor="#0f766e" fetchIcon={false} />
        <ProjectAvatar projectPath="/sample/b" projectName="pic" projectColor="#0f766e" iconUrl={PICTURE} />
      </>,
    )
    const [letters, pic] = Array.from(container.querySelectorAll<HTMLElement>('[data-k2-avatar]'))
    expect(letters.textContent).toBe('D')
    expect(letters.style.color).toBe('var(--color-on-accent)')
    expect(pic.style.border).toMatch(/^2px solid/)
    expect(pic.style.getPropertyValue('--k2-ch-bw')).toBe('2px')
    expect(container.querySelector('.dsl-rim')).toBeNull()
    expect(container.querySelector('[data-tile-avatar]')).toBeNull()
  })

  it("guard: Glass draws the phone's rim (the tile edge, its sheen) and lift; Terminal no rim", () => {
    const rim = rule('html[data-style="glass"] .dsl-root .dsl-rim')!
    expect(rim).toMatch(/border:\s*1px solid var\(--tile-edge\)/)
    expect(rim).toMatch(/box-shadow:\s*var\(--tile-sheen\)/)
    expect(rim).toMatch(/border-radius:\s*inherit/)
    expect(rule('html[data-style="glass"] .dsl-root [data-tile-avatar]')).toMatch(/box-shadow:\s*0 1px 3px rgba\(0, 0, 0, 0\.18\)/)
    expect(rule('.dsl-root .dsl-rim')).toMatch(/display:\s*none/)
  })
})

describe("desktop tiles: the phone's marks", () => {
  it('guard: working is a plain dot with the pulse; monitoring a plain dot; done and failed a cut check and cross', () => {
    const { container } = render(<DesktopRailTiles />)
    const work = tile(container, 'work-bot').querySelector('[data-tile-mark]')!
    expect(work.getAttribute('data-tile-mark')).toBe('working')
    expect(work.querySelector('.dsl-pulse')).not.toBeNull()
    expect(work.querySelector('.dsl-glyph-cut')).toBeNull()
    const watch = tile(container, 'watch-bot').querySelector('[data-tile-mark]')!
    expect(watch.getAttribute('data-tile-mark')).toBe('monitoring')
    expect(watch.querySelector('.dsl-pulse')).toBeNull()
    expect(watch.querySelector('.dsl-glyph-cut')).toBeNull()
    for (const id of ['done-bot', 'fail-bot']) {
      const mark = tile(container, id).querySelector('[data-tile-mark]')!
      expect(mark.querySelector('.dsl-glyph-cut'), id).not.toBeNull()
      expect(mark.querySelector('.dsl-pulse'), id).toBeNull()
    }
    // The phone's 20px box on its 74px picture, scaled.
    const m = tileMetrics(railPicture(82))
    expect(parseFloat((work as HTMLElement).style.width)).toBe(m.mark + 2 * m.ring)
  })

  it("guard: the colours are the phone's: working green, monitoring the accent", () => {
    const root = rule('.dsl-root')!
    expect(root).toMatch(/--dsl-work:\s*var\(--dsl-ok\)/)
    expect(root).toMatch(/--dsl-mon:\s*var\(--color-accent-text\)/)
  })

  it('guard: the pulse breathes by scale and opacity only, and stands still under Reduce motion', () => {
    const pulse = rule('.dsl-root .dsl-pulse')!
    expect(pulse).toMatch(/animation:\s*dsl-pulse 1\.6s ease-out infinite/)
    const frames = /@keyframes dsl-pulse\s*\{([\s\S]*?)\}\s*\}/.exec(css)?.[1] ?? ''
    expect(frames).toContain('scale(0.72)')
    expect(frames.replace(/transform|opacity|scale\([\d.]+\)|[\d.]+%?|[\s{}:;]/g, '')).toBe('')
    const reduced = /@media \(prefers-reduced-motion: reduce\)\s*\{\s*([^{}]+)\{([^}]*)\}/.exec(css)
    expect(reduced?.[1].trim()).toBe('.dsl-root .dsl-pulse')
    expect(reduced?.[2]).toMatch(/animation:\s*none/)
  })

  it("guard: needs-you: Glass the phone's rounded triangle, Terminal its own sharp one", () => {
    const { container } = render(<DesktopRailTiles />)
    const mark = tile(container, 'ask-bot').querySelector('[data-tile-mark="needs-you"]')!
    expect(mark.querySelector('svg.dsl-tri-g path[fill="var(--dsl-ny)"]')!.getAttribute('d')).toMatch(/^M21\.73 18l-8-14a2 2 0 0 0-3\.48 0/)
    expect(mark.querySelector('svg.dsl-tri-t')).not.toBeNull()
    expect(rule('.dsl-root .dsl-tri-g')).toMatch(/display:\s*none/)
    expect(rule('html[data-style="glass"] .dsl-root .dsl-tri-g')).toMatch(/display:\s*block/)
    expect(rule('html[data-style="glass"] .dsl-root .dsl-tri-t')).toMatch(/display:\s*none/)
  })
})

describe('desktop tiles: the unread dot and the name', () => {
  it('guard: a plain dot (no ring) left of the picture, clear of it and centred on it; grey when muted', () => {
    const { container } = render(<DesktopRailTiles />)
    const m = tileMetrics(railPicture(82))
    const dot = tile(container, 'new-notes').querySelector<HTMLElement>('[data-tile-unread]')!
    expect(dot.getAttribute('data-tile-unread')).toBe('unread')
    expect(dot.querySelector('svg')).toBeNull()
    expect(dot.style.background).toBe('var(--dsl-unread)')
    const left = parseFloat(dot.style.left)
    const w = parseFloat(dot.style.width)
    expect(left).toBe(-m.dotPull)
    expect(left + w).toBeLessThan(0)
    expect(parseFloat(dot.style.top) + w / 2).toBe(m.picture / 2)
    const muted = tile(container, 'quiet-bot').querySelector<HTMLElement>('[data-tile-unread]')!
    expect(muted.getAttribute('data-tile-unread')).toBe('muted')
    expect(muted.style.background).toBe('var(--dsl-muted)')
    expect(rule('.dsl-root .dsl-dot')).toMatch(/border-radius:\s*50%/)
  })

  it('guard: the name is semibold whether or not something is unread (bold when selected), with no tracking', () => {
    const { container } = render(<DesktopRailTiles />)
    for (const id of ['new-notes', 'quiet-bot', 'work-bot']) {
      const t = tile(container, id)
      const name = t.querySelector<HTMLElement>('[data-tile-name]')!
      expect(name.style.fontWeight, id).toBe(t.getAttribute('aria-current') === 'true' ? '700' : '600')
    }
    expect(rule('.dsl-root .dsl-name')).not.toMatch(/letter-spacing/)
  })

  it('guard: the steady needs-you ring is drawn through one variable (`none` drops it)', () => {
    expect(rule('.dsl-root')).toMatch(/--dsl-ny-ring:\s*block/)
    expect(rule('.dsl-root .dsl-ny-ring')).toMatch(/display:\s*var\(--dsl-ny-ring\)/)
  })
})
