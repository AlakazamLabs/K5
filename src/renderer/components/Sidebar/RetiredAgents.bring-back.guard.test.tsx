// @vitest-environment jsdom
// The Retired section says a retired agent can come back, fail loud:
//   - the owner or an admin sees "Bring back…" at the right of every row, a
//     native button of its own, in the Tab order, that opens the retire
//     dialog for that agent (jsdom does not turn Enter into a click, so the
//     keyboard part checks what makes the browser do it: a real button that
//     takes focus);
//   - anyone else sees "Ask an admin" there, with no button;
//   - until the role is known, neither shows (no "Ask an admin" flash for an
//     owner), and the row still opens the dialog;
//   - the row itself still opens the dialog.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, within } from '@testing-library/react'

const rights = vi.hoisted(() => ({ supported: true, may: true, known: true }))

vi.mock('@/components/RetireAgentDialog/retire-rights', async (orig) => ({
  ...(await orig<object>()),
  useRetireRights: () => ({ supported: rights.supported, may: rights.may, known: rights.known }),
}))
vi.mock('@/components/Sidebar/ProjectAvatar', () => ({ default: () => <span data-k2-avatar="" /> }))

import RetiredAgents, { ASK_ADMIN_LABEL, ASK_ADMIN_TIP, BRING_BACK_ROW_LABEL } from './RetiredAgents'
import { useProjectsStore } from '@/stores/projects'
import { useRetireAgentDialogStore } from '@/stores/retire-agent-dialog'
import { useHoverTipsStore } from '@/stores/hover-tips'

const GONE = { at: Date.UTC(2026, 11, 18), note: '', successor: '' }
const agent = (id: string, name: string) => ({
  id,
  name,
  handle: id,
  path: `/sample/${id}`,
  color: '#0f766e',
  pinned: 0,
  tabOrder: 0,
  focusGroupId: null,
  iconUrl: null,
  heartbeatEnabled: 0,
  manuallyActive: 0,
  retired: GONE,
  workspaces: [{ id: `w-${id}`, projectId: id }],
})

function unfolded(): HTMLElement {
  // Folded on every render: the section keeps its fold in local storage.
  localStorage.clear()
  const { container } = render(<RetiredAgents onContextMenu={() => undefined} />)
  const section = container.querySelector('[data-nav-section="retired"]') as HTMLElement
  fireEvent.click(section.querySelector('button[aria-expanded]') as HTMLElement)
  return section
}

describe('retired agents: bring back from the row', () => {
  let opened: ReturnType<typeof vi.fn>
  beforeEach(() => {
    localStorage.clear()
    rights.supported = true
    rights.may = true
    rights.known = true
    useHoverTipsStore.setState({ shown: true })
    opened = vi.fn()
    useRetireAgentDialogStore.setState({ open: opened } as never)
    useProjectsStore.setState({
      projects: [agent('website-bot', 'Website Bot'), agent('docs-helper', 'Docs Helper')],
    } as unknown as Partial<ReturnType<typeof useProjectsStore.getState>>)
  })
  afterEach(() => {
    cleanup()
    vi.restoreAllMocks()
  })

  it('guard: the owner or an admin sees a Bring back… button on every retired row, and it opens the dialog for that agent', () => {
    const section = unfolded()
    const buttons = Array.from(section.querySelectorAll<HTMLButtonElement>('button[data-retired-bring-back]'))
    expect(buttons.map((b) => b.getAttribute('data-retired-bring-back')).sort()).toEqual(['docs-helper', 'website-bot'])
    for (const b of buttons) {
      expect(b.textContent).toBe(BRING_BACK_ROW_LABEL)
      expect(b.type).toBe('button')
      // Never inside the row's own button: no nested buttons.
      expect(b.parentElement?.closest('button')).toBeNull()
    }
    expect(BRING_BACK_ROW_LABEL).toBe('Bring back…')
    expect(section.querySelector('[data-retired-ask-admin]')).toBeNull()

    fireEvent.click(section.querySelector('button[data-retired-bring-back="docs-helper"]') as HTMLElement)
    expect(opened).toHaveBeenLastCalledWith('docs-helper')

    // The keyboard: a native button in the Tab order, so Enter and Space
    // press it, and pressing it opens the dialog for its own agent.
    const target = section.querySelector('button[data-retired-bring-back="website-bot"]') as HTMLButtonElement
    expect(target.tagName).toBe('BUTTON')
    expect(target.disabled).toBe(false)
    expect(target.tabIndex).toBe(0)
    expect(target.hasAttribute('tabindex')).toBe(false)
    target.focus()
    expect(document.activeElement).toBe(target)
    opened.mockClear()
    fireEvent.keyDown(target, { key: 'Enter' })
    fireEvent.click(target)
    expect(opened).toHaveBeenCalledTimes(1)
    expect(opened).toHaveBeenLastCalledWith('website-bot')
  })

  it('guard: anyone else sees "Ask an admin" with its reason, and no Bring back… button', () => {
    rights.may = false
    const section = unfolded()
    expect(section.querySelector('[data-retired-bring-back]')).toBeNull()
    expect(within(section).queryByText(BRING_BACK_ROW_LABEL)).toBeNull()
    const asks = Array.from(section.querySelectorAll<HTMLElement>('[data-retired-ask-admin]'))
    expect(asks).toHaveLength(2)
    for (const a of asks) {
      expect(a.textContent).toBe(ASK_ADMIN_LABEL)
      expect(a.tagName).not.toBe('BUTTON')
      expect(a.getAttribute('title')).toBe(ASK_ADMIN_TIP)
    }
    expect(ASK_ADMIN_LABEL).toBe('Ask an admin')
    expect(ASK_ADMIN_TIP).toBe("Only the server's owner or an admin can bring an agent back.")
  })

  it('guard: until the role is known neither Bring back… nor "Ask an admin" shows, and the row still opens the dialog', () => {
    rights.known = false
    rights.may = false
    const section = unfolded()
    expect(section.querySelectorAll('[data-retired-agent]')).toHaveLength(2)
    expect(section.querySelector('[data-retired-bring-back]')).toBeNull()
    expect(section.querySelector('[data-retired-ask-admin]')).toBeNull()
    fireEvent.click(section.querySelector('button[data-retired-agent="docs-helper"]') as HTMLElement)
    expect(opened).toHaveBeenLastCalledWith('docs-helper')
  })

  it('guard: on a hovered or focused row the date line and "Ask an admin" turn secondary, so they keep 4.5:1 on the hover fill', () => {
    rights.may = false
    const section = unfolded()
    const row = section.querySelector('[data-retired-row]') as HTMLElement
    expect(row.className.split(' ')).toContain('group')
    expect(row.className).toContain('hover:bg-[var(--color-row-hover)]')
    const date = Array.from(row.querySelectorAll('span')).find((n) => n.textContent?.startsWith('Retired')) as HTMLElement
    const ask = row.querySelector('[data-retired-ask-admin]') as HTMLElement
    for (const el of [date, ask]) {
      const cls = el.className.split(' ')
      expect(cls).toContain('text-[var(--color-text-muted)]')
      expect(cls).toContain('group-hover:text-[var(--color-text-secondary)]')
      expect(cls).toContain('group-focus-within:text-[var(--color-text-secondary)]')
    }
  })

  it('guard: the row itself still opens the dialog for its agent', () => {
    const section = unfolded()
    fireEvent.click(section.querySelector('button[data-retired-agent="website-bot"]') as HTMLElement)
    expect(opened).toHaveBeenLastCalledWith('website-bot')
    rights.may = false
    cleanup()
    const again = unfolded()
    fireEvent.click(again.querySelector('button[data-retired-agent="docs-helper"]') as HTMLElement)
    expect(opened).toHaveBeenLastCalledWith('docs-helper')
  })
})
