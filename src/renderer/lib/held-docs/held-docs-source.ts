// Where the held-docs feed reads from: the daemon's snapshot route,
// `GET /cli/docs/held?workspace=<id>`. The one place the feed fetches, so a
// change to the route is a change here only.

import type { ServerScope } from '@/kessel/server-scope'
import { daemonCliGet } from '@/lib/daemon-cli'
import { parseHeldDocs, type HeldDocsSnapshot } from './held-docs'

export type HeldDocsFetcher = (scope: ServerScope, workspace: string) => Promise<HeldDocsSnapshot>

export const fetchHeldDocsFromDaemon: HeldDocsFetcher = async (scope, workspace) =>
  parseHeldDocs(await daemonCliGet<unknown>(scope, 'docs/held', { workspace }))

/** The feed's fetcher. */
export const fetchHeldDocs: HeldDocsFetcher = fetchHeldDocsFromDaemon
