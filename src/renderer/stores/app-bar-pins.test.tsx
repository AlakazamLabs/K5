// @vitest-environment jsdom
// The App Bar's pins: one list per server and name, kept over a reload, the
// same in every window, and nothing kept for nobody.

import { act, cleanup, renderHook } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ web: false }))
vi.mock('@/lib/is-web', async (real) => ({ ...(await real<object>()), isWebClient: () => h.web }))
vi.mock('@/lib/shared-whoami', () => ({ loadWhoami: () => new Promise(() => {}) }))

import type { ServerScope } from '@/kessel/server-scope'
import { noteSignedInAs, resetSignedInAsForTests } from '@/lib/signed-in-as'
import { APP_BAR_PINS_KEY, STARTING_PINS, canPin, pinsOwner, reloadAppBarPinsForTests, setAppPinned, useAppBarPins } from './app-bar-pins'

const local = { isRemote: false, hostKey: 'local', connectHost: () => null } as unknown as ServerScope
const remote = (username: string, hostKey = 'pier.example.test:443', token = `t-${username}`): ServerScope =>
  ({ isRemote: true, hostKey, connectHost: () => ({ username, token }) }) as unknown as ServerScope
const pins = (scope: ServerScope): readonly string[] => renderHook(() => useAppBarPins(scope)).result.current.pins
const stored = (): Record<string, string[]> => JSON.parse(localStorage.getItem(APP_BAR_PINS_KEY) ?? '{}') as Record<string, string[]>

beforeEach(() => {
  h.web = false
  localStorage.clear()
  resetSignedInAsForTests()
  reloadAppBarPinsForTests()
})
afterEach(cleanup)

describe('the pins', () => {
  it('guard: the starting set until something is changed; from then on the person\'s own, over a reload too', () => {
    expect(pins(local)).toEqual(['chat', 'terminal', 'browser', 'files'])
    expect(localStorage.getItem(APP_BAR_PINS_KEY)).toBe(null)
    const view = renderHook(() => useAppBarPins(local))
    act(() => view.result.current.setPinned!('doc:pptx', true))
    act(() => view.result.current.setPinned!('browser', false))
    expect(view.result.current.pins).toEqual(['chat', 'terminal', 'files', 'doc:pptx'])
    reloadAppBarPinsForTests()
    expect(pins(local)).toEqual(['chat', 'terminal', 'files', 'doc:pptx'])
  })

  it('guard: everything unpinned stays unpinned', () => {
    for (const k of STARTING_PINS) setAppPinned(pinsOwner(local)!, k, false)
    reloadAppBarPinsForTests()
    expect(pins(local)).toEqual([])
  })

  it('guard: each login has its own, on each server; the same person has them back', () => {
    setAppPinned(pinsOwner(remote('ana'))!, 'doc:dxf', true)
    expect(pins(remote('ana'))).toContain('doc:dxf')
    expect(pins(remote('Ana'))).toContain('doc:dxf')
    for (const other of [remote('ben'), remote('ana', 'dock.example.test:443'), local]) expect(pins(other)).toEqual(STARTING_PINS)
  })

  it('guard: a page that doesn\'t know who is signed in shows the starting set and keeps nothing; once it knows, theirs', () => {
    setAppPinned(pinsOwner(remote('ana'))!, 'browser', false)
    const before = stored()
    h.web = true
    const view = renderHook(() => useAppBarPins(remote('', 'pier.example.test:443', 'web-token')))
    expect([view.result.current.pins, view.result.current.setPinned]).toEqual([STARTING_PINS, null])
    expect(stored()).toEqual(before)
    act(() => noteSignedInAs('web-token', { username: 'ana' }))
    expect(view.result.current.pins).toEqual(['chat', 'terminal', 'files'])
    expect(view.result.current.setPinned).not.toBe(null)
  })

  it('guard: a second window follows, and neither loses the other\'s change', () => {
    const here = renderHook(() => useAppBarPins(local))
    // The other window pins one: this one's store hears it by the storage event.
    localStorage.setItem(APP_BAR_PINS_KEY, JSON.stringify({ [pinsOwner(local)!]: ['chat', 'mobile'] }))
    // Changed here before that event came: the other's is kept.
    act(() => here.result.current.setPinned!('design', true))
    expect(here.result.current.pins).toEqual(['chat', 'mobile', 'design'])
    localStorage.setItem(APP_BAR_PINS_KEY, JSON.stringify({ [pinsOwner(local)!]: ['terminal'] }))
    act(() => void window.dispatchEvent(new StorageEvent('storage', { key: APP_BAR_PINS_KEY })))
    expect(here.result.current.pins).toEqual(['terminal'])
  })

  it('a kind this version doesn\'t know stays kept, unseen; what is no list is none', () => {
    localStorage.setItem(APP_BAR_PINS_KEY, JSON.stringify({ [pinsOwner(local)!]: ['chat', 'doc:later'], 'x\n': 'no', 'y\n': [1] }))
    reloadAppBarPinsForTests()
    expect(pins(local)).toEqual(['chat'])
    setAppPinned(pinsOwner(local)!, 'files', true)
    expect(stored()).toEqual({ [pinsOwner(local)!]: ['chat', 'doc:later', 'files'] })
    for (const bad of ['{', '[]', '"x"', 'null']) {
      localStorage.setItem(APP_BAR_PINS_KEY, bad)
      reloadAppBarPinsForTests()
      expect(pins(local), bad).toEqual(STARTING_PINS)
    }
  })

  it('guard: storage that is full: this window keeps every change, another window\'s and another login\'s too, and writes them once it can', () => {
    const me = pinsOwner(local)!
    setAppPinned(me, 'mobile', true)
    const full = vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new DOMException('full', 'QuotaExceededError')
    })
    setAppPinned(me, 'design', true)
    setAppPinned(me, 'browser', false)
    expect(pins(local)).toEqual(['chat', 'terminal', 'files', 'mobile', 'design'])
    // Another window's change arrives: no unsaved one is lost by it.
    full.mockRestore()
    localStorage.setItem(APP_BAR_PINS_KEY, JSON.stringify({ [me]: ['chat'], 'pier\nana': ['files'] }))
    act(() => void window.dispatchEvent(new StorageEvent('storage', { key: APP_BAR_PINS_KEY })))
    expect(pins(local)).toEqual(['chat', 'terminal', 'files', 'mobile', 'design'])
    setAppPinned(me, 'agent', true)
    expect(stored()).toEqual({ [me]: ['chat', 'terminal', 'files', 'mobile', 'design', 'agent'], 'pier\nana': ['files'] })
  })

  it('guard: a kind kept twice is pinned once', () => {
    localStorage.setItem(APP_BAR_PINS_KEY, JSON.stringify({ [pinsOwner(local)!]: ['chat', 'files', 'chat', 'files'] }))
    reloadAppBarPinsForTests()
    expect(pins(local)).toEqual(['chat', 'files'])
  })

  it('guard: any other file can\'t be pinned: it is no app', () => {
    expect(['file', 'doc:pptx', 'changes', 'chat', 'nothing'].map(canPin)).toEqual([false, true, true, true, false])
  })
})
