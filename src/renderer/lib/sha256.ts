// SHA-256 for a page where the browser gives none: `crypto.subtle` is only
// there on a secure connection, not on a server opened over plain http. Used
// where it is missing (lib/editor/save-model/write.ts), for the check that a
// save never writes over another one. FIPS 180-4.

const primes = (n: number): number[] => {
  const out: number[] = []
  for (let c = 2; out.length < n; c++) if (out.every((p) => c % p !== 0)) out.push(c)
  return out
}
/** The first 32 bits of a root's fraction. */
const fraction = (x: number): number => Math.floor((x - Math.floor(x)) * 2 ** 32) | 0
const K = Int32Array.from(primes(64), (p) => fraction(Math.cbrt(p)))
const H0 = Int32Array.from(primes(8), (p) => fraction(Math.sqrt(p)))

/** `bytes`' SHA-256, 64 lowercase hex. */
export function sha256Bytes(bytes: Uint8Array): string {
  // The bytes, a 1 bit, zeros, and the length in bits, in 64-byte blocks.
  const data = new Uint8Array((((bytes.length + 8) >>> 6) + 1) << 6)
  data.set(bytes)
  data[bytes.length] = 0x80
  const view = new DataView(data.buffer)
  view.setUint32(data.length - 8, Math.floor(bytes.length / 2 ** 29))
  view.setUint32(data.length - 4, (bytes.length << 3) >>> 0)

  const h = Int32Array.from(H0)
  const w = new Int32Array(64)
  const turn = (x: number, n: number): number => (x >>> n) | (x << (32 - n))
  for (let at = 0; at < data.length; at += 64) {
    for (let i = 0; i < 16; i++) w[i] = view.getInt32(at + i * 4)
    for (let i = 16; i < 64; i++) {
      const [a, b] = [w[i - 15], w[i - 2]]
      w[i] = w[i - 16] + (turn(a, 7) ^ turn(a, 18) ^ (a >>> 3)) + w[i - 7] + (turn(b, 17) ^ turn(b, 19) ^ (b >>> 10))
    }
    let [a, b, c, d, e, f, g, last] = h
    for (let i = 0; i < 64; i++) {
      const one = (last + (turn(e, 6) ^ turn(e, 11) ^ turn(e, 25)) + ((e & f) ^ (~e & g)) + K[i] + w[i]) | 0
      const two = ((turn(a, 2) ^ turn(a, 13) ^ turn(a, 22)) + ((a & b) ^ (a & c) ^ (b & c))) | 0
      last = g
      g = f
      f = e
      e = (d + one) | 0
      d = c
      c = b
      b = a
      a = (one + two) | 0
    }
    ;[a, b, c, d, e, f, g, last].forEach((v, i) => (h[i] += v))
  }
  return Array.from(h, (v) => (v >>> 0).toString(16).padStart(8, '0')).join('')
}
