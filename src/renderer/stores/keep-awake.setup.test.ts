// Set up for "Also with the lid closed": one outcome at a time, read from the
// daemon's answer (done, a cancelled password prompt, or a failure with its
// cause), and never left in the status block.

import { beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ daemonCliGet: vi.fn(), daemonCliPost: vi.fn() }))

vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: (...a: unknown[]) => h.daemonCliGet(...a),
  daemonCliPost: (...a: unknown[]) => h.daemonCliPost(...a),
}))

vi.mock('@/stores/connect-host', () => {
  const state = { activeHost: 'local' as const }
  return {
    useConnectHostStore: Object.assign((sel: (s: typeof state) => unknown) => sel(state), { getState: () => state }),
    onActiveHostChange: () => () => {},
  }
})

import { keepAwakeEntryFor, resetKeepAwakeForTests, setupResultOf, useKeepAwakeStore, type KeepAwakeTarget } from './keep-awake'
import { primaryScope } from '@/kessel/server-scope'

const TARGET: KeepAwakeTarget = { key: primaryScope().id, scope: primaryScope(), mayChange: true }

const NEEDS = {
  mode: 'always',
  state: 'lid_open_only',
  label: 'Awake (lid open only)',
  detail: 'Lid closed will still sleep: the power helper is not set up on this Mac',
  lidClosed: true,
  lidSwitch: true,
  lidSetup: 'needs_setup',
  canSetUp: true,
  canChange: true,
  platform: 'macos',
}
const READY = { ...NEEDS, state: 'lid_closed_ok', label: 'Awake, lid closed OK (on power)', lidSetup: 'ready', canSetUp: false }
const DECLINED = 'Lid closed will still sleep. The admin dialog was declined.'
const FAILED = 'Lid closed will still sleep. Helper install failed: exit 1'

const answer = (ok: boolean, message: string, ka: object) => ({ success: ok, message, keepAwake: { ...ka, message } })
const entry = () => keepAwakeEntryFor(TARGET.key)

beforeEach(() => {
  h.daemonCliGet.mockReset()
  h.daemonCliPost.mockReset()
  resetKeepAwakeForTests()
})

describe('setupResultOf', () => {
  it('guard: success is done', () => {
    expect(setupResultOf(true, 'Power helper set up.')).toEqual({ kind: 'done' })
  })
  it('guard: the daemon’s cancelled-prompt words are the neutral cancelled result', () => {
    expect(setupResultOf(false, DECLINED)).toEqual({ kind: 'declined' })
    expect(setupResultOf(false, 'The admin dialog was declined.')).toEqual({ kind: 'declined' })
  })
  it('guard: anything else failed, with its cause and without the repeated lid sentence', () => {
    expect(setupResultOf(false, FAILED)).toEqual({ kind: 'failed', reason: 'Helper install failed: exit 1' })
    expect(setupResultOf(false, undefined)).toEqual({ kind: 'failed', reason: '' })
  })
})

describe('setUp', () => {
  it('guard: busy while the prompt is open, then the outcome; the status keeps no message', async () => {
    let resolve: (v: unknown) => void = () => {}
    h.daemonCliPost.mockReturnValue(new Promise((r) => (resolve = r)))
    const run = useKeepAwakeStore.getState().setUp(TARGET)
    expect(entry().settingUp).toBe(true)
    expect(entry().busy).toBe(true)
    resolve(answer(true, 'Power helper set up.', READY))
    await run
    // By identity: the window's scope reads the connect-host store in its getters.
    const [scope, route, body] = h.daemonCliPost.mock.calls[0]
    expect(scope).toBe(TARGET.scope)
    expect([route, body]).toEqual(['power/helper', { action: 'setup' }])
    expect(entry().settingUp).toBe(false)
    expect(entry().busy).toBe(false)
    expect(entry().setupResult).toEqual({ kind: 'done' })
    expect(entry().status?.lidSetup).toBe('ready')
    expect(entry().status?.message).toBeUndefined()
    expect(entry().error).toBe(null)
  })

  it('guard: only the latest outcome shows: a failure replaces a cancel, and a new Set up clears both', async () => {
    h.daemonCliPost.mockResolvedValueOnce(answer(false, DECLINED, NEEDS))
    await useKeepAwakeStore.getState().setUp(TARGET)
    expect(entry().setupResult).toEqual({ kind: 'declined' })

    h.daemonCliPost.mockRejectedValueOnce(new Error('power/helper: 500 Internal Server Error'))
    await useKeepAwakeStore.getState().setUp(TARGET)
    expect(entry().setupResult).toEqual({ kind: 'failed', reason: 'power/helper: 500 Internal Server Error' })
    expect(entry().error).toBe(null)

    let resolve: (v: unknown) => void = () => {}
    h.daemonCliPost.mockReturnValueOnce(new Promise((r) => (resolve = r)))
    const run = useKeepAwakeStore.getState().setUp(TARGET)
    expect(entry().setupResult).toBe(null)
    resolve(answer(false, FAILED, NEEDS))
    await run
    expect(entry().setupResult).toEqual({ kind: 'failed', reason: 'Helper install failed: exit 1' })
  })

  it('guard: another change, or the menu closing, clears the last outcome', async () => {
    h.daemonCliPost.mockResolvedValueOnce(answer(false, DECLINED, NEEDS))
    await useKeepAwakeStore.getState().setUp(TARGET)
    h.daemonCliPost.mockResolvedValueOnce({ success: true, keepAwake: NEEDS })
    await useKeepAwakeStore.getState().setMode(TARGET, 'working')
    expect(entry().setupResult).toBe(null)

    h.daemonCliPost.mockResolvedValueOnce(answer(false, DECLINED, NEEDS))
    await useKeepAwakeStore.getState().setUp(TARGET)
    useKeepAwakeStore.getState().clearSetupResult(TARGET.key)
    expect(entry().setupResult).toBe(null)
  })

  it('guard: a caller who may not change it sends nothing', async () => {
    await useKeepAwakeStore.getState().setUp({ ...TARGET, mayChange: false })
    expect(h.daemonCliPost).not.toHaveBeenCalled()
    expect(entry().settingUp).toBe(false)
  })
})
