// @vitest-environment jsdom
// "Desktop mode" (0363), fail loud: the switch sits in the Workspace group,
// is marked experimental and off by default (a missing value from an older
// daemon is off), says in positive words who turns it on, a flip stores 0 or
// 1 through /cli/workspace/set and mirrors it into the window's projects
// list, and a refused write (a Member) shows the server's words and changes
// nothing.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'

vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}) }))
vi.mock('@/lib/daemon-cli', () => ({ daemonCliPost: vi.fn(async () => ({ ok: true })) }))
vi.mock('./FolderTrustRow', () => ({ FolderTrustRow: () => <div data-testid="folder-trust" /> }))
vi.mock('./BypassConsentRow', () => ({ BypassConsentRow: () => <div data-testid="bypass-consent" /> }))
vi.mock('@/stores/focus-groups', async () => {
  const { create } = await import('zustand')
  return {
    useFocusGroupsStore: create(() => ({ focusGroups: [], focusGroupsEnabled: false, assignProjectToGroup: async () => {} })),
  }
})
vi.mock('@/stores/projects', async () => {
  const { create } = await import('zustand')
  return {
    useProjectsStore: create<{ projects: { id: string; path: string; desktopMode?: number }[]; fetchProjects: () => Promise<void> }>(() => ({
      projects: [{ id: 'p-website', path: '/w/website' }],
      fetchProjects: async () => {},
    })),
  }
})

import type { ServerScope } from '@/kessel/server-scope'
import { daemonCliPost } from '@/lib/daemon-cli'
import { useProjectsStore } from '@/stores/projects'
import { DESKTOP_MODE_SETTINGS_ID, isDesktopModeOn } from '@/lib/desktop-mode-setting'
import { DesktopModeSettingRow, DESKTOP_MODE_HINT_OFF, DESKTOP_MODE_HINT_ON } from './DesktopModeSettingRow'
import { WorkspaceGroupSettings } from './WorkspaceGroupSettings'

function scope(): ServerScope {
  return { id: 'primary', isPrimary: true, isRemote: false, serverSupports: () => true } as unknown as ServerScope
}

function theSwitch(): HTMLElement {
  return screen.getByRole('switch', { name: 'Desktop mode' })
}

beforeEach(() => {
  vi.mocked(daemonCliPost).mockClear()
  useProjectsStore.setState({ projects: [{ id: 'p-website', path: '/w/website' }] as never })
})

afterEach(() => cleanup())

describe('Desktop mode switch', () => {
  it('guard: sits in the Workspace group, experimental, off when the row has no value', () => {
    render(<WorkspaceGroupSettings scope={scope()} project={{ id: 'p-website', name: 'website', path: '/w/website', focusGroupId: null }} />)
    const sw = theSwitch()
    expect(sw.getAttribute('aria-checked')).toBe('false')
    expect(sw.getAttribute('data-settings-id')).toBe(DESKTOP_MODE_SETTINGS_ID)
    const tags = screen.getAllByText('Experimental', { selector: '[data-experimental-tag]' })
    expect(tags.some((tag) => tag.parentElement?.textContent?.includes('Desktop mode'))).toBe(true)
    expect(screen.getByText(DESKTOP_MODE_HINT_OFF)).toBeTruthy()
  })

  it('guard: the hint names who turns it on, in positive words, both ways', () => {
    for (const hint of [DESKTOP_MODE_HINT_OFF, DESKTOP_MODE_HINT_ON]) {
      expect(hint).toContain('Owners and Admins turn this on.')
      expect(hint).not.toMatch(/\b(can't|cannot|can not|only)\b/i)
      expect(hint).not.toMatch(/\bMembers?\b/)
    }
  })

  it('guard: the switch writes the field and patches the row', async () => {
    render(<DesktopModeSettingRow scope={scope()} project={{ id: 'p-website', path: '/w/website', desktopMode: 0 }} />)
    await act(async () => {
      fireEvent.click(theSwitch())
    })
    expect(vi.mocked(daemonCliPost)).toHaveBeenCalledWith(expect.objectContaining({ isPrimary: true }), 'workspace/set', {
      project: '/w/website',
      fields: { desktop_mode: '1' },
    })
    expect(useProjectsStore.getState().projects[0].desktopMode).toBe(1)
  })

  it('on reads on and says so; flipping stores 0', async () => {
    render(<DesktopModeSettingRow scope={scope()} project={{ id: 'p-website', path: '/w/website', desktopMode: 1 }} />)
    expect(theSwitch().getAttribute('aria-checked')).toBe('true')
    expect(screen.getByText(DESKTOP_MODE_HINT_ON)).toBeTruthy()
    await act(async () => {
      fireEvent.click(theSwitch())
    })
    expect(vi.mocked(daemonCliPost)).toHaveBeenCalledWith(expect.anything(), 'workspace/set', {
      project: '/w/website',
      fields: { desktop_mode: '0' },
    })
    expect(useProjectsStore.getState().projects[0].desktopMode).toBe(0)
  })

  it('a refused write shows the server words and changes nothing', async () => {
    vi.mocked(daemonCliPost).mockImplementationOnce(async () => {
      throw new Error('This needs an admin login on this server.')
    })
    render(<DesktopModeSettingRow scope={scope()} project={{ id: 'p-website', path: '/w/website' }} />)
    await act(async () => {
      fireEvent.click(theSwitch())
    })
    expect(screen.getByRole('alert').textContent).toBe('This needs an admin login on this server.')
    expect(useProjectsStore.getState().projects[0].desktopMode).toBeUndefined()
  })

  it('reads the index boolean and the row number alike; null is off', () => {
    expect(isDesktopModeOn(undefined)).toBe(false)
    expect(isDesktopModeOn({ desktopMode: null })).toBe(false)
    expect(isDesktopModeOn({ desktopMode: 0 })).toBe(false)
    expect(isDesktopModeOn({ desktopMode: 1 })).toBe(true)
    expect(isDesktopModeOn({ desktopMode: true })).toBe(true)
  })

  it('guard: an error or a pending write on one workspace does not carry to the next', async () => {
    vi.mocked(daemonCliPost).mockImplementationOnce(async () => {
      throw new Error('This needs an admin login on this server.')
    })
    const a = { id: 'p-website', name: 'website', path: '/w/website', focusGroupId: null }
    const b = { id: 'p-docs', name: 'docs', path: '/w/docs', focusGroupId: null }
    const r = render(<WorkspaceGroupSettings scope={scope()} project={a} />)
    await act(async () => {
      fireEvent.click(theSwitch())
    })
    expect(screen.queryByText('This needs an admin login on this server.')).not.toBeNull()
    r.rerender(<WorkspaceGroupSettings scope={scope()} project={b} />)
    expect(screen.queryByText('This needs an admin login on this server.')).toBeNull()
    // A write still pending on b leaves the switch free on a.
    vi.mocked(daemonCliPost).mockImplementationOnce(() => new Promise(() => {}))
    await act(async () => {
      fireEvent.click(theSwitch())
    })
    expect((theSwitch() as HTMLButtonElement).disabled).toBe(true)
    r.rerender(<WorkspaceGroupSettings scope={scope()} project={a} />)
    expect((theSwitch() as HTMLButtonElement).disabled).toBe(false)
  })
})
