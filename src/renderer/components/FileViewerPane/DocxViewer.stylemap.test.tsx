// @vitest-environment jsdom

// The Word viewer with the real mammoth: an ordinary document keeps its
// headings, and a style map embedded in the file isn't read.

import { describe, it, expect, afterEach, vi } from 'vitest'
import { render, cleanup, waitFor } from '@testing-library/react'

interface Mammoth {
  convertToHtml(input: { arrayBuffer: ArrayBuffer }, options?: { includeEmbeddedStyleMap?: boolean }): Promise<{ value: string }>
  embedStyleMap(input: { arrayBuffer: ArrayBuffer }, styleMap: string): Promise<{ toArrayBuffer(): ArrayBuffer }>
}

const daemonCliGet = vi.fn()
vi.mock('@/lib/daemon-cli', () => ({ daemonCliGet: (...args: unknown[]) => daemonCliGet(...args) }))
vi.mock('@/components/Room/RoomContext', () => ({ useRoom: () => ({ scope: 'test-scope' }) }))
// Node resolves mammoth's build for Node, which takes no ArrayBuffer; the
// app bundles the browser's.
vi.mock('mammoth', async () => ({ default: await browserMammoth() }))

import { DocxViewer } from './DocxViewer'

async function browserMammoth(): Promise<Mammoth> {
  const m = await vi.importActual<{ default?: Mammoth } & Mammoth>('mammoth/mammoth.browser.js')
  return m.default ?? m
}

/** A zip of `files`, stored (no compression). */
function zip(files: Record<string, string>): ArrayBuffer {
  const enc = new TextEncoder()
  const parts: Uint8Array[] = []
  const central: Uint8Array[] = []
  let at = 0
  for (const [name, text] of Object.entries(files)) {
    const n = enc.encode(name)
    const data = enc.encode(text)
    const local = new DataView(new ArrayBuffer(30))
    local.setUint32(0, 0x04034b50, true)
    local.setUint16(4, 20, true)
    local.setUint32(18, data.length, true)
    local.setUint32(22, data.length, true)
    local.setUint16(26, n.length, true)
    const entry = new DataView(new ArrayBuffer(46))
    entry.setUint32(0, 0x02014b50, true)
    entry.setUint16(4, 20, true)
    entry.setUint16(6, 20, true)
    entry.setUint32(20, data.length, true)
    entry.setUint32(24, data.length, true)
    entry.setUint16(28, n.length, true)
    entry.setUint32(42, at, true)
    parts.push(new Uint8Array(local.buffer), n, data)
    central.push(new Uint8Array(entry.buffer), n)
    at += 30 + n.length + data.length
  }
  const size = central.reduce((s, p) => s + p.length, 0)
  const end = new DataView(new ArrayBuffer(22))
  end.setUint32(0, 0x06054b50, true)
  end.setUint16(8, Object.keys(files).length, true)
  end.setUint16(10, Object.keys(files).length, true)
  end.setUint32(12, size, true)
  end.setUint32(16, at, true)
  const all = [...parts, ...central, new Uint8Array(end.buffer)]
  const out = new Uint8Array(all.reduce((s, p) => s + p.length, 0))
  let o = 0
  for (const p of all) {
    out.set(p, o)
    o += p.length
  }
  return out.buffer
}

const W = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
const para = (style: string, text: string): string =>
  `<w:p><w:pPr><w:pStyle w:val="${style}"/></w:pPr><w:r><w:t>${text}</w:t></w:r></w:p>`
const style = (id: string, name: string): string => `<w:style w:type="paragraph" w:styleId="${id}"><w:name w:val="${name}"/></w:style>`

/** A heading, a paragraph with a bold word, and one in a style of the file's own. */
const docx = (): ArrayBuffer =>
  zip({
    '[Content_Types].xml':
      '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/>' +
      '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>' +
      '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>',
    '_rels/.rels':
      '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" ' +
      'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>',
    'word/_rels/document.xml.rels':
      '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" ' +
      'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>',
    'word/styles.xml': `<w:styles ${W}>${style('Heading1', 'heading 1')}${style('Aside', 'Aside')}</w:styles>`,
    'word/document.xml':
      `<w:document ${W}><w:body>${para('Heading1', 'Plan')}` +
      '<w:p><w:r><w:t xml:space="preserve">Some </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>bold</w:t></w:r></w:p>' +
      `${para('Aside', 'By the way')}</w:body></w:document>`,
  })

const PLAIN = '<h1>Plan</h1><p>Some <strong>bold</strong></p><p>By the way</p>'

async function shown(file: ArrayBuffer): Promise<string> {
  const base64 = btoa(Array.from(new Uint8Array(file), (b) => String.fromCharCode(b)).join(''))
  daemonCliGet.mockResolvedValue({ base64 })
  const { container } = render(<DocxViewer filePath="/w/plan.docx" />)
  await waitFor(() => expect(container.querySelector('.docx-body')).not.toBeNull())
  return container.querySelector('.docx-body')!.innerHTML
}

describe('DocxViewer and style maps', () => {
  afterEach(() => cleanup())

  it('shows an ordinary document as mammoth does by default', async () => {
    const mammoth = await browserMammoth()
    expect((await mammoth.convertToHtml({ arrayBuffer: docx() })).value).toBe(PLAIN)
    expect(await shown(docx())).toBe(PLAIN)
  })

  it('shows a file with an embedded style map without it', async () => {
    const mammoth = await browserMammoth()
    const file = (await mammoth.embedStyleMap({ arrayBuffer: docx() }, "p[style-name='Aside'] => h2:fresh")).toArrayBuffer()
    // The map is in the file, and mammoth reads it unless told not to.
    expect((await mammoth.convertToHtml({ arrayBuffer: file })).value).toContain('<h2>By the way</h2>')
    expect(await shown(file)).toBe(PLAIN)
  })
})
