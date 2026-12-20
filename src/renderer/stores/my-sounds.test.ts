// @vitest-environment jsdom
// Your own desktop sounds per server (0.47.7): one copy per server, read with
// that server's login, refreshed on its hello and on `notify_prefs_changed`,
// and written to your own record there.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

type Json = Record<string, unknown>
const net = vi.hoisted(() => ({
  get: vi.fn<(scope: { id: string }, route: string) => Promise<unknown>>(),
  post: vi.fn<(scope: { id: string }, route: string, body: unknown) => Promise<unknown>>(),
  hello: new Map<string, Set<() => void>>(),
  changed: new Map<string, Set<() => void>>(),
}))
const on = vi.hoisted(() => (m: Map<string, Set<() => void>>) => (s: { id: string }, fn: () => void) => {
  const set = m.get(s.id) ?? new Set()
  m.set(s.id, set.add(fn))
  return () => void set.delete(fn)
})
vi.mock('@/lib/daemon-cli', () => ({ daemonCliGet: net.get, daemonCliPost: net.post }))
vi.mock('@/stores/session-events', () => ({ onAppHello: on(net.hello), onNotifyPrefsChanged: on(net.changed) }))

import { readFileSync } from 'node:fs'
import type { ServerScope } from '@/kessel/server-scope'
import { useToastStore } from '@/stores/toast'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { fakeScope } from '@/test-utils/fake-scope'
import {
  RETRY_FIRST_MS,
  RETRY_MAX_MS,
  __resetMySoundsForTests,
  agentSoundOn,
  attachMySounds,
  mySounds,
  resetMySounds,
  setAgentSound,
  whenMySoundsKnown,
} from './my-sounds'

const scope = (id: string, has = true): ServerScope => ({ id, serverSupports: () => has }) as unknown as ServerScope
const answer = (sound: boolean, soundSource = 'user', all: boolean | null = null): Json => ({
  principal: 'sam',
  sound: { all, when: null, tone: null, volume: null, default: { on: true, tone: 'chime', volume: 50 } },
  workspaces: [{ projectId: 'p1', name: 'p1', threadPush: true, sound, soundSource }],
})
const fire = (m: Map<string, Set<() => void>>, id: string): void => m.get(id)?.forEach((fn) => fn())
const settle = (): Promise<void> => new Promise((r) => setTimeout(r, 0))

beforeEach(() => {
  __resetMySoundsForTests()
  net.get.mockReset()
  net.post.mockReset()
  useToastStore.setState({ toasts: [] })
})
afterEach(() => __resetMySoundsForTests())

describe('my sounds', () => {
  it('keeps one copy per server, each read through its own scope', async () => {
    net.get.mockImplementation(async (s) => answer(s.id === 'a'))
    attachMySounds(scope('a'))
    attachMySounds(scope('b'))
    await settle()
    expect(agentSoundOn(mySounds('a'), 'p1')).toBe(true)
    expect(agentSoundOn(mySounds('b'), 'p1')).toBe(false)
    expect(net.get.mock.calls.map(([s, r]) => [s.id, r])).toEqual([['a', 'notify/prefs'], ['b', 'notify/prefs']])
  })

  it('reads again when that server says your choices changed, and on its hello', async () => {
    net.get.mockResolvedValueOnce(answer(true)).mockResolvedValueOnce(answer(false)).mockResolvedValueOnce(answer(true))
    attachMySounds(scope('a'))
    await settle()
    fire(net.changed, 'a')
    await settle()
    expect(agentSoundOn(mySounds('a'), 'p1')).toBe(false)
    fire(net.hello, 'a')
    await settle()
    expect(agentSoundOn(mySounds('a'), 'p1')).toBe(true)
  })

  it('an older server is never asked', async () => {
    attachMySounds(scope('a', false))
    await settle()
    expect(net.get).not.toHaveBeenCalled()
    expect(agentSoundOn(mySounds('a'), 'p1')).toBeNull()
    const fn = vi.fn()
    whenMySoundsKnown('a', fn)
    expect(fn.mock.calls).toEqual([[null]])
  })

  it('a sound due before your choices are read waits for them, and gets them', async () => {
    let give: (v: unknown) => void = () => {}
    net.get.mockReturnValueOnce(new Promise((r) => (give = r)))
    attachMySounds(scope('a'))
    const fn = vi.fn()
    whenMySoundsKnown('a', fn)
    await settle()
    expect(fn).not.toHaveBeenCalled()
    give(answer(false))
    await settle()
    expect(fn).toHaveBeenCalledTimes(1)
    expect(agentSoundOn(fn.mock.calls[0][0], 'p1')).toBe(false)
  })

  it('turning one agent off shows at once, writes only your own record, and a refusal puts it back', async () => {
    net.get.mockResolvedValue(answer(true, 'default'))
    const a = scope('a')
    attachMySounds(a)
    await settle()
    net.post.mockResolvedValueOnce(answer(false))
    const done = setAgentSound(a, 'p1', false)
    expect(agentSoundOn(mySounds('a'), 'p1')).toBe(false)
    await done
    expect(net.post.mock.calls).toEqual([[a, 'notify/prefs', { workspace: { projectId: 'p1', sound: false } }]])
    net.post.mockRejectedValueOnce(new Error('view only'))
    await setAgentSound(a, 'p1', true)
    expect(agentSoundOn(mySounds('a'), 'p1')).toBe(false)
    expect(useToastStore.getState().toasts.map((t) => t.message).join()).toContain('view only')
  })

  it('the copy goes with its last reader, so the next login there starts clean', async () => {
    net.get.mockResolvedValue(answer(false))
    const [one, two] = [attachMySounds(scope('a')), attachMySounds(scope('a'))]
    await settle()
    expect(net.get).toHaveBeenCalledTimes(1)
    one()
    expect(mySounds('a')).not.toBeNull()
    two()
    expect(mySounds('a')).toBeNull()
  })

  it('an agent not listed yet follows your choice for all, else the shared default', async () => {
    net.get.mockResolvedValueOnce(answer(true, 'all', false)).mockResolvedValueOnce(answer(true))
    attachMySounds(scope('a'))
    attachMySounds(scope('b'))
    await settle()
    expect(agentSoundOn(mySounds('a'), 'new')).toBe(false)
    expect(agentSoundOn(mySounds('b'), 'new')).toBe(true)
  })

  // ── P1-1: one server's choices never decide for another ──
  it('moving to an older server forgets the last server’s choices at once', async () => {
    const primary = { id: 'primary', has: true, serverSupports: () => primary.has }
    net.get.mockResolvedValue(answer(true, 'all', true))
    attachMySounds(primary as unknown as ServerScope)
    await settle()
    expect(agentSoundOn(mySounds('primary'), 'p1')).toBe(true)
    primary.has = false
    resetMySounds(primary)
    expect(mySounds('primary')).toBeNull()
    await settle()
    expect(net.get).toHaveBeenCalledTimes(1)
    const fn = vi.fn()
    whenMySoundsKnown('primary', fn)
    expect(fn.mock.calls).toEqual([[null]])
  })

  it('a hello from a server without the feature clears the copy too', async () => {
    const a = { id: 'a', has: true, serverSupports: () => a.has }
    net.get.mockResolvedValue(answer(false))
    attachMySounds(a as unknown as ServerScope)
    await settle()
    a.has = false
    fire(net.hello, 'a')
    expect(mySounds('a')).toBeNull()
  })

  it('an answer on its way from the last server is dropped, and lets go of a waiting sound', async () => {
    let old: (v: unknown) => void = () => {}
    let write: (v: unknown) => void = () => {}
    net.get.mockReturnValueOnce(new Promise((r) => (old = r))).mockResolvedValueOnce(answer(false))
    const a = scope('primary')
    attachMySounds(a)
    const due = vi.fn()
    whenMySoundsKnown('primary', due)
    net.post.mockReturnValueOnce(new Promise((r) => (write = r)))
    const saving = setAgentSound(a, 'p1', true)
    resetMySounds(a)
    await settle()
    old(answer(true, 'all', true))
    write(answer(true))
    await saving
    await settle()
    expect(agentSoundOn(mySounds('primary'), 'p1')).toBe(false)
    expect(due).not.toHaveBeenCalled()
  })

  // ── P1-4: choices that can't be read ──
  describe('a read that fails', () => {
    let warn: ReturnType<typeof vi.spyOn>
    beforeEach(() => {
      vi.useFakeTimers()
      warn = vi.spyOn(console, 'warn').mockImplementation(() => {})
    })
    afterEach(() => {
      warn.mockRestore()
      vi.useRealTimers()
    })
    const tick = (ms = 0): Promise<unknown> => vi.advanceTimersByTimeAsync(ms)

    it('never known: that one sound is left out, and it recovers by itself', async () => {
      net.get.mockRejectedValueOnce(new Error('offline')).mockRejectedValueOnce(new Error('offline')).mockResolvedValue(answer(true))
      attachMySounds(scope('a'))
      const first = vi.fn()
      whenMySoundsKnown('a', first)
      await tick()
      expect(first).not.toHaveBeenCalled()
      await tick(RETRY_FIRST_MS)
      expect(net.get).toHaveBeenCalledTimes(2)
      await tick(RETRY_FIRST_MS * 2)
      expect(net.get).toHaveBeenCalledTimes(3)
      const next = vi.fn()
      whenMySoundsKnown('a', next)
      expect(next).toHaveBeenCalledTimes(1)
      // Known now: nothing more is asked.
      await tick(RETRY_MAX_MS * 3)
      expect(net.get).toHaveBeenCalledTimes(3)
    })

    it('never known: the next finished turn asks again at once', async () => {
      net.get.mockRejectedValueOnce(new Error('offline')).mockResolvedValue(answer(false))
      attachMySounds(scope('a'))
      await tick()
      const fn = vi.fn()
      whenMySoundsKnown('a', fn)
      await tick()
      expect(fn).toHaveBeenCalledTimes(1)
      expect(agentSoundOn(fn.mock.calls[0][0], 'p1')).toBe(false)
    })

    it('known before: the last known choices go on deciding, and it is tried again', async () => {
      net.get.mockResolvedValueOnce(answer(false)).mockRejectedValueOnce(new Error('offline')).mockResolvedValue(answer(true))
      attachMySounds(scope('a'))
      await tick()
      fire(net.changed, 'a')
      await tick()
      const fn = vi.fn()
      whenMySoundsKnown('a', fn)
      expect(agentSoundOn(fn.mock.calls[0][0], 'p1')).toBe(false)
      await tick(RETRY_FIRST_MS)
      expect(agentSoundOn(mySounds('a'), 'p1')).toBe(true)
    })

    it('waits longer each time, a minute at most, and stops with its last reader', async () => {
      net.get.mockRejectedValue(new Error('offline'))
      const release = attachMySounds(scope('a'))
      await tick()
      const gaps: number[] = []
      for (let n = 1; n < 7; n++) {
        let waited = 0
        while (net.get.mock.calls.length === n) {
          await tick(1000)
          waited += 1000
        }
        gaps.push(waited)
      }
      expect(gaps).toEqual([5000, 10_000, 20_000, 40_000, 60_000, 60_000])
      release()
      await tick(RETRY_MAX_MS * 3)
      expect(net.get).toHaveBeenCalledTimes(7)
    })

    const refused = (status: number, message: string, code: string | null = null): Error => new DaemonHttpError(message, status, code)

    it.each([
      ['the login’s name is reserved', refused(403, 'this login’s name is reserved', 'reserved_login')],
    ])('for good (%s): the shared default decides, and it isn’t asked over and over', async (_why, err) => {
      net.get.mockRejectedValue(err)
      attachMySounds(scope('a'))
      const fn = vi.fn()
      whenMySoundsKnown('a', fn)
      await tick()
      expect(fn.mock.calls).toEqual([[null]])
      await tick(RETRY_MAX_MS * 3)
      expect(net.get).toHaveBeenCalledTimes(1)
    })

    // The daemon's own words, read from its source, through the app's real
    // reading of an answer.
    it.each([
      ['told to the owner', 'crates/k2-daemon-ctx/src/cli_response.rs', /r#"(\{"error":"route not found"\})"#/],
      ['told to a login', 'crates/k2-daemon/src/routes/route_policy.rs', /r#"(\{"error":"route_unclassified",.*?\})"#/],
    ])('for good (the server has no such route, %s): the shared default decides, and it isn’t asked over and over', async (_to, file, says) => {
      const body = readFileSync(file, 'utf8').match(says)?.[1]
      if (!body) throw new Error(`${file} no longer says it this way`)
      const real = await vi.importActual<typeof import('@/lib/daemon-cli')>('@/lib/daemon-cli')
      const server: ServerScope = { ...fakeScope('a.example.com'), creds: async () => ({ port: 443, token: 't', host: 'a.example.com', secure: true }) }
      vi.stubGlobal('fetch', vi.fn(async () => new Response(body, { status: 404, headers: { 'content-type': 'application/json' } })))
      const err: unknown = await real.daemonCliGet(server, 'notify/prefs').catch((e: unknown) => e)
      vi.unstubAllGlobals()
      expect(err).toBeInstanceOf(DaemonHttpError)
      net.get.mockRejectedValue(err)
      attachMySounds(scope('a'))
      const fn = vi.fn()
      whenMySoundsKnown('a', fn)
      await tick()
      expect(fn.mock.calls).toEqual([[null]])
      await tick(RETRY_MAX_MS * 3)
      expect(net.get).toHaveBeenCalledTimes(1)
    })

    it.each([
      ['signed out', refused(401, 'sign in')],
      ['a 403 while signing in again', refused(403, 'invalid or missing token')],
      ['a 403 for the role', refused(403, 'needs an admin', 'role_required')],
      ['the relay’s 404 while the server is away', refused(404, '<html>404 page not found</html>')],
      ['the server is starting', refused(503, 'not migrated yet', 'not_ready')],
      ['a 500', refused(500, 'store')],
      ['a 502 from the relay', refused(502, 'Bad Gateway')],
      ['a timeout', new DOMException('The operation timed out', 'TimeoutError')],
      ['no network', new TypeError('Failed to fetch')],
    ])('for now (%s): the sound is left out, and it keeps trying', async (_why, err) => {
      net.get.mockRejectedValueOnce(err).mockRejectedValueOnce(err).mockRejectedValueOnce(err).mockResolvedValue(answer(false))
      attachMySounds(scope('a'))
      const fn = vi.fn()
      whenMySoundsKnown('a', fn)
      await tick(RETRY_FIRST_MS * 7)
      expect(fn).not.toHaveBeenCalled()
      expect(net.get).toHaveBeenCalledTimes(4)
      expect(agentSoundOn(mySounds('a'), 'p1')).toBe(false)
    })

    it('a refusal for good is forgotten once it is asked again: another login there may have choices', async () => {
      net.get.mockRejectedValueOnce(refused(403, 'reserved', 'reserved_login')).mockRejectedValueOnce(new TypeError('Failed to fetch')).mockResolvedValue(answer(false))
      attachMySounds(scope('a'))
      await tick()
      fire(net.hello, 'a')
      const fn = vi.fn()
      whenMySoundsKnown('a', fn)
      await tick()
      expect(fn).not.toHaveBeenCalled()
      await tick(RETRY_FIRST_MS)
      expect(agentSoundOn(mySounds('a'), 'p1')).toBe(false)
    })

    it.each([
      ['reserved login', refused(403, 'reserved', 'reserved_login')],
      ['missing route', refused(404, 'route not found')],
    ])('after a refusal for good (%s), another reader attaching does not ask again', async (_why, err) => {
      net.get.mockRejectedValue(err)
      attachMySounds(scope('a'))
      await tick()
      expect(net.get).toHaveBeenCalledTimes(1)
      attachMySounds(scope('a'))
      await tick()
      expect(net.get).toHaveBeenCalledTimes(1)
    })

    it('an armed retry timer is stopped during setAgentSound so its reply is not dropped', async () => {
      net.get.mockResolvedValueOnce(answer(true)).mockRejectedValueOnce(new Error('offline')).mockResolvedValue(answer(true))
      const a = scope('a')
      attachMySounds(a)
      await tick()
      fire(net.changed, 'a')
      await tick()
      expect(net.get).toHaveBeenCalledTimes(2)
      let finishPost: (v: unknown) => void = () => {}
      net.post.mockReturnValueOnce(new Promise((r) => (finishPost = r)))
      const saving = setAgentSound(a, 'p1', false)
      await tick(RETRY_FIRST_MS)
      expect(net.get).toHaveBeenCalledTimes(2)
      finishPost(answer(false))
      await saving
      expect(agentSoundOn(mySounds('a'), 'p1')).toBe(false)
    })

    it('if setAgentSound fails while a retry is armed, reading resumes', async () => {
      net.get.mockResolvedValueOnce(answer(true)).mockRejectedValueOnce(new Error('offline')).mockResolvedValueOnce(answer(false))
      const a = scope('a')
      attachMySounds(a)
      await tick()
      fire(net.changed, 'a')
      await tick()
      net.post.mockRejectedValueOnce(new Error('offline'))
      await setAgentSound(a, 'p1', false)
      await tick()
      expect(net.get).toHaveBeenCalledTimes(3)
      expect(agentSoundOn(mySounds('a'), 'p1')).toBe(false)
    })
  })
})
