// @vitest-environment jsdom
//
// "Your 2026" on a server that keeps one choice per login:
//   - before Show me nothing is asked but that choice;
//   - No thanks on one device is gone on the other, and a second login still
//     has its own card and its own look back;
//   - stepping, closing, reduced motion, and a picture without names.

import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const server = vi.hoisted(() => ({
  login: 'ana',
  choices: {} as Record<string, string>,
  answers: {} as Record<string, unknown>,
  asked: [] as string[],
  fail: null as Error | null,
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => {
    server.asked.push(`GET ${route}`)
    if (server.fail) throw server.fail
    if (route === 'look-back/choice') return { schema: 1, year: 2026, show: true, who: 'you', choice: server.choices[server.login] ?? null }
    if (route === 'look-back') return server.answers[server.login]
    throw new Error(`not asked for: ${route}`)
  }),
  daemonCliPost: vi.fn(async (_scope: unknown, route: string, body: { choice: string }) => {
    server.asked.push(`POST ${route} ${body.choice}`)
    if (server.fail) throw server.fail
    server.choices[server.login] = body.choice
    return { schema: 1, year: 2026, who: 'you', show: true, choice: body.choice }
  }),
}))
vi.mock('@/stores/session-events', async (real) => ({ ...(await real<typeof import('@/stores/session-events')>()), onAppHello: () => () => undefined }))
vi.mock('@/lib/is-web', async (real) => ({ ...(await real<typeof import('@/lib/is-web')>()), isWebClient: vi.fn(() => false) }))
vi.mock('@/lib/fs-transfer', () => ({ downloadChunks: vi.fn(async () => 'saved') }))
vi.mock('@/lib/look-back/brand-tone', async (real) => ({
  ...(await real<typeof import('@/lib/look-back/brand-tone')>()),
  readBrandLook: async () => ({ tone: { top: '#112233', bottom: '#445566' }, logo: null }),
}))

import { PRODUCT_NAME } from '@/lib/brand'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { downloadChunks } from '@/lib/fs-transfer'
import { isWebClient } from '@/lib/is-web'
import { numberShape } from '@/lib/look-back/blocks'
import { parseLookBack } from '@/lib/look-back/doc'
import { makePicture } from '@/lib/look-back/picture'
import { primaryScope } from '@/kessel/server-scope'
import { cssViewport } from '@/lib/app-zoom'
import { applyAppZoomForTest, resetAppZoomForTest } from '@/test-utils/app-zoom'
import { isSetupChecklistShowing, useFirstRunStore } from '@/stores/first-run'
import { useLookBackStore } from '@/stores/look-back'
import { useProjectsStore } from '@/stores/projects'
import { EMPTY_SAMPLE, lookBackSample } from '@/test-utils/look-back-sample'
import { DECLINED_LINE_MS, LOOK_BACK_TITLE, LookBackCard } from './LookBackCard'
import { LookBackHost } from './LookBackHost'

/** A canvas that keeps every word written on it. */
const written: string[] = []
/** How often a whole ground was painted: once per drawing of the stage. */
let grounds = 0
function fakeContext(): CanvasRenderingContext2D {
  const values: Record<string, unknown> = { globalAlpha: 1 }
  return new Proxy(values, {
    get: (o, k: string) => {
      if (k in o) return o[k]
      if (k === 'measureText') return (s: string) => ({ width: s.length * 8 })
      if (k === 'createLinearGradient') return () => ({ addColorStop: () => undefined })
      if (k === 'fillRect') return (x: number, y: number, w: number, h: number) => void (x === 0 && y === 0 && w === cssViewport().width && h === cssViewport().height && grounds++)
      if (k === 'fillText') return (s: string) => void written.push(s)
      return () => undefined
    },
    set: (o, k: string, v) => {
      o[k] = v
      return true
    },
  }) as unknown as CanvasRenderingContext2D
}

let still = false
const frames: FrameRequestCallback[] = []
beforeEach(() => {
  Object.assign(server, { login: 'ana', choices: {}, asked: [], fail: null, answers: { ana: lookBackSample(), ben: lookBackSample({ agents: 3, member: true }), cleo: EMPTY_SAMPLE } })
  useLookBackStore.setState({ offer: null, open: false, justDeclined: false, error: null })
  useFirstRunStore.setState({ entries: {} })
  useProjectsStore.setState({ projects: [{ id: 'p1', name: 'Front Desk' }] as never })
  still = false
  written.length = 0
  frames.length = 0
  vi.stubGlobal('Path2D', class {})
  vi.stubGlobal('matchMedia', (query: string) => ({ matches: still && query.includes('reduced-motion'), addEventListener: () => undefined, removeEventListener: () => undefined }))
  vi.stubGlobal('requestAnimationFrame', (f: FrameRequestCallback) => frames.push(f))
  vi.stubGlobal('cancelAnimationFrame', () => undefined)
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockImplementation((() => fakeContext()) as never)
  vi.spyOn(HTMLCanvasElement.prototype, 'toBlob').mockImplementation((done) => done(new Blob(['png'], { type: 'image/png' })))
})
afterEach(() => {
  cleanup()
  resetAppZoomForTest()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

const home = (): ReturnType<typeof render> =>
  render(
    <>
      <LookBackCard />
      <LookBackHost scope={primaryScope()} />
    </>,
  )
const page = (): HTMLElement => {
  const el = document.querySelector<HTMLElement>('[data-look-back]')
  if (!el) throw new Error('the look back is not open')
  return el
}
const openIt = async (): Promise<void> => {
  home()
  fireEvent.click(await screen.findByRole('button', { name: 'Show me' }))
  await waitFor(page)
}
const walk = (key: string): void => void fireEvent.keyDown(page(), { key })

describe('the invitation', () => {
  it('asks for nothing but the stored choice before Show me', async () => {
    home()
    expect(await screen.findByText('Want to take a look?')).toBeTruthy()
    expect(screen.getByText(LOOK_BACK_TITLE).textContent).toBe(`Your 2026 with ${PRODUCT_NAME}`)
    expect(server.asked).toEqual(['GET look-back/choice'])
    fireEvent.click(screen.getByRole('button', { name: 'Show me' }))
    await waitFor(page)
    expect(server.asked).toContain('GET look-back')
  })

  it('waits until Home has its agents, so nothing jumps while it loads', async () => {
    useProjectsStore.setState({ projects: [] })
    home()
    await waitFor(() => expect(useLookBackStore.getState().offer?.show).toBe(true))
    expect(document.querySelector('[data-look-back-card]')).toBeNull()
    act(() => useProjectsStore.setState({ projects: [{ id: 'p1', name: 'Front Desk' }] as never }))
    expect(screen.getByText('Want to take a look?')).toBeTruthy()
  })

  it('is there, in its short form, beside a Get started that was never finished', async () => {
    const doc = { enabled: true, hidden: false, finished: false, rows: [{ id: 'tunnel', state: 'todo', opens: 'tunnel', note: null }], offer: null, kessel: null, kesselDefaults: null }
    useFirstRunStore.setState({ entries: { [primaryScope().id]: { doc: doc as never, error: null } } })
    expect(isSetupChecklistShowing()).toBe(true)
    home()
    expect(await screen.findByRole('button', { name: 'Show me' })).toBeTruthy()
    expect(screen.getByText('Only you see it.')).toBeTruthy()
    expect(screen.queryByText('Want to take a look?')).toBeNull()
  })

  it('is gone on every device after No thanks, but not for another login', async () => {
    home()
    fireEvent.click(await screen.findByRole('button', { name: 'No thanks' }))
    await waitFor(() => expect(screen.queryByText('Want to take a look?')).toBeNull())
    expect(server.asked).not.toContain('GET look-back')
    // The other device: a fresh app, the same login.
    cleanup()
    useLookBackStore.setState({ offer: null, justDeclined: false })
    home()
    await waitFor(() => expect(useLookBackStore.getState().offer?.choice).toBe('declined'))
    expect(document.querySelector('[data-look-back-card]')).toBeNull()
    // Somebody else on the same server.
    cleanup()
    server.login = 'ben'
    useLookBackStore.setState({ offer: null })
    home()
    expect(await screen.findByText('Want to take a look?')).toBeTruthy()
  })

  it('says where to find it after No thanks, to a screen reader too, and then goes', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true })
    try {
      home()
      fireEvent.click(await screen.findByRole('button', { name: 'No thanks' }))
      const line = await screen.findByText('You’ll find it by searching for 2026.')
      expect(line.closest('[aria-live="polite"]')).toBeTruthy()
      act(() => void vi.advanceTimersByTime(DECLINED_LINE_MS + 100))
      expect(document.querySelector('[data-look-back-fold]')).toBeNull()
    } finally {
      vi.useRealTimers()
    }
  })

  it('comes back, saying why, when No thanks could not be kept', async () => {
    home()
    const no = await screen.findByRole('button', { name: 'No thanks' })
    server.fail = new DaemonHttpError('the disk is full', 500, 'store')
    fireEvent.click(no)
    expect(await screen.findByText(/the disk is full/)).toBeTruthy()
    expect(screen.getByRole('button', { name: 'No thanks' })).toBeTruthy()
  })

  it('shows nothing on a server without a look back', async () => {
    server.fail = new DaemonHttpError('not found', 404, null)
    home()
    await waitFor(() => expect(server.asked).toHaveLength(1))
    expect(document.querySelector('[data-look-back-card]')).toBeNull()
  })

  it('stays small once seen, and opening it again after No thanks keeps that answer', async () => {
    server.choices.ana = 'seen'
    home()
    expect(await screen.findByRole('button', { name: 'See it again' })).toBeTruthy()
    act(() => useLookBackStore.setState({ offer: { show: true, choice: 'declined', known: true } }))
    act(() => useLookBackStore.getState().showMe())
    await waitFor(page)
    expect(server.asked.filter((a) => a.startsWith('POST'))).toEqual([])
  })
})

describe('the look back', () => {
  it('walks through every scene and stops at the picture; only Start again goes back', async () => {
    await openIt()
    const seen = [page().dataset.lookBack]
    for (let i = 0; i < 12; i++) {
      walk('ArrowRight')
      if (page().dataset.lookBack !== seen[seen.length - 1]) seen.push(page().dataset.lookBack)
    }
    expect(seen).toEqual(['open', 'you', 'talk', 'asked', 'night', 'shipped', 'together', 'picture'])
    walk(' ')
    expect(page().dataset.lookBack).toBe('picture')
    fireEvent.click(screen.getByRole('button', { name: 'Start again' }))
    expect(page().dataset.lookBack).toBe('open')
  })

  it('makes its promise at the start and the end, and only says since when in between', async () => {
    await openIt()
    const promise = 'Only you see this. It stays on your server.'
    expect(page().textContent).toContain(promise)
    walk('ArrowRight')
    expect(page().textContent).toContain('Since October 12, without project chats, tickets and what you typed straight into a terminal.')
    expect(page().textContent).not.toContain(promise)
    walk('End')
    expect(page().textContent).toContain(promise)
  })

  it('closes with Escape', async () => {
    await openIt()
    fireEvent.keyDown(page(), { key: 'Escape' })
    await waitFor(() => expect(document.querySelector('[data-look-back]')).toBeNull())
  })

  it('shows two logins on one server two different look backs', async () => {
    await openIt()
    expect(page().textContent).toContain('twelve agents')
    cleanup()
    useLookBackStore.setState({ offer: null, open: false })
    server.login = 'ben'
    await openIt()
    expect(page().textContent).toContain('three agents')
    const seen = new Set<string | undefined>()
    for (let i = 0; i < 12; i++) {
      seen.add(page().dataset.lookBack)
      walk('ArrowRight')
    }
    expect(seen.has('night')).toBe(false)
    expect(seen.has('together')).toBe(false)
  })

  it('greets somebody new with one scene, not an error', async () => {
    server.login = 'cleo'
    await openIt()
    expect(page().dataset.lookBack).toBe('begun')
    expect(screen.getByRole('heading').textContent).toBe(`Your story with ${PRODUCT_NAME} has only just begun.`)
    walk('ArrowRight')
    expect(page().dataset.lookBack).toBe('begun')
  })

  it('says so when the server cannot answer, and tries again', async () => {
    home()
    const show = await screen.findByRole('button', { name: 'Show me' })
    server.fail = new DaemonHttpError('the disk is full', 500, 'store')
    fireEvent.click(show)
    expect(await screen.findByText(/the disk is full/)).toBeTruthy()
    server.fail = null
    fireEvent.click(screen.getByRole('button', { name: 'Try again' }))
    await waitFor(page)
  })

  /** Runs whatever waits for a frame, `rounds` times; how often the stage drew. */
  const run = (rounds: number): number => {
    grounds = 0
    for (let round = 0; round < rounds; round++) act(() => frames.splice(0).forEach((f) => f(performance.now())))
    return grounds
  }
  const openAlone = async (): Promise<void> => {
    render(<LookBackHost scope={primaryScope()} />)
    act(() => useLookBackStore.getState().showMe())
    await waitFor(page)
  }

  it('stands still with reduced motion: the whole number at once, one drawing per scene, no frame asked for after it', async () => {
    still = true
    await openAlone()
    // The overlay beneath measures its box for up to 120 frames (a window
    // without a layout never has one); that is over before the step.
    run(150)
    expect(frames, 'nothing waits before the step').toHaveLength(0)
    walk('ArrowRight')
    expect(screen.getByRole('img').querySelector('path')?.getAttribute('d')).toBe(numberShape('3,110').edge)
    expect(run(1), 'the new scene is drawn once').toBe(1)
    expect(frames, 'and asks for nothing more').toHaveLength(0)
  })

  it.each([1.25, 0.8])('fills the window at an app zoom of %s, also when the zoom changes while it is open', async (zoom) => {
    still = true
    await openAlone()
    run(150)
    await act(async () => applyAppZoomForTest(zoom))
    expect(run(1), 'drawn again, to the size the page now has').toBe(1)
    const canvas = page().querySelector('canvas')
    expect([canvas?.width, canvas?.height], 'as fine as the window').toEqual([window.innerWidth, window.innerHeight])
    walk('ArrowRight')
    expect(run(1)).toBe(1)
  })

  it('moves without it: the same count goes on drawing', async () => {
    await openAlone()
    run(150)
    walk('ArrowRight')
    expect(run(40)).toBe(40)
    expect(frames.length).toBeGreaterThan(0)
  })
})

describe('the picture', () => {
  const doc = parseLookBack(lookBackSample())
  if (!doc) throw new Error('the sample was not read')
  const look = { brand: { tone: { top: '#112233', bottom: '#445566' }, logo: null }, product: 'Acme' }

  it('has no agent’s name unless asked', async () => {
    await makePicture(doc, { ...look, names: false }, 'tall')
    for (const a of doc.agents) expect(written.join('\n')).not.toContain(a.name)
    expect(written).toContain('11 of my agents at work at once')
    written.length = 0
    await makePicture(doc, { ...look, names: true }, 'wide')
    expect(written).toContain('Front Desk')
  })

  it('says where the picture is only when that is known, and when it was not saved', async () => {
    const status = (): string => page().querySelector('[role="status"]')?.textContent ?? ''
    const save = (): void => void fireEvent.click(screen.getByRole('button', { name: 'Save tall picture' }))
    await openIt()
    walk('End')
    expect(status()).toBe('')
    vi.mocked(isWebClient).mockReturnValue(false)
    save()
    await waitFor(() => expect(status()).toBe('Saved to your Downloads.'))
    // Something else would be saved now.
    fireEvent.click(screen.getByLabelText('Show agent names'))
    expect(status()).toBe('')
    vi.mocked(isWebClient).mockReturnValue(true)
    save()
    await waitFor(() => expect(status()).toBe('Saved.'))
    vi.mocked(downloadChunks).mockResolvedValueOnce(null)
    save()
    await waitFor(() => expect(status()).toBe('The picture wasn’t saved.'))
    vi.mocked(downloadChunks).mockRejectedValueOnce(new Error('the disk is full'))
    save()
    await waitFor(() => expect(status()).toBe('The picture couldn’t be saved: the disk is full'))
  })
  it('says of the names what is true for the tick', async () => {
    await openIt()
    walk('End')
    expect(page().textContent).toContain('stay out unless you add them')
    fireEvent.click(screen.getByLabelText('Show agent names'))
    expect(page().textContent).toContain('Names of your agents are on it.')
    expect(page().textContent).not.toContain('stay out')
  })
  it('says nothing of names when nobody could be named', async () => {
    const quiet = lookBackSample()
    const scenes = quiet.scenes as Record<string, Record<string, unknown>>
    scenes.talk = { ...scenes.talk, busiest: null }
    server.answers.ana = quiet
    await openIt()
    walk('End')
    expect(screen.queryByLabelText('Show agent names')).toBeNull()
    expect(page().textContent).not.toMatch(/names/i)
  })
  it('shows Apps and pages as two numbers of one rank', async () => {
    server.answers.ana = lookBackSample({ pages: 5 })
    await openIt()
    for (let i = 0; i < 5; i++) walk('ArrowRight')
    expect(page().dataset.lookBack).toBe('shipped')
    const pair = page().querySelector('.lb-pair')
    expect([...(pair?.children ?? [])].map((n) => `${n.querySelector('svg')?.getAttribute('aria-label')} ${n.textContent}`)).toEqual(['9 Apps', '5 pages'])
    expect(page().querySelector('h1')?.textContent).toBe('went online.')
  })
  it('is saved like a download, tall or wide, with the brand’s name', async () => {
    await openIt()
    walk('End')
    expect(screen.getByRole('img', { name: `Your 2026 with ${PRODUCT_NAME}, the picture. What your year was: full crew. 11 of my agents at work at once.` })).toBeTruthy()
    written.length = 0
    fireEvent.click(screen.getByRole('button', { name: 'Save tall picture' }))
    await waitFor(() => expect(downloadChunks).toHaveBeenCalledOnce())
    expect(vi.mocked(downloadChunks).mock.calls[0][0]).toBe(`My year with ${PRODUCT_NAME} in 2026.png`)
    expect(written).toContain('11 of my agents at work at once')
    for (const a of doc.agents) expect(written).not.toContain(a.name)
    fireEvent.click(screen.getByLabelText('Show agent names'))
    written.length = 0
    const wide = screen.getByRole<HTMLButtonElement>('button', { name: 'Save wide picture' })
    await waitFor(() => expect(wide.disabled).toBe(false))
    fireEvent.click(wide)
    await waitFor(() => expect(downloadChunks).toHaveBeenCalledTimes(2))
    expect(vi.mocked(downloadChunks).mock.calls[1][0]).toBe(`My year with ${PRODUCT_NAME} in 2026, wide.png`)
    expect(written).toContain('Front Desk')
  })
})
