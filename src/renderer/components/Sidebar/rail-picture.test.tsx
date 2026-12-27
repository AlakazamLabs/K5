// @vitest-environment jsdom
// A row collapsed to its picture (the pictures rail): the button's name and
// hover text say in words what the row said, whatever the hover-tips setting;
// the picture keeps the ring, the unread dot and the offline fade. Outside
// the rail a row is as it was.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async () => ({})),
  daemonCliPost: vi.fn(async () => ({})),
  withHostCliSlot: async <T,>(_scope: unknown, fn: () => Promise<T>): Promise<T> => fn(),
}))
vi.mock('@/lib/daemon-settings', () => ({ settingsGet: vi.fn(async () => ({})), settingsUpdate: vi.fn(async () => undefined) }))

import { AgentRowButton } from './Sidebar'
import ProjectAvatar from './ProjectAvatar'
import { pictureName, type RowPicture } from './rail-picture'
import { PicturesRailContext, type PicturesRailState } from '@/components/Layout/pictures-rail-context'
import { useHoverTipsStore } from '@/stores/hover-tips'

const SLIM: PicturesRailState = { slim: true }
function row(rail: PicturesRailState | null, over: { picture?: RowPicture; needsYou?: boolean; dimmed?: boolean; title?: string } = {}): HTMLElement {
  return render(
    <PicturesRailContext.Provider value={rail}>
      <AgentRowButton
        isActive={false}
        color="#888888"
        avatar={<ProjectAvatar projectPath="home:ledger" projectName="ledger book" projectColor="#888888" size={32} fetchIcon={false} />}
        name="ledger"
        onClick={() => {}}
        onContextMenu={() => {}}
        {...over}
      />
    </PicturesRailContext.Provider>,
  ).container.querySelector('button')!
}

beforeEach(() => useHoverTipsStore.setState({ shown: true }))
afterEach(cleanup)

describe('the picture on its own', () => {
  it('guard: its name: the agent, its server, needs you, unread; an unreachable one says why in place of the server', () => {
    const unread = { count: 2, muted: false }
    expect(pictureName('ledger', undefined, null)).toBe('ledger')
    expect(pictureName('ledger', { server: 'Harbor' }, null)).toBe('ledger, on Harbor')
    expect(pictureName('ledger', { server: 'Harbor', unread }, 'needs-you')).toBe('ledger, on Harbor, needs you, unread')
    expect(pictureName('ledger', { server: 'Depot', why: 'Depot is offline' }, null)).toBe('ledger, Depot is offline')
    expect(pictureName('ledger', { unread: { count: 0, muted: false } }, null)).toBe('ledger')
  })

  it('guard: slim, the button has that name and hover text, tips on or off', () => {
    for (const shown of [true, false]) {
      useHoverTipsStore.setState({ shown })
      const b = row(SLIM, { picture: { server: 'Harbor' }, needsYou: true, title: 'Open ledger from Harbor here' })
      expect(b.getAttribute('aria-label'), String(shown)).toBe('ledger, on Harbor, needs you')
      expect(b.getAttribute('title'), String(shown)).toBe('ledger, on Harbor, needs you')
      cleanup()
    }
  })

  it('guard: it keeps the needs-you mark, the unread dot (grey when muted) and the offline fade', () => {
    const ny = row(SLIM, { needsYou: true, picture: { unread: { count: 1, muted: false } } })
    expect(ny.hasAttribute('data-needs-you')).toBe(true)
    expect(ny.querySelector('[data-agent-row-avatar] > [data-rail-unread="unread"]')).not.toBeNull()
    cleanup()
    expect(row(SLIM, { picture: { unread: { count: 1, muted: true } } }).querySelector('[data-rail-unread="muted"]')).not.toBeNull()
    cleanup()
    const off = row(SLIM, { dimmed: true, picture: { why: 'Depot is offline' } })
    expect(off.hasAttribute('data-row-dimmed')).toBe(true)
    expect(off.querySelector('[data-agent-row-avatar]')!.className).toContain('opacity-60')
    expect(off.querySelector('[data-rail-unread]')).toBeNull()
  })

  it("guard: signed out and no access: the row's own word after the server, and the picture fades; the open row keeps its picture", () => {
    for (const word of ['Sign in', 'No access']) {
      const b = row(SLIM, { picture: { server: 'Harbor', action: word } })
      expect(b.getAttribute('aria-label')).toBe(`ledger, on Harbor, ${word}`)
      expect(b.getAttribute('title')).toBe(`ledger, on Harbor, ${word}`)
      expect(b.querySelector('[data-agent-row-avatar]')!.className).toContain('opacity-60')
      cleanup()
      for (const rail of [null, { slim: false }]) {
        expect(row(rail, { picture: { server: 'Harbor', action: word } }).querySelector('[data-agent-row-avatar]')!.className).not.toContain('opacity-60')
        cleanup()
      }
    }
    // A reason it can't be reached already says it.
    expect(pictureName('ledger', { why: 'gone from Harbor', action: 'Not found' }, null)).toBe('ledger, gone from Harbor')
  })

  it('guard: a terminal waiting on you: the ring, slim or as a row, and "needs you" once', () => {
    const picture = { unread: { count: 0, muted: false } }
    const b = row(SLIM, { picture, needsYou: true })
    expect(b.hasAttribute('data-needs-you')).toBe(true)
    expect(b.getAttribute('aria-label')).toBe('ledger, needs you')
    expect(b.querySelector('[data-rail-unread]')).toBeNull()
    cleanup()
    expect(row({ slim: false }, { picture, needsYou: true }).hasAttribute('data-needs-you')).toBe(true)
    cleanup()
    expect(row(null, { picture }).hasAttribute('data-needs-you')).toBe(false)
  })

  it('guard: cards waiting on you: never the ring; the slim picture has its dot, blue beside muted messages too, and says unread', () => {
    for (const muted of [false, true]) {
      const picture = { unread: { count: muted ? 2 : 0, muted }, waiting: true }
      for (const rail of [SLIM, { slim: false }, null]) {
        expect(row(rail, { picture }).hasAttribute('data-needs-you')).toBe(false)
        cleanup()
      }
      const b = row(SLIM, { picture })
      expect(b.querySelector('[data-rail-unread="unread"]')).not.toBeNull()
      expect(b.getAttribute('aria-label')).toBe('ledger, unread')
      cleanup()
    }
  })

  it("guard: what it last said and can't stand by now never makes it need you", () => {
    const b = row(SLIM, { picture: { stale: true, why: 'Local Grok Bots are off on that server' }, needsYou: true })
    expect(b.hasAttribute('data-needs-you')).toBe(false)
    expect(b.getAttribute('aria-label')).toBe('ledger, Local Grok Bots are off on that server')
  })

  it('guard: slid out, or not in the rail at all, the row says and draws what it did', () => {
    for (const rail of [null, { slim: false }]) {
      const b = row(rail, { picture: { server: 'Harbor', unread: { count: 1, muted: false } }, title: 'Open ledger' })
      expect(b.hasAttribute('aria-label')).toBe(false)
      expect(b.getAttribute('title')).toBe('Open ledger')
      cleanup()
    }
    expect(row(null, { picture: { unread: { count: 1, muted: false } } }).querySelector('[data-rail-unread]')).toBeNull()
  })

  it("guard: the slim picture is the open list's own, whatever the person chose: one letter, its colour's edge, no tile's rim", () => {
    for (const rail of [SLIM, { slim: false }, null]) {
      const plain = row(rail).querySelector('[data-k2-avatar]')!
      expect(plain.hasAttribute('data-tile-avatar')).toBe(false)
      expect(plain.textContent).toBe('L')
      cleanup()
    }
  })
})
