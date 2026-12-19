import { afterEach, describe, expect, it, vi } from 'vitest'
import { BRAND_IS_OURS, ZONE, boxHost } from '@/lib/hosts'
import { brandHostsModule } from '@/test-utils/brand-hosts-module'
import {
  addressManagedByProvider,
  runTunnelSwitch,
  type TunnelSwitchDeps,
  type TunnelSwitchProgress,
  type TunnelSwitchReport,
} from './tunnel-switch'

function jsonResponse(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  })
}

function okReport(overrides: Partial<TunnelSwitchReport> = {}): TunnelSwitchReport {
  return {
    ok: true,
    changed: true,
    previousSubdomain: 'afs',
    subdomain: 'rig1-mac',
    steps: [
      { step: 'config', ok: true, detail: 'bound rig1-mac.k2.dev (was afs.k2.dev)' },
      { step: 'listener', ok: true, detail: 'stopped the encrypted listener and certificate renewer for afs.k2.dev' },
      { step: 'certificate', ok: true, detail: 'certificate and encrypted listener ready for rig1-mac.k2.dev (port 50123)' },
      { step: 'tunnel', ok: true, detail: 'connected as https://rig1-mac.k2.dev' },
    ],
    rolledBack: false,
    ...overrides,
  }
}

interface Recorder {
  calls: string[]
  progress: TunnelSwitchProgress[]
  bodies: Record<string, unknown>[]
}

function deps(
  rec: Recorder,
  opts: {
    claim?: { claimed: boolean; holder: string | null } | Error | null
    response?: Response | Error
  },
): TunnelSwitchDeps {
  return {
    claim:
      opts.claim === null
        ? null
        : async (label) => {
            rec.calls.push(`claim:${label}`)
            if (opts.claim instanceof Error) throw opts.claim
            return opts.claim ?? { claimed: true, holder: 'dev-me' }
          },
    releaseLease: async (label) => {
      rec.calls.push(`release:${label}`)
    },
    postSwitch: async (body) => {
      rec.calls.push('switch')
      rec.bodies.push(body)
      if (opts.response instanceof Error) throw opts.response
      return opts.response ?? jsonResponse(200, okReport())
    },
  }
}

function recorder(): Recorder {
  return { calls: [], progress: [], bodies: [] }
}

const request = {
  from: 'afs',
  to: 'rig1-mac',
  token: 'tok-new',
  deviceId: 'dev-me',
  deviceLabel: 'MacIntel',
  start: true,
}

describe('runTunnelSwitch', () => {
  it('claims the new name first, lets the daemon switch, then releases the old lease', async () => {
    const rec = recorder()
    const out = await runTunnelSwitch(request, deps(rec, {}), (p) => rec.progress.push(p))
    expect(out.ok).toBe(true)
    expect(out.error).toBeNull()
    expect(rec.calls).toEqual(['claim:rig1-mac', 'switch', 'release:afs'])
    expect(rec.bodies).toEqual([
      { subdomain: 'rig1-mac', token: 'tok-new', deviceId: 'dev-me', deviceLabel: 'MacIntel', start: true },
    ])
    expect(rec.progress.map((p) => p.phase)).toEqual(['claim', 'daemon', 'done'])
    const done = rec.progress[2]
    expect(done.message).toBe(`Now connected as ${boxHost('rig1-mac')}.`)
    expect(done.steps.map((s) => s.step)).toEqual(['config', 'listener', 'certificate', 'tunnel'])
  })

  it('a claim held by another device changes nothing on this device', async () => {
    const rec = recorder()
    const out = await runTunnelSwitch(
      request,
      deps(rec, { claim: { claimed: false, holder: 'dev-other' } }),
      (p) => rec.progress.push(p),
    )
    expect(out).toMatchObject({ ok: false, unchanged: true, rolledBack: false })
    expect(out.error).toBe(`${boxHost('rig1-mac')} is in use on another device — stop it there first.`)
    expect(rec.calls).toEqual(['claim:rig1-mac'])
    expect(rec.progress.map((p) => p.phase)).toEqual(['claim', 'failed'])
  })

  it('a failed claim request changes nothing', async () => {
    const rec = recorder()
    const out = await runTunnelSwitch(request, deps(rec, { claim: new Error('session expired') }), () => {})
    expect(out).toMatchObject({ ok: false, unchanged: true, error: 'session expired' })
    expect(rec.calls).toEqual(['claim:rig1-mac'])
  })

  it('a daemon rollback is reported with the old name and frees the new lease', async () => {
    const rec = recorder()
    const report = okReport({
      ok: false,
      rolledBack: true,
      subdomain: 'afs',
      error: 'cert broker rejected the tunnel token (invalid_token): bad',
      steps: [
        { step: 'config', ok: true, detail: 'bound rig1-mac.k2.dev (was afs.k2.dev)' },
        { step: 'certificate', ok: false, detail: 'cert broker rejected the tunnel token (invalid_token): bad' },
        { step: 'rollback', ok: true, detail: 'restored afs.k2.dev and its connection' },
      ],
    })
    const out = await runTunnelSwitch(
      request,
      deps(rec, { response: jsonResponse(200, report) }),
      (p) => rec.progress.push(p),
    )
    expect(out.ok).toBe(false)
    expect(out.rolledBack).toBe(true)
    expect(out.error).toBe(
      `Switch to ${boxHost('rig1-mac')} failed: cert broker rejected the tunnel token (invalid_token): bad. ${boxHost('afs')} was put back.`,
    )
    expect(rec.calls).toEqual(['claim:rig1-mac', 'switch', 'release:rig1-mac'])
    const failed = rec.progress[rec.progress.length - 1]
    expect(failed.phase).toBe('failed')
    expect(failed.steps.map((s) => `${s.step}:${s.ok}`)).toEqual(['config:true', 'certificate:false', 'rollback:true'])
  })

  it('a 400 from the daemon (bad input) shows its error and frees the new lease', async () => {
    const rec = recorder()
    const out = await runTunnelSwitch(
      request,
      deps(rec, { response: jsonResponse(400, { error: 'invalid subdomain "X"' }) }),
      () => {},
    )
    expect(out).toMatchObject({ ok: false, unchanged: true, error: 'invalid subdomain "X"' })
    expect(rec.calls).toEqual(['claim:rig1-mac', 'switch', 'release:rig1-mac'])
  })

  it('a daemon that does not answer is an error, not a hang', async () => {
    const rec = recorder()
    const out = await runTunnelSwitch(request, deps(rec, { response: new Error('Failed to fetch') }), () => {})
    expect(out).toMatchObject({ ok: false, error: 'Failed to fetch' })
    expect(rec.calls).toEqual(['claim:rig1-mac', 'switch', 'release:rig1-mac'])
  })

  it('without an account session the daemon still switches (nothing to claim)', async () => {
    const rec = recorder()
    const out = await runTunnelSwitch(request, deps(rec, { claim: null }), (p) => rec.progress.push(p))
    expect(out.ok).toBe(true)
    expect(rec.calls).toEqual(['switch', 'release:afs'])
    expect(rec.progress.map((p) => p.phase)).toEqual(['daemon', 'done'])
  })

  it('binding after a release (no current name, tunnel off) releases nothing', async () => {
    const rec = recorder()
    const out = await runTunnelSwitch(
      { ...request, from: '', start: false },
      deps(rec, { response: jsonResponse(200, okReport({ previousSubdomain: null })) }),
      (p) => rec.progress.push(p),
    )
    expect(out.ok).toBe(true)
    expect(rec.calls).toEqual(['claim:rig1-mac', 'switch'])
    expect(rec.bodies[0].start).toBe(false)
    expect(rec.progress[rec.progress.length - 1].message).toBe(`Saved ${boxHost('rig1-mac')}. Turn on the connection under Status.`)
  })

  it('switching to the same name (repair) keeps its lease', async () => {
    const rec = recorder()
    const out = await runTunnelSwitch({ ...request, from: 'rig1-mac' }, deps(rec, {}), () => {})
    expect(out.ok).toBe(true)
    expect(rec.calls).toEqual(['claim:rig1-mac', 'switch'])
  })
})

describe('addressManagedByProvider (multi-zone A2b)', () => {
  afterEach(() => {
    vi.doUnmock('@/lib/hosts.generated')
    vi.resetModules()
  })

  it('is true for a non-platform primary zone and false when no zone is sent', () => {
    expect(addressManagedByProvider({ primary_zone: 'partner.example' })).toBe(true)
    expect(addressManagedByProvider({ primary_zone: 'k2.dev' })).toBe(!BRAND_IS_OURS)
    expect(addressManagedByProvider({ primary_zone: 'k5.dev' })).toBe(!BRAND_IS_OURS)
    expect(addressManagedByProvider({ primary_zone: 'K5.DEV' })).toBe(!BRAND_IS_OURS)
    if (!BRAND_IS_OURS) {
      expect(addressManagedByProvider({ primary_zone: ZONE })).toBe(true)
    }
    expect(addressManagedByProvider({ primary_zone: '' })).toBe(false)
    expect(addressManagedByProvider({ primary_zone: null })).toBe(false)
    expect(addressManagedByProvider({})).toBe(false)
    expect(addressManagedByProvider(null)).toBe(false)
    expect(addressManagedByProvider(undefined)).toBe(false)
  })

  it('counts both k2.dev and k5.dev as ours in brand k2 and brand k5, and counts a partner zone as provider-managed', async () => {
    for (const brandDir of ['brand/k2', 'brand/k5']) {
      const file = brandHostsModule(brandDir)
      vi.resetModules()
      vi.doMock('@/lib/hosts.generated', () => import(/* @vite-ignore */ file))
      const mod = await import('./tunnel-switch')
      expect(mod.addressManagedByProvider({ primary_zone: 'k2.dev' }), `${brandDir} k2.dev`).toBe(false)
      expect(mod.addressManagedByProvider({ primary_zone: 'k5.dev' }), `${brandDir} k5.dev`).toBe(false)
      expect(mod.addressManagedByProvider({ primary_zone: 'K2.DEV' }), `${brandDir} K2.DEV`).toBe(false)
      expect(mod.addressManagedByProvider({ primary_zone: 'partner.example' }), `${brandDir} partner`).toBe(true)
      expect(mod.addressManagedByProvider({ primary_zone: null }), `${brandDir} null`).toBe(false)
    }
    const xyFile = brandHostsModule('brand/xy')
    vi.resetModules()
    vi.doMock('@/lib/hosts.generated', () => import(/* @vite-ignore */ xyFile))
    const xyMod = await import('./tunnel-switch')
    const xyHosts = await import('@/lib/hosts')
    expect(xyHosts.PLATFORM_ZONES).toEqual([])
    expect(xyMod.addressManagedByProvider({ primary_zone: xyHosts.ZONE })).toBe(true)
    expect(xyMod.addressManagedByProvider({ primary_zone: 'k2.dev' })).toBe(true)
    expect(xyMod.addressManagedByProvider({ primary_zone: 'k5.dev' })).toBe(true)
    expect(xyMod.addressManagedByProvider({ primary_zone: 'partner.example' })).toBe(true)
    expect(xyMod.addressManagedByProvider({ primary_zone: null })).toBe(false)
  })
})
