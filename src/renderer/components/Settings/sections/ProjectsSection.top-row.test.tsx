// @vitest-environment jsdom

// Settings → Workspaces / Agents, the list's top row: "Workspace settings" is
// the shared quiet button (its edge and fill), with the cog before the words,
// in both layouts. Side by side, it and the sort button wear the primary ink at
// rest (so they read as buttons, not as the search field); chosen, Workspace
// settings keeps aria-current and adds the accent edge. On the single page they
// keep their neighbours' ink. The sort menu's trigger is up/down arrows, not
// the "…" dots, in both layouts, and still opens the sort menu.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
vi.mock('@/lib/daemon-settings', () => ({ settingsGet: vi.fn(async () => ({})), settingsUpdate: vi.fn(async () => ({})), settingsReset: vi.fn() }))
vi.mock('@/components/Presence/PresenceKickButton', () => ({ fetchViewerRole: vi.fn(async () => 'owner') }))

import { ProjectsSection, WORKSPACES_TWO_COLUMN_MIN_PX } from './ProjectsSection'
import { useFocusGroupsStore } from '@/stores/focus-groups'
import { useProjectsStore } from '@/stores/projects'
import { useSettingsStore } from '@/stores/settings'

// jsdom has no layout: the pane's width is set here, and read by the section.
let paneWidth = 1200
const realClientWidth = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientWidth')
class FakeResizeObserver {
  observe(): void {}
  unobserve(): void {}
  disconnect(): void {}
}

function workspace(id: string, name: string, extra: Record<string, unknown> = {}): Record<string, unknown> {
  return { id, name, path: `/home/alex/agents/${name}`, color: '#3b82f6', workspaces: [], pinned: 0, focusGroupId: null, ...extra }
}

beforeEach(() => {
  paneWidth = 1200
  Object.defineProperty(HTMLElement.prototype, 'clientWidth', {
    configurable: true,
    get(this: HTMLElement) { return this.dataset.workspacesLayout ? paneWidth : 0 },
  })
  vi.stubGlobal('ResizeObserver', FakeResizeObserver)
  useSettingsStore.setState({ initialProjectId: null, projectsPage: null, initialWorkspaceTab: null })
  useFocusGroupsStore.setState({ focusGroups: [{ id: 'g1', name: 'Labs', color: null, tabOrder: 0 }], focusGroupsEnabled: true } as never)
  useProjectsStore.setState({ projects: [workspace('a', 'atlas', { focusGroupId: 'g1' }), workspace('d', 'delta')] } as never)
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  if (realClientWidth) Object.defineProperty(HTMLElement.prototype, 'clientWidth', realClientWidth)
  useSettingsStore.setState({ initialProjectId: null, initialWorkspaceTab: null, projectsPage: null })
  useFocusGroupsStore.setState({ focusGroups: [], focusGroupsEnabled: false } as never)
  useProjectsStore.setState({ projects: [] } as never)
})

const INK = 'text-[var(--color-text-primary)]!'

/** The cog sits before the words. */
function expectCog(entry: HTMLElement): void {
  const icon = entry.querySelector('svg[data-k2-icon="settings"]')
  expect(icon).toBeTruthy()
  expect(icon!.getAttribute('width')).toBe('14')
  expect(entry.className).toContain('gap-2')
  // First inside the button, the words after it.
  expect(entry.firstElementChild).toBe(icon)
  expect(entry.textContent?.trim()).toBe('Workspace settings')
}

/** The sort trigger draws the up/down arrows and not the three dots. */
function expectArrows(trigger: HTMLElement): void {
  expect(trigger.querySelector('svg.lucide-arrow-up-down')).toBeTruthy()
  expect(trigger.querySelectorAll('circle')).toHaveLength(0)
}

async function opensSortMenu(trigger: HTMLElement): Promise<void> {
  await act(async () => { fireEvent.click(trigger) })
  const menu = await screen.findByRole('menu', { name: 'Sort workspaces' })
  expect(within(menu).getByRole('menuitem', { name: /Sort workspaces A–Z/ })).toBeTruthy()
  expect(within(menu).getByRole('menuitem', { name: /Sort focus groups A–Z/ })).toBeTruthy()
}

describe('side by side: the top row', () => {
  it('guard: Workspace settings is the shared quiet button, with the cog before the words', () => {
    render(<ProjectsSection />)
    expect(document.querySelector('[data-workspaces-layout="two-column"]')).toBeTruthy()
    const entry = screen.getByRole('button', { name: 'Workspace settings' })
    expect(entry).toBe(screen.getByTestId('workspace-settings-entry'))
    // The shared Button: its own marker, and the quiet variant's edge.
    expect(entry.getAttribute('data-k2-button')).toBe('sm')
    expect(entry.className).toContain('border-[var(--color-control-edge)]')
    expect(entry.className).toContain('h-8')
    expectCog(entry)
  })

  it('guard: at rest the pair wears the primary ink; chosen differs from rest by the accent edge and tint', () => {
    render(<ProjectsSection />)
    const entry = screen.getByRole('button', { name: 'Workspace settings' })
    const sort = screen.getByRole('button', { name: 'Sort workspaces' })
    expect(entry.className).toContain(INK)
    expect(sort.className).toContain(INK)
    const rest = entry.className
    fireEvent.click(entry)
    expect(entry.className).toContain(INK)
    expect(entry.className).not.toBe(rest)
    expect(entry.className).toContain('bg-[color-mix(in_srgb,var(--color-accent)_12%,transparent)]!')
  })

  it('guard: chosen, it keeps aria-current and takes the accent edge; another pick clears both', () => {
    render(<ProjectsSection />)
    const entry = screen.getByRole('button', { name: 'Workspace settings' })
    expect(entry.getAttribute('aria-current')).toBeNull()
    expect(entry.className).not.toContain('border-[var(--color-accent-text)]')
    fireEvent.click(entry)
    expect(entry.getAttribute('aria-current')).toBe('true')
    expect(entry.className).toContain('border-[var(--color-accent-text)]!')
    fireEvent.click(document.querySelector<HTMLElement>('[data-settings-project-id="a"]')!)
    expect(entry.getAttribute('aria-current')).toBeNull()
    expect(entry.className).not.toContain('border-[var(--color-accent-text)]')
  })

  it('guard: the sort trigger is up/down arrows, a square as tall as its neighbour, and opens the sort menu', async () => {
    render(<ProjectsSection />)
    const trigger = screen.getByRole('button', { name: 'Sort workspaces' })
    expectArrows(trigger)
    expect(trigger.getAttribute('data-k2-button')).toBe('sm')
    expect(trigger.className).toContain('h-8')
    expect(trigger.className).toContain('w-8')
    await opensSortMenu(trigger)
  })
})

describe('one page at a time: the header', () => {
  it('guard: Workspace settings has the cog; the sort trigger is up/down arrows, a square as tall as it, and opens the sort menu; both keep their neighbours’ ink', async () => {
    paneWidth = WORKSPACES_TWO_COLUMN_MIN_PX - 100
    render(<ProjectsSection />)
    expect(document.querySelector('[data-workspaces-layout="single"]')).toBeTruthy()
    const entry = screen.getByRole('button', { name: 'Workspace settings' })
    expect(entry.getAttribute('data-k2-button')).toBe('sm')
    const trigger = screen.getByRole('button', { name: 'Sort workspaces' })
    expectArrows(trigger)
    // The same cog as side by side; the ink stays its neighbours' (+ Group).
    expectCog(entry)
    const group = screen.getByRole('button', { name: 'New group' })
    for (const el of [entry, trigger, group]) expect(el.className).not.toContain(INK)
    // One line of the label's text plus the button's padding and edge, both ways.
    expect(trigger.className).toContain('h-[calc(1lh+10px)]')
    expect(trigger.className).toContain('w-[calc(1lh+10px)]')
    await opensSortMenu(trigger)
  })
})
