// The blank files the app makes new ones from (lib/templates/), as bytes.
//
// This is the only place that reads a template's bytes. It reads the app's
// own bundled file from the app's own origin, by the URL Vite gives a `?url`
// import of a file in lib/templates/: never a daemon call, never another
// host, never a URL from anywhere else. A web host can answer a missing file
// with its index page and a 200, so the bytes are checked before anyone uses
// them: always their length and first bytes against the pin, and their
// sha256 too wherever the page can compute one (a page served over plain
// http has no crypto.subtle).

/** A template's pin: its size, sha256 and, for a binary one, the bytes it
 *  starts with. */
export interface TemplatePin {
  size: number
  sha256: string
  magic?: readonly number[]
}

/** A zip file's first bytes ("PK\x03\x04"). */
const ZIP_MAGIC = [0x50, 0x4b, 0x03, 0x04] as const

/** Every template's pin, by its path under lib/templates/: the one place
 *  they live. A test checks them against the files on disk. */
export const TEMPLATE_PINS: Readonly<Record<string, TemplatePin>> = {
  'text/blank.dxf': { size: 6229, sha256: 'f728b348746872594f9f0b7f05f54f3d3ae63a7a3bf96d053448d0967be57074' },
  'blank.pptx': { size: 7063, sha256: '41bf3d8e5dd2ab07099e7aaef4ffe60893fddf65c698edc6242aa25cce163e0e', magic: ZIP_MAGIC },
}

/** The bundled binary templates' URLs, by file name (`?url` imports, loaded
 *  when asked). Only lib/templates/ itself: the text ones in text/ are read
 *  as text elsewhere. */
const TEMPLATE_URLS = import.meta.glob<string>('./templates/blank.*', { query: '?url', import: 'default' })

async function sha256Hex(subtle: SubtleCrypto, bytes: Uint8Array): Promise<string> {
  const digest = await subtle.digest('SHA-256', bytes as unknown as BufferSource)
  return Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, '0')).join('')
}

/** Are these the pinned file's bytes (its path under lib/templates/)? */
export async function isPinnedTemplate(path: string, bytes: Uint8Array): Promise<boolean> {
  const pin = TEMPLATE_PINS[path]
  if (!pin || bytes.length !== pin.size) return false
  if (pin.magic && pin.magic.some((b, i) => bytes[i] !== b)) return false
  const subtle = globalThis.crypto?.subtle
  return !subtle || (await sha256Hex(subtle, bytes)) === pin.sha256
}

/** A template's bytes when they are the pinned file; null when it isn't
 *  bundled, isn't pinned, can't be read, or isn't the pinned file. */
export async function readTemplateBytes(name: string): Promise<Uint8Array | null> {
  const load = TEMPLATE_URLS[`./templates/${name}`]
  if (!load) return null
  try {
    const res = await fetch(await load())
    if (!res.ok) return null
    const bytes = new Uint8Array(await res.arrayBuffer())
    return (await isPinnedTemplate(name, bytes)) ? bytes : null
  } catch {
    return null
  }
}
