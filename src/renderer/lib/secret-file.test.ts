import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { expect, it } from 'vitest'
import { isSecretFile } from './secret-file'

it('by name, wherever it is', () => {
  for (const p of ['/ws/.env', '/ws/.env.local', '/ws/.ENVRC', '/ws/tls/server.pem', '/ws/a.key', 'C:\\ws\\id_rsa', '/home/a/.ssh/config', '/home/a/.docker/config.json', '/ws/credentials.json']) expect(isSecretFile(p), p).toBe(true)
  for (const p of ['/ws/notes.txt', '/ws/environment.ts', '/ws/.key', '/ws/keys.md', '/ws/env', '/ws/docker/config.json', '']) expect(isSecretFile(p), p).toBe(false)
})

it("guard: the server's lists of names are these", () => {
  const rust = readFileSync(join(__dirname, '../../../crates/k2-core/src/secret_paths.rs'), 'utf8')
  const here = readFileSync(join(__dirname, 'secret-file.ts'), 'utf8')
  for (const list of ['KEY_NAMES', 'KEY_EXTS', 'LOGIN_FILES', 'SECRET_DIRS']) {
    const names = [...(new RegExp(`const ${list}: [^=]*= &\\[([^\\]]*)\\]`).exec(rust)?.[1] ?? '').matchAll(/"([^"]+)"/g)].map((m) => m[1])
    expect(names.length, list).toBeGreaterThan(0)
    for (const n of names) expect(here, `${list}: ${n}`).toContain(`'${n}'`)
  }
})
