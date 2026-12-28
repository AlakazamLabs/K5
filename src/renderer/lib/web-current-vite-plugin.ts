/**
 * The web build's `current.json`: `{"version":"<ver>","protocol":<n>}` in the
 * version's own folder (`/app/<ver>/current.json`), so the signed manifest
 * lists it like every other file there. The relays point `/app/current.json`
 * at the newest release's; the loader (web/loader/loader.js) reads that one.
 */
import type { Plugin } from 'vite'
import { CLIENT_PROTOCOL } from './boot-status-view'

export const WEB_CURRENT_FILE = 'current.json'

export function webCurrentBody(version: string): string {
  return JSON.stringify({ version, protocol: CLIENT_PROTOCOL })
}

export function webCurrentPlugin(version: string): Plugin {
  return {
    name: 'k2-web-current',
    apply: 'build',
    generateBundle() {
      this.emitFile({ type: 'asset', fileName: WEB_CURRENT_FILE, source: webCurrentBody(version) })
    },
  }
}
