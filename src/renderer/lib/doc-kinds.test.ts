// The kinds of file K5 can start new: one list, one entry per file type, the
// templates pinned byte for byte, and product names that find a kind but are
// never shown. Slides comes and goes by its one entry.

import { createHash } from 'node:crypto'
import { readdirSync, readFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { describe, expect, it } from 'vitest'
import { DOC_KINDS, PRODUCT_SEARCH_WORDS, docKind, docKindOfFile, findDocKinds, newExtension, opensMultiplayer, productNamesOf } from './doc-kinds'
import { TEMPLATE_PINS } from './template-bytes'

/** A kind's template, by its path under lib/templates/ (text ones in text/). */
const templateOf = (k: (typeof DOC_KINDS)[number]): string | null =>
  k.make && 'textTemplate' in k.make ? `text/${k.make.textTemplate}` : k.make && 'binaryTemplate' in k.make ? k.make.binaryTemplate : null

const WITHOUT_SLIDES = DOC_KINDS.filter((k) => k.id !== 'pptx')

describe('the kinds list', () => {
  it('ships one entry per server file type, each with its core and type', () => {
    expect(DOC_KINDS.map((k) => [k.name, k.extensions.join(' '), `${k.fileType.core}/${k.fileType.type}`])).toEqual([
      ['Document', 'md', 'markdown/markdown'],
      ['Text', 'txt', 'text/plain'],
      ['Table', 'csv', 'text/tables'],
      ['Web page', 'html', 'text/web'],
      ['Code', 'py js', 'text/code'],
      ['Data', 'json', 'text/data'],
      ['Board', 'k5board', 'board/board'],
      ['CAD drawing', 'dxf', 'cad/dxf'],
      ['Slides', 'pptx', 'slides/pptx'],
    ])
    expect(new Set(DOC_KINDS.map((k) => k.id)).size).toBe(DOC_KINDS.length)
    expect(new Set(DOC_KINDS.map((k) => `${k.fileType.core}/${k.fileType.type}`)).size).toBe(DOC_KINDS.length)
    expect(docKind('dxf')?.make).toEqual({ textTemplate: 'blank.dxf' })
    expect(docKind('pptx')?.make).toEqual({ binaryTemplate: 'blank.pptx' })
    expect(newExtension(docKind('code')!)).toBe('py')
    expect(docKind('markdown')?.make).toEqual({ content: '' })
    expect(docKind('board')?.make).toEqual({ board: true })
  })

  it('guard: a file\'s kind is read off its name, whatever its case or folder; any other file has none', () => {
    const kinds = (names: string[]): Array<string | undefined> => names.map((n) => docKindOfFile(n)?.id)
    expect(kinds(['a.md', '/ws/Plan.DXF', 'C:\\ws\\talk.pptx', 'b.k5board', 'x.js', 'x.py', 'x.json', 'x.csv', 'x.txt', 'x.html'])).toEqual(['markdown', 'dxf', 'pptx', 'board', 'code', 'code', 'data', 'tables', 'plain', 'web'])
    expect(kinds(['photo.png', 'Makefile', '.md', 'md', '/a.md/notes', 'a.', ''])).toEqual(Array(7).fill(undefined))
  })

  it('guard: every template a kind names is pinned and in lib/templates, byte for byte as pinned', () => {
    const named = DOC_KINDS.map(templateOf).filter((t): t is string => t !== null)
    expect(named.length).toBeGreaterThan(0)
    for (const name of named) {
      const pin = TEMPLATE_PINS[name]
      expect(pin, `no pin for ${name}`).toBeTruthy()
      const bytes = readFileSync(resolve(__dirname, 'templates', name))
      expect(bytes.length, name).toBe(pin.size)
      expect(createHash('sha256').update(bytes).digest('hex'), name).toBe(pin.sha256)
    }
  })

  it('guard: the blank drawing keeps CRLF on every line', () => {
    const text = readFileSync(resolve(__dirname, 'templates/text/blank.dxf'), 'latin1')
    const lines = text.split('\n')
    expect(lines.at(-1)).toBe('')
    expect(lines.slice(0, -1)).toHaveLength(1024)
    expect(lines.slice(0, -1).every((l) => l.endsWith('\r'))).toBe(true)
  })

  it('guard: product words only where the kind handles that format', () => {
    expect(PRODUCT_SEARCH_WORDS).toEqual({ dxf: ['autocad'], pptx: ['powerpoint'] })
    expect(productNamesOf()).toEqual(['autocad', 'powerpoint'])
    expect(productNamesOf(DOC_KINDS.filter((k) => k.id === 'markdown'))).toEqual([])
  })

  it('finds a kind by its name, extension and words; case, spaces, dots and hyphens do not count', () => {
    expect(findDocKinds('python').map((m) => [m.kind.id, m.shown])).toEqual([['code', 'python']])
    expect(findDocKinds('.PY').map((m) => [m.kind.id, m.shown])).toEqual([['code', '.py']])
    expect(findDocKinds('.CSV').map((m) => [m.kind.id, m.shown])).toEqual([['tables', '.csv']])
    expect(findDocKinds('white-board').map((m) => [m.kind.id, m.shown])).toEqual([['board', 'whiteboard']])
  })

  it('guard: a product word finds its kind, but what is shown is our name and the extension, never the product', () => {
    for (const word of productNamesOf()) {
      for (const typed of [word, word.toUpperCase(), `${word.slice(0, 4)} ${word.slice(4)}`]) {
        const found = findDocKinds(typed)
        expect(found.length, typed).toBeGreaterThan(0)
        for (const m of found) {
          const shown = `${m.kind.name} ${m.shown ?? ''}`.toLowerCase().replace(/\s+/g, '')
          expect(shown, typed).not.toContain(word.toLowerCase())
        }
      }
    }
    expect(findDocKinds('auto cad').map((m) => [m.kind.name, m.shown])).toEqual([['CAD drawing', '.dxf']])
    expect(findDocKinds('power point').map((m) => [m.kind.name, m.shown])).toEqual([['Slides', '.pptx']])
  })

  it('guard: Slides comes and goes by its one entry', () => {
    // With it: listed, found, and its product name is one the screen must not show.
    expect(findDocKinds('').map((m) => m.kind.id)).toContain('pptx')
    expect(findDocKinds('presentation').map((m) => m.kind.id)).toEqual(['pptx'])
    expect(productNamesOf()).toContain('powerpoint')
    // Without it (the list less that entry): nothing finds it, and no product name of it.
    expect(findDocKinds('', WITHOUT_SLIDES).map((m) => m.kind.id)).not.toContain('pptx')
    for (const q of ['slides', 'pptx', 'powerpoint', 'deck']) expect(findDocKinds(q, WITHOUT_SLIDES), q).toEqual([])
    expect(productNamesOf(WITHOUT_SLIDES)).not.toContain('powerpoint')
  })

  it('guard: nothing but its entry names Slides or .pptx in the + panel or the blank-file maker', () => {
    const plus = resolve(__dirname, '../components/PlusMenu')
    const files = [
      ...readdirSync(plus).filter((f) => /\.(ts|tsx)$/.test(f) && !/\.(test|wktest)\./.test(f)).map((f) => join(plus, f)),
      resolve(__dirname, 'blank-file.ts'),
    ]
    for (const f of files) expect(readFileSync(f, 'utf8'), f).not.toMatch(/pptx|slides/i)
  })
})

describe('opensMultiplayer with the file-types feature', () => {
  const board = DOC_KINDS.find((k) => k.fileType.core === 'board')!
  const cores = (on: boolean, types: Array<{ id: string; on: boolean }> | null) =>
    ({ canChange: true, boardFilePreview: true, saves: null, later: [], cores: [{ id: board.fileType.core, name: 'Board', status: 'beta', description: '', view: 'garden', on, open: { files: 0, participants: 0, paths: [] }, lastChange: null, types: types?.map((t) => ({ ...t, name: t.id, extensions: [] })) ?? null }] }) as never
  it('guard: a core with no types of its own (Board) follows its own switch', () => {
    expect(opensMultiplayer(board, cores(true, []), true)).toBe(true)
    expect(opensMultiplayer(board, cores(false, []), true)).toBe(false)
  })
  it('guard: a core with types: the kind’s own switch counts too', () => {
    expect(opensMultiplayer(board, cores(true, [{ id: board.fileType.type, on: false }]), true)).toBe(false)
    expect(opensMultiplayer(board, cores(true, [{ id: board.fileType.type, on: true }]), true)).toBe(true)
  })
})
