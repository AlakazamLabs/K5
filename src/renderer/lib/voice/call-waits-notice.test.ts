// One system notification when a call waits for the person's answer and no
// window that shows the notice is in front.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { PRODUCT_NAME } from '@/lib/brand'
import { CALL_WINDOW_LABEL } from './call-view'

type Win = { label: string; focused: boolean }
const app = vi.hoisted(() => ({ windows: [] as Win[] }))
vi.mock('@tauri-apps/api/window', () => ({
  getAllWindows: async () => app.windows.map((w) => ({ label: w.label, isFocused: async () => w.focused })),
}))
import { CLAIM_MS, tellCallWaits } from './call-waits-notice'

/** The browser's locks, shared by the app's windows: `ifAvailable` only. */
function locks() {
  const held = new Set<string>()
  return {
    request: async (name: string, _o: unknown, job: (lock: object | null) => Promise<void>) => {
      if (held.has(name)) return job(null)
      held.add(name)
      try {
        return await job({ name })
      } finally {
        held.delete(name)
      }
    },
  }
}

const notify = vi.fn(async (_title: string, _body: string) => {})
const tells = async (): Promise<void> => {
  void tellCallWaits(notify)
  await vi.advanceTimersByTimeAsync(0)
}

beforeEach(() => {
  vi.useFakeTimers()
  vi.stubGlobal('navigator', { locks: locks() })
  notify.mockClear()
})
afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
})

describe('a call that waits for an answer', () => {
  it.each([
    ['another app in front', [{ label: 'main', focused: false }, { label: 'window-2', focused: false }], 1],
    ['minimised (a minimised window has no focus)', [{ label: 'main', focused: false }], 1],
    ["only the call's own window in front", [{ label: 'main', focused: false }, { label: CALL_WINDOW_LABEL, focused: true }], 1],
    ['the main window in front', [{ label: 'main', focused: true }], 0],
    ['another main window in front', [{ label: 'main', focused: false }, { label: CALL_WINDOW_LABEL, focused: false }, { label: 'window-2', focused: true }], 0],
  ])('%s', async (_w, windows, times) => {
    app.windows = windows
    await tells()
    expect(notify).toHaveBeenCalledTimes(times)
  })

  it.each(['with locks', 'without'])('says it once for all windows, and again the next time; no room and nobody is named (%s)', async (kind) => {
    if (kind === 'without') {
      const kept = new Map<string, string>()
      vi.stubGlobal('navigator', {})
      vi.stubGlobal('localStorage', { getItem: (k: string) => kept.get(k) ?? null, setItem: (k: string, v: string) => void kept.set(k, v) })
    }
    app.windows = [{ label: 'main', focused: false }]
    await tells()
    await tells()
    expect(notify.mock.calls).toEqual([[PRODUCT_NAME, `Your call paused with a question about recording. Open ${PRODUCT_NAME} to answer.`]])
    await vi.advanceTimersByTimeAsync(CLAIM_MS)
    await tells()
    expect(notify).toHaveBeenCalledTimes(2)
  })

  it('without locks and without storage it is still said, and not with a main window in front', async () => {
    vi.stubGlobal('navigator', {})
    app.windows = [{ label: 'main', focused: true }]
    await tells()
    expect(notify).not.toHaveBeenCalled()
    app.windows = [{ label: 'main', focused: false }]
    await tells()
    expect(notify).toHaveBeenCalledTimes(1)
  })

  it('a system that refuses it changes nothing for the call', async () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {})
    app.windows = [{ label: 'main', focused: false }]
    notify.mockRejectedValueOnce(new Error('no'))
    await expect(tellCallWaits(notify)).resolves.toBeUndefined()
    expect(warn).toHaveBeenCalledTimes(1)
    warn.mockRestore()
  })
})
