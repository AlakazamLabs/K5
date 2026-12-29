// The colours the numbers run through come from the build's own logo (the
// brand's mark), so another brand's look back is in that brand's colours. A
// logo without colour gives the plain pair.

import { INK, type Tone } from './blocks'

export const PLAIN_TONE: Tone = { top: '#5B6B82', bottom: '#8C9BB0' }

const hex = (n: number): string => Math.round(Math.max(0, Math.min(255, n))).toString(16).padStart(2, '0')

/** The mean colour of the logo's upper and lower coloured parts. `data` is
 *  RGBA, `width` pixels a row. */
export function toneOfPixels(data: ArrayLike<number>, width: number): Tone {
  const rows: Array<{ n: number; r: number; g: number; b: number }> = []
  const height = Math.floor(data.length / 4 / width)
  for (let y = 0; y < height; y++) {
    const row = { n: 0, r: 0, g: 0, b: 0 }
    for (let x = 0; x < width; x++) {
      const i = (y * width + x) * 4
      const [r, g, b, a] = [data[i], data[i + 1], data[i + 2], data[i + 3]]
      const [hi, lo] = [Math.max(r, g, b), Math.min(r, g, b)]
      // Coloured and solid: paper, ink and soft edges don't count.
      if (a < 200 || hi < 70 || (hi - lo) / hi < 0.45) continue
      row.n++
      row.r += r
      row.g += g
      row.b += b
    }
    if (row.n >= Math.max(2, width * 0.04)) rows.push(row)
  }
  if (rows.length < 3) return PLAIN_TONE
  const part = Math.max(1, Math.round(rows.length / 8))
  const mean = (some: typeof rows): string => {
    const sum = some.reduce((a, r) => ({ n: a.n + r.n, r: a.r + r.r, g: a.g + r.g, b: a.b + r.b }))
    return `#${hex(sum.r / sum.n)}${hex(sum.g / sum.n)}${hex(sum.b / sum.n)}`
  }
  return { top: mean(rows.slice(0, part)), bottom: mean(rows.slice(-part)) }
}

/** The same colour, a little darker: numbers on a light ground. */
export function deeper(colour: string, by = 0.1): string {
  const part = (at: number): string => hex(parseInt(colour.slice(at, at + 2), 16) * (1 - by))
  return `#${part(1)}${part(3)}${part(5)}`
}

const part = (colour: string, at: number): number => parseInt(colour.slice(at, at + 2), 16) / 255
/** How well two colours stand apart, 1 to 21. */
export function contrast(a: string, b: string): number {
  const light = (colour: string): number => {
    const [r, g, u] = [1, 3, 5].map((at) => part(colour, at)).map((v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4))
    return 0.2126 * r + 0.7152 * g + 0.0722 * u + 0.05
  }
  const [x, y] = [light(a), light(b)]
  return Math.max(x, y) / Math.min(x, y)
}
/** The brand's colour at full strength, as a large ground: bright enough for
 *  dark letters, deep enough for the cream bars. */
export function loud(colour: string): string {
  const [r, g, b] = [1, 3, 5].map((at) => part(colour, at))
  const [hi, lo] = [Math.max(r, g, b), Math.min(r, g, b)]
  const hue = hi - lo < 0.08 ? null : ((hi === r ? (g - b) / (hi - lo) : hi === g ? (b - r) / (hi - lo) + 2 : (r - g) / (hi - lo) + 4) + 6) % 6
  const at = (light: number): string => {
    const reach = hue === null ? 0 : Math.min(light, 1 - light)
    const one = (n: number): string => {
      const k = (n + (hue ?? 0) * 2) % 12
      return hex((light - reach * Math.max(-1, Math.min(k - 3, 9 - k, 1))) * 255)
    }
    return `#${one(0)}${one(8)}${one(4)}`
  }
  let light = 0.55
  while (light < 0.9 && contrast(at(light), INK) < 6) light += 0.01
  while (light > 0.2 && contrast(at(light), INK) > 10) light -= 0.01
  return at(light)
}

export interface BrandLook {
  tone: Tone
  logo: HTMLImageElement | null
  /** The logo spells the product's name: it isn't written beside it. */
  spelled?: boolean
}

/** The logo and its colours; the plain pair when it can't be read. */
export async function readBrandLook(src: string): Promise<BrandLook> {
  try {
    const logo = new Image()
    logo.src = src
    await logo.decode()
    const size = 96
    const canvas = document.createElement('canvas')
    canvas.width = size
    canvas.height = size
    const c = canvas.getContext('2d', { willReadFrequently: true })
    if (!c) return { tone: PLAIN_TONE, logo }
    c.drawImage(logo, 0, 0, size, size)
    return { tone: toneOfPixels(c.getImageData(0, 0, size, size).data, size), logo }
  } catch {
    // A logo that can't be drawn: the page goes on in the plain colours.
    return { tone: PLAIN_TONE, logo: null }
  }
}
