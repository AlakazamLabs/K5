import { describe, expect, it } from 'vitest'
import { appGroups, appState, countLine, extensionsLine } from './multiplayer-apps'
import { parseDocCores, type DocCore } from './multiplayer-cores-api'

const type = (id: string, on = true, extensions = [id]): object => ({ id, name: `${id} files`, extensions, on })
const core = (id: string, view: string, on = true, types?: object[]): object => ({ id, name: `The ${id}`, status: 'beta', description: `About ${id}.`, view, on, open: { files: 0, participants: 0, paths: [] }, lastChange: null, ...(types ? { types } : {}) })
const data = (...cores: object[]): { cores: DocCore[] } => parseDocCores({ canChange: true, cores })
const shape = (d: { cores: DocCore[] }): unknown => appGroups(d).map((g) => [g.id, g.apps.map((a) => [a.id, a.parts.map((p) => p.type ?? p.core)])])

const ALL = [core('any-file', 'none', true, [type('images'), type('pdf', false)]), core('fab', 'none', true, [type('drill')]), core('board', 'garden', true, [type('board')]), core('markdown', 'live', true, [type('markdown')]), core('text', 'live', true, [type('plain'), type('tables', false)]), core('cad', 'none', false, [type('dxf'), type('dwg')]), core('blend', 'none', true, [type('blend')]), core('slides', 'none', true, [type('pptx')])]

describe('the apps of Settings → Multiplayer', () => {
  it('guard: grouped by what the server says of each core, in our order whatever the server’s', () => {
    expect(shape(data(...ALL))).toEqual([
      ['together', [['document', ['markdown']], ['text', ['plain', 'tables']]]],
      ['board', [['board', ['board']]]],
      ['agents', [['slides', ['pptx']], ['cad', ['dxf', 'dwg', 'blend', 'drill']]]],
      ['other', [['any-file', ['images', 'pdf']]]],
    ])
  })

  it('guard: a core this app doesn’t know is in the right group, under the server’s own words', () => {
    const [together, agents] = appGroups(data(core('grid', 'live', true, [type('csv')]), core('word', 'none', true, [type('docx')])))
    expect([together.id, together.apps[0].name, together.apps[0].line]).toEqual(['together', 'The grid', 'About grid.'])
    expect([agents.id, agents.apps[0].name]).toEqual(['agents', 'The word'])
  })

  it('guard: a core that becomes live moves by itself, also out of an app of several', () => {
    expect(shape(data(core('cad', 'none', true, [type('dxf')]), core('blend', 'live', true, [type('blend')])))).toEqual([
      ['together', [['blend', ['blend']]]],
      ['agents', [['cad', ['dxf']]]],
    ])
  })

  it('guard: a type counts as on only while its core is', () => {
    const cad = appGroups(data(...ALL)).find((g) => g.id === 'agents')!.apps[1]
    expect(cad.parts.map((p) => p.on)).toEqual([false, false, true, true])
    expect([appState(cad), countLine(cad)]).toEqual(['mixed', '2 of 4 on.'])
  })

  it('guard: a server without types: one switch for each core, named by us', () => {
    const [text] = appGroups(data(core('text', 'live', false)))
    expect(text.apps[0].parts).toEqual([{ core: 'text', type: null, name: 'Text or code', extensions: [], on: false }])
    const [cad] = appGroups(data(core('cad', 'none'), core('blend', 'none'), core('fab', 'none')))
    expect(cad.apps[0].parts.map((p) => p.name)).toEqual(['Drawings', '3D scenes', 'Circuit boards'])
  })

  it('guard: tables and office documents say where the other ones are, only while that app is there', () => {
    const lines = (...cores: Parameters<typeof data>): unknown[] => appGroups(data(...cores)).flatMap((g) => g.apps).flatMap((x) => x.parts).map((p) => [p.type, p.line])
    const text = core('text', 'live', true, [type('tables'), type('code')])
    const files = core('any-file', 'none', true, [type('documents'), type('pdf')])
    expect(lines(core('markdown', 'live', true, [type('markdown')]), text, files)).toEqual([
      ['markdown', undefined],
      ['tables', 'Spreadsheet files are under All other files.'],
      ['code', undefined],
      ['documents', 'Markdown files are under Document.'],
      ['pdf', undefined],
    ])
    expect(lines(text)).toEqual([['tables', undefined], ['code', undefined]])
    expect(lines(files)).toEqual([['documents', undefined], ['pdf', undefined]])
  })

  it('guard: all on, all off, and the first few extensions', () => {
    const [d] = appGroups(data(core('markdown', 'live', true, [type('markdown')])))
    const [off] = appGroups(data(core('markdown', 'live', false, [type('markdown')])))
    expect([d, off].map((g) => [appState(g.apps[0]), countLine(g.apps[0])])).toEqual([[true, 'All on.'], [false, 'All off.']])
    expect([extensionsLine(['md']), extensionsLine(['js', 'ts', 'py', 'rs', 'sh']), extensionsLine([])]).toEqual(['.md', '.js .ts .py .rs…', ''])
  })

  it('guard: a type row without its switch is left out, never a guess; the rest stands', () => {
    expect(data(core('text', 'live', true, [{ id: 'plain' }, { id: 'code', on: true }])).cores[0].types).toEqual([{ id: 'code', name: 'code', extensions: [], on: true }])
  })
})
