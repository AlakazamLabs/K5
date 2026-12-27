// Our own SHA-256 gives what the standard's examples and Node's say.
import { createHash } from 'node:crypto'
import { describe, expect, it } from 'vitest'
import { sha256Bytes } from './sha256'

const of = (s: string): string => sha256Bytes(new TextEncoder().encode(s))

describe('sha256Bytes', () => {
  it('guard: the standard’s examples', () => {
    expect(of('')).toBe('e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855')
    expect(of('abc')).toBe('ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad')
    expect(of('abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq')).toBe('248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1')
    expect(of('a'.repeat(1_000_000))).toBe('cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0')
  })
  it('guard: every length round the block’s end, and any bytes, as Node says', () => {
    for (let n = 0; n <= 200; n++) {
      const b = Uint8Array.from({ length: n }, (_, i) => (i * 73 + n * 31) & 255)
      expect(sha256Bytes(b), `${n} bytes`).toBe(createHash('sha256').update(b).digest('hex'))
    }
  })
})
