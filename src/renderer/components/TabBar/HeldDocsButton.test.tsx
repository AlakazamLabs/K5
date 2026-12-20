// @vitest-environment jsdom
//
// The tab bar's held-docs button and its list: quiet at 0, a badge for the
// docs agents hold with no tab, a menu grouped by agent, Escape back to the
// button, and Open through the person's own file-open door.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
const h = vi.hoisted(() => ({ fetch: vi.fn() }))
vi.mock('@/lib/held-docs/held-docs-source', () => ({ fetchHeldDocs: h.fetch }))

import { create } from 'zustand'
import { HeldDocsButtonFor } from './HeldDocsButton'
import { resetHeldDocsFeedForTests, setHeldDocsFirstReadMsForTests } from '@/stores/held-docs-feed'
import { fakeScope } from '@/test-utils/fake-scope'
import type { Room } from '@/stores/room'

const NOW = Date.now()
const agent = (id: string, name: string, extra: Record<string, unknown> = {}) => ({ id, name, workspaceName: null, sidecar: null, role: 'editor', lastEditMs: null, openedAt: NOW - 12 * 60_000, claims: 0, editing: false, ...extra })
const FEED = {
  revision: 3,
  docs: [
    { path: 'README.md', hasTab: false, agents: [agent('agent:p-quill', 'Quill', { lastEditMs: NOW - 5_000, editing: true }), agent('agent:p-harbor', 'Harbor')] },
    { path: 'plan.md', hasTab: true, agents: [agent('agent:p-quill', 'Quill')] },
    { path: 'notes/setup.md', hasTab: false, agents: [agent('agent:p-harbor', 'Harbor')] },
  ],
}

const ROOT = '/home/alex/projects/website'
type FakeTab = { id: string; paneGroups: Map<string, { items: { type: string; data: { filePath: string } }[] }> }
const fileTab = (abs: string): FakeTab => ({ id: abs, paneGroups: new Map([['pg', { items: [{ type: 'file-viewer', data: { filePath: abs } }] }]]) })
const openFileAsTab = vi.fn()
// The workspace's tabs store, as the button and the list read it: Open adds
// the file's tab, as the real store does.
const tabs = create<{ tabs: FakeTab[]; extraGroups: { tabs: FakeTab[] }[]; openFileAsTab: (p: string) => void }>((set) => ({
  tabs: [],
  extraGroups: [],
  openFileAsTab: (p: string) => {
    openFileAsTab(p)
    set((s) => ({ tabs: s.tabs.some((t) => t.id === p) ? s.tabs : [...s.tabs, fileTab(p)] }))
  },
}))
// Quill's and Harbor's own workspaces, with their sidebar colours.
const projects = create(() => ({ projects: [{ id: 'p-quill', color: '#7c3aed' }, { id: 'p-harbor', color: '#b45309' }] }))
const room = { scope: fakeScope('studio.example.k2.dev'), tabs, projects } as unknown as Room

async function show(feed: unknown): Promise<HTMLButtonElement> {
  if (feed !== undefined) h.fetch.mockResolvedValue(feed)
  render(<HeldDocsButtonFor room={room} workspace="p-website" root={ROOT} />)
  await act(async () => {
    for (let i = 0; i < 5; i++) await Promise.resolve()
  })
  return document.querySelector('[data-held-docs-button]') as HTMLButtonElement
}

beforeEach(() => {
  setHeldDocsFirstReadMsForTests(0)
  h.fetch.mockReset()
  openFileAsTab.mockReset()
  tabs.setState({ tabs: [], extraGroups: [] })
})
afterEach(() => {
  cleanup()
  resetHeldDocsFeedForTests()
})

describe('the held-docs button', () => {
  it('guard: is a quiet icon at 0 (no badge, muted ink), still reachable and named', async () => {
    const btn = await show({ revision: 1, docs: [{ path: 'plan.md', hasTab: true, agents: [agent('agent:p-quill', 'Quill', { claims: 1 })] }] })
    expect(btn).not.toBeNull()
    expect(btn.getAttribute('data-count')).toBe('0')
    expect(screen.queryByTestId('held-docs-badge')).toBeNull()
    expect(btn.className.split(/\s+/)).toContain('text-[var(--color-text-muted)]')
    expect(btn.tabIndex).toBe(0)
    expect(btn.getAttribute('aria-label')).toBe('No docs open by agents without a tab')
    // The same words as a hover tip, before it's pressed.
    expect(btn.getAttribute('title')).toBe('No docs open by agents without a tab')
  })

  it('counts the docs with no tab, and says so in its name', async () => {
    const btn = await show(FEED)
    expect(screen.getByTestId('held-docs-badge').textContent).toBe('2')
    expect(btn.getAttribute('aria-label')).toBe('Docs agents have open without a tab (2)')
    expect(btn.getAttribute('title')).toBe('Docs agents have open without a tab (2)')
    // Quill edited README.md 5 s ago: the badge takes the accent.
    expect(screen.getByTestId('held-docs-badge').hasAttribute('data-editing')).toBe(true)
  })

  it('guard: the accent badge is the primary button\'s pair (accent fill, on-accent ink), 4.5:1 in every look', async () => {
    await show(FEED)
    const cls = screen.getByTestId('held-docs-badge').className.split(/\s+/)
    expect(cls).toContain('bg-[var(--color-accent-fill)]')
    expect(cls).toContain('text-[var(--color-on-accent)]')
    expect(cls).not.toContain('bg-[var(--color-accent)]')
  })

  it('guard: a doc this workspace already has a tab for leaves the count at once', async () => {
    const btn = await show(FEED)
    expect(btn.getAttribute('data-count')).toBe('2')
    fireEvent.click(btn)
    fireEvent.click(document.querySelector('[data-held-docs-group="agent:p-quill"] [data-held-doc-row="README.md"]') as HTMLElement)
    // The daemon hasn't answered yet: the layout store holds the tab, so it's 1.
    expect(btn.getAttribute('data-count')).toBe('1')
    expect(btn.getAttribute('aria-label')).toBe('Docs agents have open without a tab (1)')
    // Quill was the one editing, in README.md: the badge goes quiet.
    expect(screen.getByTestId('held-docs-badge').hasAttribute('data-editing')).toBe(false)
    // And the list says so too.
    fireEvent.click(btn)
    expect(document.querySelector('[data-held-docs-group="agent:p-quill"] [data-held-doc-row="README.md"]')?.hasAttribute('data-has-tab')).toBe(true)
    expect(document.querySelector('[data-held-docs-list]')?.textContent).toContain('1 open without a tab')
  })

  it('shows pressed while its list is open', async () => {
    const btn = await show(FEED)
    expect(btn.hasAttribute('data-open')).toBe(false)
    fireEvent.click(btn)
    expect(btn.hasAttribute('data-open')).toBe(true)
    expect(btn.className.split(/\s+/)).toContain('bg-[var(--color-bg-elevated)]')
  })

  it('guard: list rows carry the shared focus ring inside a menu box, and Down arrow opens it from the button', async () => {
    const btn = await show(FEED)
    btn.focus()
    fireEvent.keyDown(btn, { key: 'ArrowDown' })
    const items = screen.getAllByRole('menuitem')
    expect(document.activeElement).toBe(items[0])
    for (const it of items) {
      // On the lit row the action takes the primary ink (the accent as text is
      // under 4.5:1 on the lit fill in Glass dark).
      const action = it.querySelector('[data-held-doc-action]') as HTMLElement
      expect(it.className.split(/\s+/)).toContain('group')
      expect(action.className.split(/\s+/)).toEqual(expect.arrayContaining(['group-focus-visible:text-[var(--color-text-primary)]', 'group-hover:text-[var(--color-text-primary)]']))
      expect(it.hasAttribute('data-k2-focus')).toBe(true)
      expect(it.hasAttribute('data-k2-menu-row')).toBe(true)
      expect(it.closest('[data-k2-menu]')).not.toBeNull()
    }
  })

  it('guard: the list is a menu grouped by agent; Escape gives focus back to the button', async () => {
    const btn = await show(FEED)
    btn.focus()
    fireEvent.click(btn)
    const menu = screen.getByRole('menu')
    expect(btn.getAttribute('aria-expanded')).toBe('true')
    const groups = Array.from(menu.querySelectorAll('[role="group"]')).map((g) => g.getAttribute('aria-label'))
    expect(groups).toEqual(['Harbor', 'Quill'])
    // README.md is held by both: it shows under each.
    expect(menu.querySelectorAll('[data-held-doc-row="README.md"]')).toHaveLength(2)
    const items = screen.getAllByRole('menuitem')
    expect(document.activeElement).toBe(items[0])
    fireEvent.keyDown(items[0], { key: 'ArrowDown' })
    expect(document.activeElement).toBe(items[1])
    fireEvent.keyDown(items[1], { key: 'Escape' })
    expect(screen.queryByRole('menu')).toBeNull()
    expect(document.activeElement).toBe(btn)
  })

  it('shows Editing with the agent\'s colour, Viewing muted, and since', async () => {
    const btn = await show(FEED)
    fireEvent.click(btn)
    const quill = document.querySelector('[data-held-docs-group="agent:p-quill"] [data-held-doc-row="README.md"]') as HTMLElement
    const harbor = document.querySelector('[data-held-docs-group="agent:p-harbor"] [data-held-doc-row="README.md"]') as HTMLElement
    expect(quill.textContent).toContain('Editing')
    // Quill's own colour, its sidebar avatar's.
    expect((quill.querySelector('[data-held-doc-dot]') as HTMLElement).style.backgroundColor).toBe('rgb(124, 58, 237)')
    expect(harbor.textContent).toContain('Viewing')
    expect(harbor.querySelector('[data-held-doc-dot]')).toBeNull()
    expect(quill.querySelector('[data-held-doc-since]')?.textContent).toBe('for 12 min')
    // The folder reads as a place, not part of the name.
    expect(document.querySelector('[data-held-doc-row="notes/setup.md"]')?.textContent).toContain('in notes')
  })

  it('guard: each agent takes its own sidebar colour, the same in every list', async () => {
    const btn = await show(FEED)
    fireEvent.click(btn)
    expect(document.querySelector('[data-held-docs-group="agent:p-quill"]')?.getAttribute('data-agent-colour')).toBe('#7c3aed')
    expect(document.querySelector('[data-held-docs-group="agent:p-harbor"]')?.getAttribute('data-agent-colour')).toBe('#b45309')
  })

  it('Open goes through the file tab store, under the workspace folder', async () => {
    const btn = await show(FEED)
    fireEvent.click(btn)
    fireEvent.click(document.querySelector('[data-held-docs-group="agent:p-harbor"] [data-held-doc-row="notes/setup.md"]') as HTMLElement)
    expect(openFileAsTab).toHaveBeenCalledWith(`${ROOT}/notes/setup.md`)
    expect(screen.queryByRole('menu')).toBeNull()
  })

  it('guard: a row whose doc already has a tab shows that tab (the same open, which focuses it)', async () => {
    const btn = await show(FEED)
    fireEvent.click(btn)
    const row = document.querySelector('[data-held-doc-row="plan.md"]') as HTMLElement
    expect(row.hasAttribute('data-has-tab')).toBe(true)
    expect(row.getAttribute('aria-label')).toMatch(/^Show plan\.md/)
    fireEvent.click(row)
    expect(openFileAsTab).toHaveBeenCalledWith(`${ROOT}/plan.md`)
  })

  it('guard: Tab leaves the list for the next control, Shift+Tab for the button; never the page body', async () => {
    h.fetch.mockResolvedValue(FEED)
    render(
      <>
        <HeldDocsButtonFor room={room} workspace="p-website" root={ROOT} />
        <button type="button" data-next="">next</button>
      </>,
    )
    await act(async () => {
      for (let i = 0; i < 5; i++) await Promise.resolve()
    })
    const btn = document.querySelector('[data-held-docs-button]') as HTMLButtonElement
    btn.focus()
    fireEvent.keyDown(btn, { key: 'ArrowDown' })
    fireEvent.keyDown(screen.getAllByRole('menuitem')[0], { key: 'Tab' })
    expect(screen.queryByRole('menu')).toBeNull()
    expect(document.activeElement).toBe(document.querySelector('[data-next]'))
    btn.focus()
    fireEvent.keyDown(btn, { key: 'ArrowDown' })
    const items = screen.getAllByRole('menuitem')
    fireEvent.keyDown(items[items.length - 1], { key: 'Tab', shiftKey: true })
    expect(screen.queryByRole('menu')).toBeNull()
    expect(document.activeElement).toBe(btn)
  })

  it('guard: opened before an answer it says it is checking and asks now; never "none"', async () => {
    h.fetch.mockImplementation(() => new Promise(() => {}))
    const btn = await show(undefined)
    h.fetch.mockClear()
    h.fetch.mockImplementation(() => new Promise(() => {}))
    fireEvent.click(btn)
    const box = document.querySelector('[data-held-docs-note]') as HTMLElement
    expect(box.getAttribute('data-held-docs-note')).toBe('loading')
    expect(box.textContent).toContain('Checking')
    expect(box.textContent).not.toContain('No agent has a doc open')
    // Not named with a count before there is one.
    expect(btn.getAttribute('aria-label')).toBe('Docs agents have open without a tab')
  })

  it('guard: a failed read says so and offers Try again, which reads again', async () => {
    h.fetch.mockRejectedValue(new Error('offline'))
    const btn = await show(undefined)
    fireEvent.click(btn)
    await act(async () => {
      for (let i = 0; i < 5; i++) await Promise.resolve()
    })
    const box = document.querySelector('[data-held-docs-note]') as HTMLElement
    expect(box.getAttribute('data-held-docs-note')).toBe('error')
    expect(box.textContent).not.toContain('No agent has a doc open')
    h.fetch.mockClear()
    h.fetch.mockResolvedValue(FEED)
    fireEvent.click(screen.getByText('Try again'))
    await act(async () => {
      for (let i = 0; i < 5; i++) await Promise.resolve()
    })
    expect(h.fetch).toHaveBeenCalledTimes(1)
    expect(screen.getByRole('menu')).toBeTruthy()
  })

  it('an empty list says so plainly', async () => {
    const btn = await show({ revision: 1, docs: [] })
    fireEvent.click(btn)
    expect(screen.getByRole('dialog').textContent).toContain('No agent has a doc open right now.')
    fireEvent.keyDown(document.activeElement as HTMLElement, { key: 'Escape' })
    expect(document.activeElement).toBe(btn)
  })
})
