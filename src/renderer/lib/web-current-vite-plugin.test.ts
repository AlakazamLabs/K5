import { describe, expect, it } from 'vitest'
import { readFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { CLIENT_PROTOCOL } from './boot-status-view'
import { webCurrentBody, webCurrentPlugin } from './web-current-vite-plugin'

const ROOT = resolve(__dirname, '../../..')
const read = (p: string) => readFileSync(join(ROOT, p), 'utf8')

describe('the web build writes current.json into its version folder', () => {
  it('emits it under its fixed name, with the version and the protocol', () => {
    const files: unknown[] = []
    const plugin = webCurrentPlugin('0.47.8') as unknown as { generateBundle: (this: unknown) => void }
    plugin.generateBundle.call({ emitFile: (f: unknown) => files.push(f) })
    expect(files).toEqual([{ type: 'asset', fileName: 'current.json', source: '{"version":"0.47.8","protocol":1}' }])
    expect(JSON.parse(webCurrentBody('0.47.8-rc.1'))).toEqual({ version: '0.47.8-rc.1', protocol: CLIENT_PROTOCOL })
  })

  it('is in the web build', () => {
    expect(read('vite.config.web.ts')).toMatch(/plugins: \[[^\n]*webCurrentPlugin\(version\)/)
  })

  it('names the same protocol as the server, the loader and the upload', () => {
    const n = (file: string, re: RegExp) => Number(re.exec(read(file))?.[1])
    expect(n('crates/k2-daemon/src/boot_status.rs', /pub const PROTOCOL: u32 = (\d+);/)).toBe(CLIENT_PROTOCOL)
    expect(n('web/loader/loader.js', /var CLIENT_PROTOCOL = (\d+);/)).toBe(CLIENT_PROTOCOL)
    expect(n('scripts/publish-web-bundles.sh', /^WEB_PROTOCOL=(\d+)$/m)).toBe(CLIENT_PROTOCOL)
  })
})
