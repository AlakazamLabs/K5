// @vitest-environment jsdom
//
// Whose look back it is, while things change under it: signing out, a session
// that runs out, another login, another server, each with an answer still on
// its way; choices that overtake each other; and a computer whose login isn't
// known. Nothing is counted that the person didn't ask for right there.

import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

interface Waiting {
  call: string
  answer: (body: unknown) => void
  fail: (e: Error) => void
}
const server = vi.hoisted(() => ({ calls: [] as string[], waiting: [] as unknown[] }))
const ask = vi.hoisted(() => (call: string): Promise<unknown> => {
  server.calls.push(call)
  return new Promise((answer, fail) => server.waiting.push({ call, answer, fail }))
})
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn((_s: unknown, route: string) => ask(`GET ${route}`)),
  daemonCliPost: vi.fn((_s: unknown, route: string, body: { choice: string }) => ask(`POST ${route} ${body.choice}`)),
}))
vi.mock('@/lib/look-back/brand-tone', async (real) => ({
  ...(await real<typeof import('@/lib/look-back/brand-tone')>()),
  readBrandLook: async () => ({ tone: { top: '#112233', bottom: '#445566' }, logo: null }),
}))

import { DaemonHttpError } from '@/lib/daemon-http-error'
import { useConnectHostStore } from '@/stores/connect-host'
import { useLookBackStore } from '@/stores/look-back'
import { useProjectsStore } from '@/stores/projects'
import { useSettingsStore } from '@/stores/settings'
import { LOGIN_UNKNOWN_SAMPLE, lookBackSample } from '@/test-utils/look-back-sample'
import { LookBackCard } from './LookBackCard'
import { primaryScope } from '@/kessel/server-scope'
import { LookBackHost } from './LookBackHost'

const COUNT = 'GET look-back'
const CHOICE = 'GET look-back/choice'
const choice = (value: string | null, who = 'you'): unknown => ({ schema: 1, year: 2026, who, show: true, choice: value })
const host = (id: string, username: string, token = `tok-${username}`): never =>
  ({ id, label: id, hostname: `${id}.example.com`, port: 443, secure: true, username, token, remember: false, lastConnectedAt: null }) as never

const waiting = (call: string): Waiting => {
  const at = (server.waiting as Waiting[]).findIndex((w) => w.call === call)
  if (at < 0) throw new Error(`nobody is waiting for ${call}; waiting: ${(server.waiting as Waiting[]).map((w) => w.call).join(', ')}`)
  return (server.waiting as Waiting[]).splice(at, 1)[0]
}
const answer = async (call: string, body: unknown): Promise<void> => {
  await waitFor(() => expect((server.waiting as Waiting[]).some((w) => w.call === call)).toBe(true))
  await act(async () => waiting(call).answer(body))
}
const drawn = (): Element | null => document.querySelector('[data-look-back], [data-scrim]')
const counted = (): number => server.calls.filter((c) => c === COUNT).length

beforeEach(() => {
  server.calls.length = 0
  server.waiting.length = 0
  vi.stubGlobal('Path2D', class {})
  vi.stubGlobal('matchMedia', () => ({ matches: true, addEventListener: () => undefined, removeEventListener: () => undefined }))
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null)
  useConnectHostStore.setState({ activeHost: host('a', 'ana'), hosts: [], restrictedHosts: [], sessionEpoch: 1 })
  useLookBackStore.setState({ offer: null, open: false, justDeclined: false, error: null })
  useProjectsStore.setState({ projects: [{ id: 'p1', name: 'Front Desk' }] as never })
  useSettingsStore.setState({ settingsOpen: false })
  server.calls.length = 0
  server.waiting.length = 0
})
afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

const home = async (offer: unknown = choice(null)): Promise<void> => {
  render(
    <>
      <LookBackCard />
      <LookBackHost scope={primaryScope()} />
    </>,
  )
  await answer(CHOICE, offer)
}
const showMe = async (): Promise<void> => {
  await act(async () => void fireEvent.click(screen.getByRole('button', { name: 'Show me' })))
}

const CHANGES: Array<[string, () => void]> = [
  ['signing out', () => useConnectHostStore.setState({ activeHost: host('a', 'ana', '') })],
  ['a session that ran out and was renewed', () => useConnectHostStore.setState((s) => ({ sessionEpoch: s.sessionEpoch + 1 }))],
  ['another login', () => useConnectHostStore.setState({ activeHost: host('a', 'ben') })],
  ['a login that must change its password first', () => useConnectHostStore.setState({ restrictedHosts: ['a'] })],
  ['another server', () => useConnectHostStore.setState({ activeHost: host('b', 'ana') })],
]
describe('it is gone, with everything it knew, at', () => {
  for (const [what, change] of CHANGES) {
    it(`${what}: while the numbers are on their way`, async () => {
      await home()
      await showMe()
      await waitFor(() => expect(counted()).toBe(1))
      const late = waiting(COUNT)
      act(change)
      expect(useLookBackStore.getState()).toMatchObject({ offer: null, open: false })
      expect(drawn()).toBeNull()
      await act(async () => late.answer(lookBackSample()))
      expect(drawn()).toBeNull()
      expect(document.body.textContent).not.toContain('twelve agents')
      expect(server.calls.filter((c) => c.startsWith('POST')).length).toBeLessThanOrEqual(1)
      expect(counted()).toBe(1)
    })

    it(`${what}: while it is open`, async () => {
      await home()
      await showMe()
      await answer(COUNT, lookBackSample())
      await waitFor(() => expect(document.querySelector('[data-look-back="open"]')).toBeTruthy())
      act(change)
      expect(drawn()).toBeNull()
      expect(counted()).toBe(1)
    })

    it(`${what}: while the choice is on its way`, async () => {
      render(<LookBackCard />)
      act(() => void useLookBackStore.getState().load())
      const late = waiting(CHOICE)
      act(change)
      await act(async () => late.answer(choice(null)))
      expect(useLookBackStore.getState().offer).toBeNull()
    })
  }

  it('never lies above the sign-in screen, in any state', async () => {
    await home()
    await showMe()
    const above = (): number => Math.max(0, ...[...document.querySelectorAll<HTMLElement>('body *')].map((e) => Number(e.style.zIndex) || 0))
    await waitFor(() => expect(drawn()).toBeTruthy())
    expect(above(), 'while it loads').toBeLessThan(10000)
    await act(async () => waiting(COUNT).fail(new DaemonHttpError('no', 500, 'store')))
    await screen.findByRole('alert')
    expect(above(), 'when it failed').toBeLessThan(10000)
  })
})

describe('choices that overtake each other', () => {
  it('a slow answer never brings back a dismissed card', async () => {
    await home()
    act(() => void useLookBackStore.getState().load())
    const slow = waiting(CHOICE)
    fireEvent.click(screen.getByRole('button', { name: 'No thanks' }))
    await act(async () => slow.answer(choice(null)))
    expect(useLookBackStore.getState().offer?.choice).toBe('declined')
    await answer('POST look-back/choice declined', choice('declined'))
    expect(useLookBackStore.getState().offer?.choice).toBe('declined')
  })

  it('nor one that was asked for while the choice was still being kept', async () => {
    await home()
    fireEvent.click(screen.getByRole('button', { name: 'No thanks' }))
    act(() => void useLookBackStore.getState().load())
    const early = waiting(CHOICE)
    await act(async () => early.answer(choice(null)))
    expect(useLookBackStore.getState().offer?.choice).toBe('declined')
  })

  it('an old failure never undoes a newer choice', async () => {
    await home()
    act(() => void useLookBackStore.getState().decline())
    const first = waiting('POST look-back/choice declined')
    act(() => void useLookBackStore.getState().decline())
    await answer('POST look-back/choice declined', choice('declined'))
    await act(async () => first.fail(new DaemonHttpError('late', 500, 'store')))
    expect(useLookBackStore.getState()).toMatchObject({ offer: { choice: 'declined' }, error: null })
  })
})

describe('a computer whose login is not known', () => {
  const openWhose = async (): Promise<void> => {
    await home(choice(null, 'not_linked'))
    await showMe()
    await answer(COUNT, LOGIN_UNKNOWN_SAMPLE)
    await waitFor(() => expect(document.querySelector('[data-look-back="whose"]')).toBeTruthy())
  }

  it('keeps nothing as seen while nobody is known', async () => {
    await openWhose()
    expect(server.calls.filter((c) => c.startsWith('POST'))).toEqual([])
  })

  it('leads to Settings, and says how to go on', async () => {
    await openWhose()
    expect(screen.getByText(/Then come back to Home and tap Show me/)).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Choose your login' }))
    expect(useSettingsStore.getState()).toMatchObject({ settingsOpen: true, activeSection: 'general' })
    expect(useLookBackStore.getState().open).toBe(false)
  })

  for (const [where, change] of [
    ['on the same server', () => undefined],
    ['after a switch to another server', () => useConnectHostStore.setState({ activeHost: host('b', 'ben') })],
    ['after signing out and in as somebody else', () => useConnectHostStore.setState({ activeHost: host('a', 'ben') })],
  ] as Array<[string, () => void]>) {
    it(`closing Settings opens and counts nothing: ${where}`, async () => {
      await openWhose()
      fireEvent.click(screen.getByRole('button', { name: 'Choose your login' }))
      act(change)
      await act(async () => useSettingsStore.getState().closeSettings())
      expect(useLookBackStore.getState().open).toBe(false)
      await act(async () => void (await new Promise((r) => setTimeout(r, 50))))
      expect(counted(), 'only the one the person asked for').toBe(1)
      expect(server.calls.filter((c) => c.startsWith('POST') && c.endsWith('seen')).length, 'nothing kept as seen by itself').toBeLessThanOrEqual(1)
    })
  }

  it('keeps the choice for the real login once that one looks back', async () => {
    await openWhose()
    act(() => useLookBackStore.getState().close())
    // Linked meanwhile; the person taps Show me themselves.
    await showMe()
    await answer(COUNT, lookBackSample())
    await answer(CHOICE, choice(null, 'you'))
    await answer('POST look-back/choice seen', choice('seen'))
    expect(useLookBackStore.getState().offer).toMatchObject({ choice: 'seen' })
  })
})

describe('an answer that is not right', () => {
  const broken: Array<[string, Record<string, unknown>]> = [
    ['a year that is none', { ...lookBackSample(), year: 26 }],
    ['half a year', { ...lookBackSample(), year: 2026.5 }],
  ]
  for (const [what, body] of broken) {
    it(`says so quietly: ${what}`, async () => {
      await home()
      await showMe()
      await answer(COUNT, body)
      expect(await screen.findByRole('alert')).toBeTruthy()
      expect(document.querySelector('[data-look-back]')).toBeNull()
    })
  }

  it('asks a busy server again at most three times, then says so', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true })
    try {
      await home()
      await showMe()
      for (let n = 1; n <= 4; n++) {
        await waitFor(() => expect(counted()).toBe(n))
        expect(screen.queryByRole('alert')).toBeNull()
        await act(async () => waiting(COUNT).fail(new DaemonHttpError('busy', 503, 'busy')))
        await act(async () => void (await vi.advanceTimersByTimeAsync(12_000)))
      }
      expect(await screen.findByRole('alert')).toBeTruthy()
      expect(counted()).toBe(4)
    } finally {
      vi.useRealTimers()
    }
  })
})
