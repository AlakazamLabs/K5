// The third-party notices. The desktop app reads the copy it carries
// (third-party-notices.txt under _up_/resources in its resources;
// the bundled file first). With no bundled copy (the hosted web client, a
// dev build without one) it asks the daemon, which serves its own embedded
// copy as plain text (`GET /cli/third-party-notices`), never a file from
// the network. A dev build answers a short placeholder.
import { invoke } from '@tauri-apps/api/core'
import { daemonCliGetText } from '@/lib/daemon-cli'
import { isWebClient } from '@/lib/is-web'
import { primaryScope } from '@/kessel/server-scope'

async function bundledCopy(): Promise<string | null> {
  if (isWebClient()) return null
  try {
    const text = await invoke<string | null>('third_party_notices_bundled')
    return typeof text === 'string' && text.length > 0 ? text : null
  } catch {
    // An app without the command (an older build): the daemon's copy.
    return null
  }
}

export async function fetchThirdPartyNotices(): Promise<string> {
  return (await bundledCopy()) ?? daemonCliGetText(primaryScope(), 'third-party-notices')
}
