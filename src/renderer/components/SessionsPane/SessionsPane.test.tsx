// @vitest-environment jsdom
// The floating Sessions pane's list: Primary in its own group, a divider,
// "Sidecars", a collapsed "Other"; a listbox (↑/↓, Home/End, Enter); the
// footer from the roster; ⋯ and right-click open the row menu.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { SessionsPaneView } from './SessionsPane'
import { buildSessionsModel } from '@/lib/sessions-model'
import type { RosterRow } from '@/stores/session-roster'

afterEach(cleanup)

function row(over: Partial<RosterRow>): RosterRow {
  return {
    address: null, handle: null, role: 'sidecar', cli: 'claude', preset: 'claude', state: 'idle', lastActiveAt: null,
    title: null, brief: null, conversationId: null, sessionId: null, agentName: 'tab-x', paneGroupId: null,
    worktree: null, branch: null, openedBy: null, attached: false, you: false, ...over,
  }
}

const MODEL = buildSessionsModel({
  rows: [
    row({ role: 'main', agentName: 'p-website', address: 'website' }),
    row({ agentName: 'tab-pg1', handle: 'reviewer', address: 'website/reviewer', state: 'waiting' }),
    row({ agentName: 'tab-pg2', handle: 'test-runner', cli: 'codex', state: 'working' }),
    row({ agentName: 'tab-pg3', handle: 'docs', role: 'chat' }),
    row({ agentName: 'tab-pg4', handle: 'fix-nav', role: 'worktree', branch: 'fix/nav' }),
  ],
  ended: [],
  sidecars: { live: 3, cap: 8 },
  activity: { rows: new Map(), unseenDone: new Map() },
  unread: () => null,
  nowMs: Date.now(),
})

function pane(over: Partial<React.ComponentProps<typeof SessionsPaneView>> = {}) {
  const props = {
    model: MODEL,
    shownAgent: 'p-website',
    workspaceName: 'website',
    onPick: vi.fn(),
    onMenu: vi.fn(),
    onNew: vi.fn(),
    onMinimize: vi.fn(),
    ...over,
  }
  render(<SessionsPaneView {...props} />)
  return props
}

describe('SessionsPaneView', () => {
  it('guard: Primary first in its own group, then a divider, Sidecars, and Other collapsed with a count', () => {
    pane()
    const list = screen.getByRole('listbox', { name: 'Sessions in website' })
    const groups = within(list).getAllByRole('group')
    expect(groups.map((g) => g.getAttribute('aria-label'))).toEqual(['Primary', 'Sidecars', 'Other'])
    expect(within(groups[0]).getAllByRole('option').map((o) => o.getAttribute('data-session'))).toEqual(['p-website'])
    expect(within(list).getAllByRole('separator')).toHaveLength(1)
    expect(within(groups[1]).getAllByRole('option').map((o) => o.getAttribute('data-session'))).toEqual(['tab-pg1', 'tab-pg2', 'tab-pg3'])
    // Other is collapsed: its rows aren't options until it opens.
    expect(within(groups[2]).queryAllByRole('option')).toHaveLength(0)
    const toggle = screen.getByRole('button', { name: /Other/ })
    expect(toggle.getAttribute('aria-expanded')).toBe('false')
    expect(toggle.textContent).toContain('1')
    fireEvent.click(toggle)
    expect(within(groups[2]).getAllByRole('option').map((o) => o.getAttribute('data-session'))).toEqual(['tab-pg4'])
    // The header: Sessions and the count; + and minimize.
    expect(screen.getByText('Sessions')).not.toBeNull()
    expect(screen.getByRole('button', { name: 'New session' })).not.toBeNull()
    expect(screen.getByRole('button', { name: 'Minimize Sessions' })).not.toBeNull()
  })

  it('guard: the shown session is the selected option; rows say their state', () => {
    pane({ shownAgent: 'tab-pg2' })
    const sel = screen.getAllByRole('option').filter((o) => o.getAttribute('aria-selected') === 'true')
    expect(sel.map((o) => o.getAttribute('data-session'))).toEqual(['tab-pg2'])
    expect(screen.getByText('Needs you')).not.toBeNull()
    expect(screen.getByText('Working')).not.toBeNull()
  })

  it('guard: listbox keys move and Enter swaps', () => {
    const p = pane()
    const list = screen.getByRole('listbox')
    list.focus()
    // Starts on the shown row.
    expect(list.getAttribute('aria-activedescendant')).toContain('p-website')
    fireEvent.keyDown(list, { key: 'ArrowDown' })
    expect(list.getAttribute('aria-activedescendant')).toContain('tab-pg1')
    fireEvent.keyDown(list, { key: 'ArrowDown' })
    fireEvent.keyDown(list, { key: 'Enter' })
    expect(p.onPick).toHaveBeenLastCalledWith(expect.objectContaining({ agentName: 'tab-pg2' }))
    fireEvent.keyDown(list, { key: 'End' })
    expect(list.getAttribute('aria-activedescendant')).toContain('tab-pg3')
    fireEvent.keyDown(list, { key: 'Home' })
    expect(list.getAttribute('aria-activedescendant')).toContain('p-website')
    fireEvent.keyDown(list, { key: 'ArrowUp' })
    expect(list.getAttribute('aria-activedescendant')).toContain('p-website')
    fireEvent.keyDown(list, { key: ' ' })
    expect(p.onPick).toHaveBeenLastCalledWith(expect.objectContaining({ agentName: 'p-website' }))
  })

  it('a click swaps; ⋯ and right-click open the row menu', () => {
    const p = pane()
    fireEvent.click(screen.getAllByRole('option')[1])
    expect(p.onPick).toHaveBeenLastCalledWith(expect.objectContaining({ agentName: 'tab-pg1' }))
    fireEvent.click(screen.getByRole('button', { name: 'More for reviewer' }))
    expect(p.onMenu).toHaveBeenLastCalledWith(expect.objectContaining({ agentName: 'tab-pg1' }))
    fireEvent.contextMenu(screen.getAllByRole('option')[2])
    expect(p.onMenu).toHaveBeenLastCalledWith(expect.objectContaining({ agentName: 'tab-pg2' }))
    fireEvent.click(screen.getByRole('button', { name: 'Minimize Sessions' }))
    expect(p.onMinimize).toHaveBeenCalled()
  })

  it('guard: a sidecar row shows its tool icon, name, friendly model and idle time; no letter, tool name or preview', () => {
    const NOW = Date.now()
    const model = buildSessionsModel({
      rows: [
        row({ role: 'main', agentName: 'p-website', address: 'website', model: 'claude-opus-5-5', state: 'working' }),
        row({
          agentName: 'tab-g1',
          handle: 'grader-words',
          model: 'claude-opus-5-5',
          lastActiveAt: (NOW - 4 * 86_400_000) / 1000,
          title: 'brief: You are an independent design grader',
        }),
        row({ agentName: 'tab-g2', handle: 'helper', cli: 'codex', preset: 'codex' }),
      ],
      ended: [],
      sidecars: { live: 2, cap: 8 },
      activity: { rows: new Map(), unseenDone: new Map() },
      unread: () => null,
      nowMs: NOW,
    })
    pane({ model, shownAgent: 'p-website', primaryPicture: (size) => <i data-testid="agent-face" data-size={size} /> })
    const opt = (name: string) => screen.getAllByRole('option').find((o) => o.getAttribute('data-session') === name)!
    // What shows: the text without the screen-reader-only words.
    const text = (o: HTMLElement) => {
      const c = o.querySelector('[data-session-text]')!.cloneNode(true) as HTMLElement
      c.querySelectorAll('.sr-only').forEach((n) => n.remove())
      return c.textContent ?? ''
    }
    const heard = (o: HTMLElement) => Array.from(o.querySelectorAll('[data-session-tool-name]')).map((n) => n.textContent)

    const g = opt('tab-g1')
    const pic = g.querySelector('[data-session-avatar]')!
    expect(pic.getAttribute('data-session-picture')).toBe('tool')
    expect(pic.querySelector('svg')).not.toBeNull()
    // The slot holds the icon only: no letter in it.
    expect(Array.from(pic.childNodes).some((n) => n.nodeType === Node.TEXT_NODE && n.textContent?.trim())).toBe(false)
    expect(text(g)).toContain('grader-words')
    expect(text(g)).toContain('Opus 5.5')
    expect(text(g)).toContain('Idle 4d')
    expect(text(g)).not.toMatch(/Claude|claude-opus|·|independent design grader/)
    // The name's tip carries the whole name, for when it's cut short.
    expect(g.querySelector('[data-session-name]')!.getAttribute('title')).toBe('grader-words')
    expect(g.querySelector('[data-session-l3]')).toBeNull()
    // The model's tip carries it whole, for when it's cut short.
    expect(g.querySelector('[data-session-model]')!.getAttribute('title')).toBe('Opus 5.5')
    // The icon is hidden from screen readers, so they hear the tool's name
    // instead: never drawn.
    expect(heard(g)).toEqual([', Claude'])
    expect(g.querySelector('[data-session-tool-name]')!.className).toBe('sr-only')

    // No model: one line, and still no tool name.
    const h = opt('tab-g2')
    expect(h.querySelector('[data-session-l2]')).toBeNull()
    expect(text(h)).not.toMatch(/Codex/i)
    expect(heard(h)).toEqual([', Codex'])

    // Primary: the agent's own face, its state; the model, never the maker.
    // (No name known here: it reads Primary.)
    const p = opt('p-website')
    const face = p.querySelector('[data-session-avatar]')!
    expect(face.getAttribute('data-session-picture')).toBe('agent')
    expect(within(face as HTMLElement).getByTestId('agent-face').getAttribute('data-size')).toBe('26')
    expect(text(p)).toContain('Primary')
    expect(text(p)).toContain('Working')
    expect(text(p)).toContain('Opus 5.5')
    expect(text(p)).not.toMatch(/Claude/)
    // Its face is the agent's, not a tool's: no tool name for it.
    expect(heard(p)).toEqual([])
  })

  it('guard: the Primary row shows the agent\'s own name and no pin; its group and tip say the name too', () => {
    const model = buildSessionsModel({
      rows: [row({ role: 'main', agentName: 'p-website', address: 'website', state: 'working' }), row({ agentName: 'tab-g1', handle: 'grader-words' })],
      ended: [],
      sidecars: { live: 1, cap: 8 },
      activity: { rows: new Map(), unseenDone: new Map() },
      unread: () => null,
      nowMs: Date.now(),
      primaryName: 'website',
    })
    pane({ model, shownAgent: 'p-website' })
    const p = screen.getAllByRole('option').find((o) => o.getAttribute('data-session') === 'p-website')!
    const name = p.querySelector('[data-session-name]')!
    expect(name.textContent).toBe('website')
    expect(name.getAttribute('title')).toBe('website')
    expect(p.textContent).not.toContain('Primary')
    expect(p.querySelector('[data-session-pin]')).toBeNull()
    // Screen readers hear the role and the name; the visible text is the name.
    expect(screen.getAllByRole('group').map((g) => g.getAttribute('aria-label'))).toEqual(['Primary: website', 'Sidecars'])
    expect(screen.getByRole('button', { name: 'More for website' })).not.toBeNull()
    // Nothing in the row module draws a pin any more.
    expect(readFileSync(join(__dirname, 'SessionRow.tsx'), 'utf8')).not.toMatch(/PinIcon|data-session-pin/)
  })

  it('guard: each state shows the nav\'s glyph and its word only; stuck states never pass for idle or working', () => {
    const NOW = Date.now()
    const live = (agentName: string, display: string) => ({
      sessionId: `s-${agentName}`, agentName, projectId: 'p-website', workspacePath: '/w/website', harness: 'claude', display,
      lead: { state: 'idle', outcome: 'none', since: NOW - 60_000, promptId: null },
      children: { subagents: 0, shells: 0, monitors: 0, crons: 0, unknown: 0, owed: 0, waiting: 0 },
      turnStartedAt: NOW - 60_000, evidenceAt: NOW - 60_000, evidenceSource: 'hook', reason: 'tool_running', staleSince: null, confirmed: true, rev: 1,
    })
    const rows = new Map(
      ([['tab-w', 'working'], ['tab-n', 'waiting'], ['tab-m', 'monitoring'], ['tab-s', 'unverifiable'], ['tab-f', 'idle'], ['tab-i', 'idle']] as const).map(
        ([a, d]) => [`s-${a}`, live(a, d)],
      ),
    )
    const model = buildSessionsModel({
      rows: ['tab-w', 'tab-n', 'tab-m', 'tab-s', 'tab-f', 'tab-i'].map((a) => row({ agentName: a, handle: a, sessionId: `s-${a}` })),
      ended: [],
      sidecars: null,
      activity: {
        rows: rows as unknown as Parameters<typeof buildSessionsModel>[0]['activity']['rows'],
        unseenDone: new Map([['s-tab-f', { at: NOW, agentName: 'tab-f', projectId: 'p-website', workspacePath: '/w/website', outcome: 'failure' as const }]]),
      },
      unread: () => null,
      nowMs: NOW,
    })
    pane({ model, shownAgent: null })
    const state = (a: string) => screen.getAllByRole('option').find((o) => o.getAttribute('data-session') === a)!.querySelector('[data-session-state]')!
    const expectState = (a: string, word: string, glyph: string | null) => {
      const s = state(a)
      expect(s.textContent, a).toBe(word)
      const g = s.querySelector('[data-session-glyph]')
      expect(g?.getAttribute('data-session-glyph') ?? null, a).toBe(glyph)
    }
    expectState('tab-w', 'Working', 'working')
    expect(state('tab-w').querySelector('[data-agent-working]')).not.toBeNull()
    expectState('tab-n', 'Needs you', 'needs-you')
    expect(state('tab-n').querySelector('[data-status-shape="triangle"]')).not.toBeNull()
    expectState('tab-m', 'Monitoring', 'monitoring')
    expectState('tab-s', 'No update', 'no-update')
    expect(state('tab-s').querySelector('rect[stroke-dasharray]')).not.toBeNull()
    expectState('tab-f', 'Failed', 'failed')
    expectState('tab-i', 'Idle 1m', null)
  })

  it('guard: a tool icon starts at the picture slot\'s left edge, in line with the face above', () => {
    const css = readFileSync(join(__dirname, 'sessions-pane.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
    expect(css).toMatch(/\[data-session-avatar\]\[data-session-picture="tool"\]\s*\{[^}]*justify-content:\s*flex-start/)
  })

  it('guard: the selected row is its filled tile alone: no stripe or edge bar', () => {
    const css = readFileSync(join(__dirname, 'sessions-pane.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
    const blocks = css.split('}').map((b) => {
      const [sel, body = ''] = b.split('{')
      return { parts: sel.split(',').map((x) => x.trim()).filter(Boolean), body }
    })
    const selected = blocks.filter((b) => b.parts.some((p) => /\[data-(session|tray)-row\]\[aria-selected="true"\]/.test(p)))
    expect(selected.length).toBeGreaterThan(0)
    for (const b of selected) {
      for (const p of b.parts) expect(p, p).not.toMatch(/::?(before|after)/)
      expect(b.body, b.parts.join(', ')).not.toMatch(/border(-left)?\s*:|box-shadow|outline/)
    }
    // The fill itself is unchanged.
    expect(css).toMatch(/\[data-session-row\]\[aria-selected="true"\]\s*\{\s*background:\s*var\(--color-row-hover\);\s*\}/)
    // The selected row draws no extra element for a bar either.
    pane({ shownAgent: 'tab-pg2' })
    const sel = screen.getAllByRole('option').find((o) => o.getAttribute('aria-selected') === 'true')!
    expect(sel.querySelector('[data-session-rail], [data-session-bar]')).toBeNull()
  })

  it('guard: the stylesheet keeps no letter avatar or preview line', () => {
    const css = readFileSync(join(__dirname, 'sessions-pane.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
    expect(css).not.toMatch(/data-session-l3|data-session-cli/)
    // Rows stay an easy target however short they get.
    expect(css).toMatch(/\[data-session-row\]\s*\{[^}]*min-height:\s*44px/)
  })

  it('guard: at 200px a long name gives way (cut in the middle, with an ellipsis); the state and the time never do', () => {
    const css = readFileSync(join(__dirname, 'sessions-pane.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
    const block = (sel: string): string => {
      const at = css.search(new RegExp(`(^|\\n)${sel.replace(/[[\]"=]/g, '\\$&')}\\s*\\{`))
      expect(at, sel).toBeGreaterThanOrEqual(0)
      return css.slice(at, css.indexOf('}', at))
    }
    const name = block('[data-session-name]')
    expect(name).toMatch(/overflow:\s*hidden/)
    expect(name).toMatch(/min-width:\s*0/)
    // The ellipsis is on the name's head: its tail stays whole (middleName.tsx).
    expect(block('[data-name-head]')).toMatch(/text-overflow:\s*ellipsis/)
    const state = block('[data-session-state]')
    expect(state).toMatch(/flex:\s*none/)
    expect(state).toMatch(/white-space:\s*nowrap/)
    expect(block('[data-session-l2] [data-session-age]')).toMatch(/flex:\s*none/)
    // Primary's name is the agent's own, of any length: it gives way too.
    expect(css).not.toMatch(/\[data-kind="primary"\]\s*\[data-session-name\]/)
    // Rows keep 8px beside the picture and at the right.
    const rowRule = block('[data-session-row]')
    expect(rowRule).toMatch(/gap:\s*8px/)
    expect(rowRule).toMatch(/padding:\s*8px 8px 8px 14px/)
  })

  it('guard: footer reads live of cap from the roster', () => {
    pane()
    expect(screen.getByText('3 of 8 sidecars')).not.toBeNull()
    cleanup()
    pane({ model: { ...MODEL, footer: null } })
    expect(screen.queryByText(/sidecars$/)).toBeNull()
  })

  it('guard: ⋯ hides the state from sight only: never display:none, so the focused row still says its state', () => {
    const css = readFileSync(join(__dirname, 'sessions-pane.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
    const blocks = css.split('}').map((b) => {
      const [sel, body = ''] = b.split('{')
      return { parts: sel.split(',').map((x) => x.trim()).filter(Boolean), body }
    })
    const onState = blocks.filter((b) => b.parts.some((p) => /\[data-session-state(=[^\]]*)?\]$/.test(p)))
    expect(onState.length).toBeGreaterThan(0)
    for (const b of onState) expect(b.body, b.parts.join(', ')).not.toMatch(/display:\s*none|visibility:\s*hidden/)
    // The hover, keyboard and open-menu rules clip it out of the row's flow.
    const hidden = onState.filter((b) => b.parts.some((p) => /:hover|:focus-visible|\[data-menu-open\]/.test(p)))
    expect(hidden.length).toBe(1)
    expect(hidden[0].parts.length).toBe(3)
    expect(hidden[0].body).toMatch(/position:\s*absolute/)
    expect(hidden[0].body).toMatch(/clip:\s*rect\(0 0 0 0\)/)
    expect(hidden[0].body).toMatch(/width:\s*1px/)
  })

  it('guard: a working age is heard as "Working for 3m"', () => {
    const NOW = Date.now()
    const live = {
      sessionId: 's-tab-w', agentName: 'tab-w', projectId: 'p-website', workspacePath: '/w/website', harness: 'claude', display: 'working',
      lead: { state: 'working', outcome: 'none', since: NOW - 3 * 60_000, promptId: null },
      children: { subagents: 0, shells: 0, monitors: 0, crons: 0, unknown: 0, owed: 0, waiting: 0 },
      turnStartedAt: NOW - 3 * 60_000, evidenceAt: NOW - 3 * 60_000, evidenceSource: 'hook', reason: '', staleSince: null, confirmed: true, rev: 1,
    }
    const model = buildSessionsModel({
      rows: [row({ agentName: 'tab-w', handle: 'worker', sessionId: 's-tab-w', model: 'claude-opus-5-5' })],
      ended: [],
      sidecars: null,
      activity: { rows: new Map([['s-tab-w', live]]) as unknown as Parameters<typeof buildSessionsModel>[0]['activity']['rows'], unseenDone: new Map() },
      unread: () => null,
      nowMs: NOW,
    })
    pane({ model, shownAgent: null })
    const age = screen.getAllByRole('option')[0].querySelector('[data-session-age]')!
    expect(age.textContent).toBe('Working for 3m')
    expect(age.querySelector('.sr-only')!.textContent).toBe('Working for ')
  })

  it('guard: the ring and ⋯ show for the keyboard (:focus-visible) and hover only, never because a click left focus there', () => {
    const css = readFileSync(join(__dirname, 'sessions-pane.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
    expect(css).not.toMatch(/:focus-within/)
    expect(css).not.toMatch(/:focus\b(?!-)/)
    const blocks = css.split('}').map((b) => {
      const [sel, body = ''] = b.split('{')
      return { parts: sel.split(',').map((x) => x.trim()).filter(Boolean), body }
    })
    // Every rule that shows ⋯ is a hover, a :focus-visible or an open menu.
    const shows = blocks.filter((b) => /display:\s*inline-flex/.test(b.body) && b.parts.some((p) => p.endsWith('[data-session-more]')))
    expect(shows.length).toBeGreaterThan(0)
    for (const b of shows) for (const p of b.parts) expect(p, p).toMatch(/:hover|:focus-visible|\[data-menu-open\]/)
    // The keyboard ring on the active row is :focus-visible only.
    const rings = blocks.filter((b) => /box-shadow/.test(b.body) && b.parts.some((p) => p.includes('[data-active]')))
    expect(rings.length).toBeGreaterThan(0)
    for (const b of rings) for (const p of b.parts) expect(p, p).toMatch(/:focus-visible/)
  })
})
