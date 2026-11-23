// The third-party notices the server's programs carry: the daemon serves its
// own embedded copy as plain text (`GET /cli/third-party-notices`), never a
// file from the network. A dev build answers a short placeholder.
import { daemonCliGetText } from '@/lib/daemon-cli'
import { primaryScope } from '@/kessel/server-scope'

export async function fetchThirdPartyNotices(): Promise<string> {
  return daemonCliGetText(primaryScope(), 'third-party-notices')
}
