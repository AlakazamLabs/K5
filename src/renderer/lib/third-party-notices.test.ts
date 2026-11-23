// Settings → Third-party notices: the app's bundled copy first, the daemon's
// copy only when there is none (hosted web, or no file in the app).
import { beforeEach, describe, expect, it, vi } from 'vitest'

const invoke = vi.hoisted(() => vi.fn())
const daemonCliGetText = vi.hoisted(() => vi.fn(async () => 'daemon copy'))
const isWeb = vi.hoisted(() => vi.fn(() => false))
vi.mock('@tauri-apps/api/core', () => ({ invoke }))
vi.mock('@/lib/daemon-cli', () => ({ daemonCliGetText }))
vi.mock('@/lib/is-web', () => ({ isWebClient: () => isWeb() }))
vi.mock('@/kessel/server-scope', () => ({ primaryScope: () => 'primary' }))

import { fetchThirdPartyNotices } from './third-party-notices'

describe('fetchThirdPartyNotices', () => {
  beforeEach(() => {
    invoke.mockReset()
    daemonCliGetText.mockClear()
    isWeb.mockReturnValue(false)
  })

  it('reads the bundled copy first and never asks the daemon then', async () => {
    invoke.mockResolvedValue('bundled copy')
    await expect(fetchThirdPartyNotices()).resolves.toBe('bundled copy')
    expect(invoke).toHaveBeenCalledWith('third_party_notices_bundled')
    expect(daemonCliGetText).not.toHaveBeenCalled()
  })

  it('asks the daemon when the app has no bundled file', async () => {
    invoke.mockResolvedValue(null)
    await expect(fetchThirdPartyNotices()).resolves.toBe('daemon copy')
    expect(daemonCliGetText).toHaveBeenCalledWith('primary', 'third-party-notices')
  })

  it('asks the daemon when the command is missing (an older app)', async () => {
    invoke.mockRejectedValue(new Error('unknown command'))
    await expect(fetchThirdPartyNotices()).resolves.toBe('daemon copy')
  })

  it('the hosted web client goes straight to the daemon', async () => {
    isWeb.mockReturnValue(true)
    await expect(fetchThirdPartyNotices()).resolves.toBe('daemon copy')
    expect(invoke).not.toHaveBeenCalled()
  })
})
