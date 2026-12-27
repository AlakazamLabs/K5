// @vitest-environment jsdom
// "Sign out" in the web version asks the server to end the page's own
// session and says what it answered (endWebSession): ended, refused or no
// answer. It forgets nothing itself; the tab forgets only a session it still
// holds (forgetWebSessionIfHeld).

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const env = vi.hoisted(() => ({ web: true }))
vi.mock('@/lib/is-web', () => ({ isWebClient: () => env.web }))

import { WEB_SIGN_OUT_WAIT_MS, endWebSession, forgetWebSessionIfHeld, persistWebSessionToken, readWebSessionToken } from './session-token'

const BASE = 'https://studio.example'
let answer: () => Promise<Response>
const asked: Array<{ url: string; bearer: string | null }> = []

beforeEach(() => {
  env.web = true
  sessionStorage.clear()
  asked.length = 0
  answer = async () => new Response('{}', { status: 200 })
  vi.stubGlobal('fetch', async (url: string, init: RequestInit) => {
    asked.push({ url, bearer: new Headers(init.headers).get('Authorization') })
    return answer()
  })
})
afterEach(() => {
  vi.unstubAllGlobals()
  vi.useRealTimers()
})

describe('endWebSession', () => {
  it('guard: a 2xx is ended, and so is a 401 (the server knows the session no more)', async () => {
    expect(await endWebSession('key-a', { httpBase: BASE })).toBe('ended')
    answer = async () => new Response('{}', { status: 401 })
    expect(await endWebSession('key-a', { httpBase: BASE })).toBe('ended')
    expect(asked[0]).toEqual({ url: `${BASE}/cli/auth/logout`, bearer: 'Bearer key-a' })
  })

  it('guard: any other answer is refused', async () => {
    for (const status of [403, 500, 503]) {
      answer = async () => new Response('{}', { status })
      expect(await endWebSession('key-a', { httpBase: BASE })).toBe('refused')
    }
  })

  it('guard: a network error is no answer', async () => {
    answer = async () => {
      throw new TypeError('Failed to fetch')
    }
    expect(await endWebSession('key-a', { httpBase: BASE })).toBe('no-answer')
  })

  it('guard: nothing in 10 seconds is no answer; a yes after that still comes, to onLate', async () => {
    vi.useFakeTimers()
    let release: (r: Response) => void = () => {}
    answer = () => new Promise<Response>((r) => (release = r))
    const late = vi.fn()
    const first = endWebSession('key-a', { httpBase: BASE, onLate: late })
    await vi.advanceTimersByTimeAsync(WEB_SIGN_OUT_WAIT_MS)
    expect(await first).toBe('no-answer')
    expect(WEB_SIGN_OUT_WAIT_MS).toBe(10_000)
    release(new Response('{}', { status: 200 }))
    await vi.advanceTimersByTimeAsync(0)
    expect(late).toHaveBeenCalledWith('ended')
  })

  it('guard: it forgets nothing itself', async () => {
    persistWebSessionToken('key-a')
    expect(await endWebSession('key-a', { httpBase: BASE })).toBe('ended')
    expect(readWebSessionToken()).toBe('key-a')
  })

  it('guard: the desktop app never asks', async () => {
    env.web = false
    expect(await endWebSession('key-a', { httpBase: BASE })).toBe('refused')
    expect(asked).toHaveLength(0)
  })
})

describe('forgetWebSessionIfHeld', () => {
  it('guard: the tab forgets the session it asked about', () => {
    persistWebSessionToken('key-a')
    expect(forgetWebSessionIfHeld('key-a')).toBe(true)
    expect(readWebSessionToken()).toBe('')
  })

  it('guard: a sign-in that came meanwhile is never taken away', () => {
    persistWebSessionToken('key-new')
    expect(forgetWebSessionIfHeld('key-a')).toBe(false)
    expect(readWebSessionToken()).toBe('key-new')
  })
})
