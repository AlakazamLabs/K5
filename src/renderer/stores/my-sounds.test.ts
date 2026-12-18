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

import type { ServerScope } from '@/kessel/server-scope'
import { useToastStore } from '@/stores/toast'
import {
  __resetMySoundsForTests,
  agentSoundOn,
  attachMySounds,
  mySounds,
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
    expect(fn).toHaveBeenCalledTimes(1)
  })

  it('a sound due before your choices are read waits for them; a failed read lets it go on', async () => {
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
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {})
    net.get.mockRejectedValue(new Error('offline'))
    attachMySounds(scope('b'))
    const late = vi.fn()
    whenMySoundsKnown('b', late)
    await settle()
    expect(late).toHaveBeenCalledTimes(1)
    expect(warn).toHaveBeenCalled()
    warn.mockRestore()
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
})
