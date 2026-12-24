// The command a server's own agents type. A line this app writes for an
// agent on another server ("Open: k5 inbox read …") names the command that
// server has: a K2 server has no `k5`. Never this app's own name for it.

import { canonicalHostKey } from '@/lib/host-key'
import { isPartialBootView, type BootStatusLike } from '@/lib/boot-status-view'
import { BRAND_IS_OURS } from '@/lib/hosts'
import { CLI_NAME } from '@/lib/brand'

/** The command of a server that hasn't said its own. In our brands `k2`:
 *  a server older than the report has only that one, and a K5 server still
 *  takes it. In a brand that isn't ours, its own command. */
const UNREPORTED_CLI = BRAND_IS_OURS ? 'k2' : CLI_NAME

/** What a command's name may look like: it goes into an agent's chat. */
const CLI_SHAPE = /^[a-z][a-z0-9-]{0,31}$/

/** By host key, so a server switch never reads the last server's. */
const byHost = new Map<string, string>()

/** Note the `cliName` of a server's `/boot-status`. A stranger's view, which
 *  never carries it, changes nothing; a full body without it (an older
 *  server) or with an odd one forgets what was known. */
export function noteServerCli(hostKey: string, body: (BootStatusLike & { cliName?: unknown }) | null | undefined): void {
  if (!body || isPartialBootView(body)) return
  const name = body.cliName
  if (typeof name === 'string' && CLI_SHAPE.test(name)) byHost.set(canonicalHostKey(hostKey), name)
  else byHost.delete(canonicalHostKey(hostKey))
}

/** The command on the server `scope` points at now. */
export function serverCliName(scope: { readonly hostKey: string }): string {
  return byHost.get(canonicalHostKey(scope.hostKey)) ?? UNREPORTED_CLI
}

/** For tests: forget what the servers said. */
export function resetServerCliForTests(): void {
  byHost.clear()
}
