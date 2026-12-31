// A `ServerScope` for room tests (Home M3). It is a plain pinned scope for
// `hostKey`: no saved host, no creds resolution of its own. Tests that mock
// `@/lib/daemon-cli` / `@/kessel/daemon-ws` key their fake daemons on
// `scope.id` or `scope.hostKey`, so two of these never share a request
// target. `creds()` throws: a test that reaches real transport with a fake
// scope has a mock missing, and should fail loudly.

import type { ServerScope } from '@/kessel/server-scope'

export function fakeScope(hostKey: string, opts?: { remote?: boolean }): ServerScope {
  const fail = (): never => {
    throw new Error(`fakeScope(${hostKey}): real transport reached; mock the request layer`)
  }
  return {
    id: `host:${hostKey}`,
    isPrimary: false,
    hostKey,
    connectionKey: `host:${hostKey}`,
    isRemote: opts?.remote ?? true,
    label: hostKey,
    connectHost: () => null,
    isWindowHost: () => false,
    creds: async () => fail(),
    httpBase: async () => fail(),
    wsBase: async () => fail(),
    serverSupports: () => true,
  }
}

/** The same, with somebody signed in there: what a request that builds its own
 *  address (lib/begun-by.ts) needs, on any server but this computer's own. */
export function signedInScope(hostKey: string): ServerScope {
  const host = { id: hostKey, label: hostKey, hostname: hostKey, port: 443, secure: true, username: 'ana', token: 'ana-1', remember: false, lastConnectedAt: null }
  return { ...fakeScope(hostKey), connectHost: () => host }
}
