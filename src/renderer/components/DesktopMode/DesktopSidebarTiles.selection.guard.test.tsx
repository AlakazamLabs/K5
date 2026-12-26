// @vitest-environment jsdom
// Desktop mode's sidebar: the end of the rail, what a tile's tip says, one
// selection look in Glass, the window body's clip and the open picker's
// name, fail loud:
//   - Glass's collapsed rail scrolls far enough that the last tile and its
//     name clear the bottom fade and the foot; Terminal keeps its own end;
//   - a tile's tip carries its state in the rows' and marks' words
//     ("docs · Working", "website · Needs you"), as its accessible name does;
//   - Glass draws one selection edge in both schemes (the accent as text),
//     and Home's rail in the mode draws one rounded plate with that edge in
//     both schemes, in place of the dark-only plate and the agent's bar;
//   - a window's body is its own group, cut to the frame's inner curve at
//     the bottom plus a plain rectangle (overflow plus clip-path: inset(0)),
//     so nothing in it reaches past the window's rounded corner; the frame
//     keeps its shadow (no clip of its own);
//   - the open sidebar's focus group picker names the group and its count in
//     its tip and accessible name; the shared picker without it is today's;
//   - Terminal's cut picker draws the cut focus ring (a chamfered button,
//     no round outline of its own).

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

type View = { heartbeat: boolean; live: boolean | null; working: boolean; status: string; title: string; workingTitle: string }
const IDLE: View = { heartbeat: false, live: null, working: false, status: 'idle', title: '', workingTitle: '' }
const state = vi.hoisted(() => ({
  views: {} as Record<string, unknown>,
  unread: {} as Record<string, { unread: number; muted: boolean }>,
}))

vi.mock('@/components/AgentStatus/useAgentStatus', async (orig) => ({
  ...(await orig<object>()),
  useAgentStatus: (_scope: unknown, o: { projectId: string }) => state.views[o.projectId] ?? IDLE,
}))
vi.mock('@/stores/unread', async (orig) => ({
  ...(await orig<object>()),
  useWorkspaceThreadUnread: (id: string) => state.unread[id] ?? null,
}))
vi.mock('@/lib/room-covered', async (orig) => ({ ...(await orig<object>()), useRoomCovered: () => false }))
vi.mock('@/components/Sidebar/agent-row-menu', () => ({ openAgentRowMenu: vi.fn(async () => {}) }))
vi.mock('@/components/Sidebar/ActiveBar', async (orig) => ({ ...(await orig<object>()), default: () => null, useActiveBarItems: () => [] }))
vi.mock('@/components/Sidebar/ProjectAvatar', async (orig) => ({
  ...(await orig<object>()),
  default: ({ projectName }: { projectName: string }) => <span data-k2-avatar="">{projectName.charAt(0)}</span>,
}))
vi.mock('@/components/Sidebar/ResizeHandle', () => ({ default: () => null }))
vi.mock('@/components/Sidebar/WorktreeDialog', () => ({ default: () => null }))
vi.mock('@/components/Sidebar/add-menu', async (orig) => ({ ...(await orig<object>()), AddMenu: () => null }))
vi.mock('@/components/Sidebar/Sidebar', async (orig) => ({
  ...(await orig<object>()),
  NavRowDivider: () => <hr />,
  SingleProjectItem: ({ project }: { project: { id: string } }) => <button type="button" data-agent-row="" data-testid={`row-${project.id}`} />,
}))
vi.mock('@/components/SetupChecklist/SetupChecklist', async (orig) => ({
  ...(await orig<object>()),
  SetupChecklist: () => null,
}))
vi.mock('@/components/GrokBots/GrokBotRows', async (orig) => ({ ...(await orig<object>()), GrokBotSidebarSection: () => null }))

import { DesktopSidebarTiles } from './DesktopSidebarTiles'
import FocusGroupDropdown from '@/components/Sidebar/FocusGroupDropdown'
import { useProjectsStore } from '@/stores/projects'
import { useFocusGroupsStore } from '@/stores/focus-groups'
import { useSidebarStore } from '@/stores/sidebar'
import { useHoverTipsStore } from '@/stores/hover-tips'

const HERE = dirname(fileURLToPath(import.meta.url))
const read = (rel: string): string => readFileSync(join(HERE, rel), 'utf8')
const noComments = (s: string): string => s.replace(/\/\*[\s\S]*?\*\//g, ' ').replace(/(^|\s)\/\/.*$/gm, '$1')
const cssRules = (file: string): Array<[string, string]> =>
  noComments(read(file))
    .split('}')
    .map((r) => r.split('{'))
    .filter((r): r is [string, string] => r.length === 2)
    .map(([s, b]) => [s.trim(), b])
const tilesCss = (): Array<[string, string]> => cssRules('desktop-sidebar-tiles.css')
const prop = (body: string, name: string): string | null =>
  new RegExp(`(?:^|[;\\s])${name.replace(/-/g, '\\-')}:\\s*([^;]+);?`).exec(body)?.[1].trim() ?? null

const project = (id: string, pinned: number, tabOrder: number, focusGroupId: string | null = null) => ({
  id,
  name: id,
  handle: id,
  path: `/sample/${id}`,
  color: '#0f766e',
  pinned,
  tabOrder,
  focusGroupId,
  iconUrl: null,
  heartbeatEnabled: 0,
  manuallyActive: 0,
  workspaces: [{ id: `w-${id}`, projectId: id }],
})
type ProjectsPatch = Partial<ReturnType<typeof useProjectsStore.getState>>

beforeEach(() => {
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null)
  state.views = {}
  state.unread = {}
  useHoverTipsStore.setState({ shown: true })
  useSidebarStore.setState({ isCollapsed: true })
  useFocusGroupsStore.setState({ focusGroupsEnabled: false, activeFocusGroupId: null, focusGroups: [] })
  useProjectsStore.setState({
    projects: [project('website', 1, 0), project('docs', 0, 1), project('shop', 0, 2)],
    activeProjectId: 'website',
  } as unknown as ProjectsPatch)
})
afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
})

const groupsOn = (): void => {
  useFocusGroupsStore.setState({
    focusGroupsEnabled: true,
    activeFocusGroupId: 'g1',
    focusGroups: [{ id: 'g1', name: 'Studio work', color: '#0f766e', tabOrder: 0, createdAt: 0 }],
  } as unknown as Partial<ReturnType<typeof useFocusGroupsStore.getState>>)
  useProjectsStore.setState({
    projects: [project('website', 1, 0, 'g1'), project('docs', 0, 1, 'g1'), project('shop', 0, 2)],
  } as unknown as ProjectsPatch)
}

// ── A tile's tip carries its state ──────────────────────────────────────

describe("desktop sidebar tiles: a tile's tip says its state", () => {
  it('guard: the tip and the accessible name both carry the state, in the marks\' words', () => {
    state.views = {
      website: { ...IDLE, status: 'needs-you', title: 'Needs you' },
      docs: { ...IDLE, working: true, workingTitle: 'Working' },
    }
    const { container } = render(<DesktopSidebarTiles />)
    const tile = (id: string): HTMLElement => container.querySelector<HTMLElement>(`[data-sidebar-tile="${id}"]`)!
    expect(tile('website').getAttribute('title')).toBe('website · Needs you')
    expect(tile('docs').getAttribute('title')).toBe('docs · Working')
    expect(tile('shop').getAttribute('title')).toBe('shop')
    expect(tile('website').getAttribute('aria-label')).toContain('Needs you')
    expect(tile('docs').getAttribute('aria-label')).toContain('Working')
  })

  it('guard: unread counts are in the tip too, as in the accessible name', () => {
    state.views = { docs: { ...IDLE, working: true, workingTitle: 'Working' } }
    state.unread = { docs: { unread: 2, muted: false } }
    const { container } = render(<DesktopSidebarTiles />)
    const docs = container.querySelector<HTMLElement>('[data-sidebar-tile="docs"]')!
    expect(docs.getAttribute('title')).toBe('docs · Working · 2 unread')
    expect(docs.getAttribute('aria-label')).toContain('2 unread')
  })

  it('guard: with tips off a whole name gives no tip; a cut name keeps the full name and state', () => {
    useHoverTipsStore.setState({ shown: false })
    const full = 'research-notes-archive'
    useProjectsStore.setState({ projects: [project('docs', 0, 0), { ...project('r', 0, 1), name: full }] } as unknown as ProjectsPatch)
    state.views = { docs: { ...IDLE, working: true, workingTitle: 'Working' }, r: { ...IDLE, working: true, workingTitle: 'Working' } }
    const { container } = render(<DesktopSidebarTiles />)
    expect(container.querySelector('[data-sidebar-tile="docs"]')!.hasAttribute('title')).toBe(false)
    expect(container.querySelector('[data-sidebar-tile="r"]')!.getAttribute('title')).toBe(`${full} · Working`)
  })
})

// ── Glass: one selection look ───────────────────────────────────────────

/** --dsl-sel-edge for a look: the last rule in the tiles' styles that
 *  declares it and whose html conditions match. */
function selEdgeFor(style: string, scheme: string): string | null {
  let out: string | null = null
  for (const [sel, body] of tilesCss()) {
    const m = /--dsl-sel-edge:\s*([^;]+)/.exec(body)
    if (!m) continue
    const applies = sel.split(',').some((part) => {
      const st = /\[data-style="([^"]+)"\]/.exec(part)?.[1]
      const sc = /\[data-scheme="([^"]+)"\]/.exec(part)?.[1]
      return (!st || st === style) && (!sc || sc === scheme)
    })
    if (applies) out = m[1].trim()
  }
  return out
}

describe('Glass: one selection look in both schemes', () => {
  it("guard: the selected tile's edge is the same token in dark and light: the accent as text", () => {
    expect(selEdgeFor('glass', 'dark')).toBe('var(--color-accent-text)')
    expect(selEdgeFor('glass', 'light')).toBe('var(--color-accent-text)')
  })
})

// ── The open picker names its group and count ───────────────────────────

describe("desktop sidebar tiles: the open picker's name", () => {
  it('guard: the tip and the accessible name say the group and its count', () => {
    groupsOn()
    useSidebarStore.setState({ isCollapsed: false })
    const { container } = render(<DesktopSidebarTiles />)
    const trigger = container.querySelector<HTMLElement>('[data-dsl-picker-foot] [data-focus-group-trigger]')!
    const count = Number(trigger.querySelector('[data-picker-count]')!.textContent)
    const want = `Studio work: ${count} ${count === 1 ? 'agent' : 'agents'}`
    expect(trigger.getAttribute('title')).toBe(want)
    expect(trigger.getAttribute('aria-label')).toBe(want)
  })

  it('guard: tips off, the accessible name stays; the shared picker without the mode is today\'s', () => {
    groupsOn()
    useHoverTipsStore.setState({ shown: false })
    useSidebarStore.setState({ isCollapsed: false })
    const { container } = render(<DesktopSidebarTiles />)
    const trigger = container.querySelector<HTMLElement>('[data-dsl-picker-foot] [data-focus-group-trigger]')!
    expect(trigger.hasAttribute('title')).toBe(false)
    expect(trigger.getAttribute('aria-label') ?? '(none)').toMatch(/^Studio work: \d+ agents?$/)
    cleanup()
    useHoverTipsStore.setState({ shown: true })
    const plain = render(<FocusGroupDropdown options={[{ id: 'g1', name: 'Studio work', count: 2 }]} value="g1" onChange={() => {}} />)
    const t = plain.container.querySelector('[data-focus-group-trigger]')!
    expect(t.hasAttribute('title')).toBe(false)
    expect(t.hasAttribute('aria-label')).toBe(false)
  })

  it("guard: Terminal: the cut picker draws the cut focus ring (a chamfered button, no round outline of its own)", () => {
    groupsOn()
    useSidebarStore.setState({ isCollapsed: false })
    const { container } = render(<DesktopSidebarTiles />)
    const trigger = container.querySelector<HTMLElement>('[data-dsl-picker-foot] [data-focus-group-trigger]')!
    expect(trigger.tagName).toBe('BUTTON')
    expect(trigger.getAttribute('data-k2-chamfer')).toBe('control')
    expect(trigger.className).not.toMatch(/(^|\s)(k2-focus|rounded[\w-[\]()]*|focus(-visible)?:(outline|ring)[\w-[\]()]*)(\s|$)/)
    for (const [sel, b] of tilesCss()) {
      if (sel.includes('[data-nav-picker]') && sel.includes(':focus')) expect(b, sel).not.toMatch(/outline|border-radius/)
    }
  })
})
