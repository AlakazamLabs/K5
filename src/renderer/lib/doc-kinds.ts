// The kinds of file K5 can start new, one entry per file type. The + panel
// and Settings both read this one list, so a kind's name, icon and search
// words never drift between them. Adding a kind is adding one entry.
//
// Each entry says how a blank one is made (lib/blank-file.ts):
//   - `content`: a text file made with this content (often empty);
//   - `textTemplate`: a text file made with a blank file's exact text (its
//     line endings kept), from lib/templates/text/;
//   - `binaryTemplate`: a blank file's exact bytes, from lib/templates/;
//   - `board`: the daemon makes a whole board file itself.
// The templates are made by us: no stock file, no author or path inside.
//
// Each entry also names the server's file type it belongs to, as a core and
// a type id. Whether a kind opens in multiplayer is decided this way: a
// server with the file-types feature decides per type; a server without it
// decides by the core's switch alone.

import type { DocCores } from '@/components/Settings/sections/multiplayer-cores-api'
import { CSV_EXTS, HTML_EXTS, MARKDOWN_EXTS } from '@/components/FileViewerPane/fileCategory'

/** Where a kind stands in the + panel's New file column: Write, Draw or
 *  Present. A kind with no group (and not under another) isn't shown there. */
export type DocKindGroup = 'write' | 'draw' | 'present'

/** The groups, in the order the column shows them, and their headings. */
export const DOC_KIND_GROUPS: ReadonlyArray<{ id: DocKindGroup; title: string }> = [
  { id: 'write', title: 'Write' },
  { id: 'draw', title: 'Draw' },
  { id: 'present', title: 'Present' },
]

/** The glyph a kind is drawn with. */
export type DocKindIcon = 'document' | 'text' | 'code' | 'data' | 'table' | 'web' | 'board' | 'cad' | 'presentation'

/** The server's file type a kind belongs to: its core and the type's id. */
export interface DocKindType {
  core: string
  type: string
}

/** How a blank file of a kind is made. */
export type DocKindMake = { content: string } | { textTemplate: string } | { binaryTemplate: string } | { board: true }

export interface DocKind {
  /** Stable id (the server's type id). */
  id: string
  /** Our own neutral name ("CAD drawing"), what the screen shows. */
  name: string
  /** A new one, in a sentence ("a new CAD drawing"). */
  phrase: string
  /** Its extensions without the dot; a new one gets the first. */
  extensions: readonly string[]
  /** More endings that are this kind too, for a file that is there: its icon
   *  and name. Never offered for a new one, and no search finds them. */
  alsoExtensions?: readonly string[]
  /** The server's file type it belongs to. */
  fileType: DocKindType
  icon: DocKindIcon
  /** Plain words that find it when typed. May be shown as the word that
   *  matched. */
  searchWords: readonly string[]
  /** Other companies' product names that find it when typed. SEARCH-ONLY:
   *  never shown on screen, not as a row, a "matched" hint, a tip or an
   *  aria-label. Only where this kind really opens and makes that format. */
  productSearchWords: readonly string[]
  /** How a blank one is made; null: it can't be made new. */
  make: DocKindMake | null
  /** Its group in the New file column. */
  group?: DocKindGroup
  /** The id of the kind it unfolds under (Data under Code), instead of a group. */
  under?: string
  /** A kind with several extensions unfolds into one row each, by these
   *  names ("Python" for py). */
  extensionNames?: Readonly<Record<string, string>>
  /** The tag its app carries ("Beta"), shown on its row as the app's is. */
  badge?: string
  /** It can be shown only while its core (`fileType.core`) is on: it has no
   *  other editor on the server. Off, a new one would open to nothing, so
   *  the + panel says the core is off instead of making it. */
  needsCore: boolean
}

/** The viewer's own list, less the ending a new file gets. */
const others = (dotted: readonly string[], own: string): string[] => dotted.map((e) => e.slice(1)).filter((e) => e !== own)

/** Settings and data, as Settings → Multiplayer sorts them. */
const DATA_ENDINGS = ['jsonc', 'json5', 'yaml', 'yml', 'toml', 'xml', 'plist', 'ini', 'properties', 'conf']

/** Source: with `DATA_ENDINGS` every ending the code editor has a language for
 *  (the test beside this file compares them; the editor itself is loaded only
 *  when a file is opened), and a few it shows as plain text. */
const CODE_ENDINGS = `
  mjs cjs jsx ts mts cts tsx svelte vue astro css scss less sass styl coffee
  xsl xsd dtd
  rs go c cpp h hpp cc cxx hxx swift zig d m s asm z80 wat wast
  pyw pyi rb rake gemspec lua sh bash zsh fish pl pm r ps1 psm1 psd1 tcl
  java kt kts scala groovy gradle clj cljs cljc edn cs dart vb vbs fs fsx fsi
  hs lhs erl hrl ex exs elm ml mli scm rkt lisp cl jl oz sas apl wl nb
  sql php proto cmake f f90 f95 pas cr gd sol tf hcl tfvars nix hx pp st
  pug jade j2 jinja jinja2 v sv vhd vhdl feature diff patch
  cob cbl ls forth fth 4th eif dylan nsi nsh tex latex sty ttl sparql rq
  xq xqm xquery webidl q cypher cql http
  graphql gql prisma
`.trim().split(/\s+/)

export const DOC_KINDS: readonly DocKind[] = [
  { id: 'markdown', name: 'Document', phrase: 'a new document', extensions: ['md'], alsoExtensions: others(MARKDOWN_EXTS, 'md'), fileType: { core: 'markdown', type: 'markdown' }, icon: 'document', searchWords: ['markdown', 'notes', 'doc', 'writing'], productSearchWords: [], make: { content: '' }, group: 'write', needsCore: false },
  { id: 'plain', name: 'Text', phrase: 'a new text file', extensions: ['txt'], alsoExtensions: ['log'], fileType: { core: 'text', type: 'plain' }, icon: 'text', searchWords: ['text', 'plain text', 'notes'], productSearchWords: [], make: { content: '' }, group: 'write', needsCore: false },
  { id: 'tables', name: 'Table', phrase: 'a new table', extensions: ['csv'], alsoExtensions: others(CSV_EXTS, 'csv'), fileType: { core: 'text', type: 'tables' }, icon: 'table', searchWords: ['csv', 'table', 'comma separated'], productSearchWords: [], make: { content: '' }, group: 'write', needsCore: false },
  { id: 'web', name: 'Web page', phrase: 'a new web page', extensions: ['html'], alsoExtensions: others(HTML_EXTS, 'html'), fileType: { core: 'text', type: 'web' }, icon: 'web', searchWords: ['html', 'web page', 'website'], productSearchWords: [], make: { content: '' }, group: 'write', needsCore: false },
  { id: 'code', name: 'Code', phrase: 'a new code file', extensions: ['py', 'js'], alsoExtensions: CODE_ENDINGS, fileType: { core: 'text', type: 'code' }, icon: 'code', searchWords: ['code', 'script', 'source', 'python', 'javascript'], productSearchWords: [], make: { content: '' }, group: 'write', extensionNames: { py: 'Python', js: 'JavaScript' }, needsCore: false },
  { id: 'data', name: 'Data', phrase: 'a new data file', extensions: ['json'], alsoExtensions: DATA_ENDINGS, fileType: { core: 'text', type: 'data' }, icon: 'data', searchWords: ['json', 'data', 'config'], productSearchWords: [], make: { content: '' }, under: 'code', needsCore: false },
  { id: 'board', name: 'Board', phrase: 'a new board', extensions: ['k5board'], fileType: { core: 'board', type: 'board' }, icon: 'board', searchWords: ['whiteboard', 'canvas', 'drawing board'], productSearchWords: [], make: { board: true }, group: 'draw', badge: 'Beta', needsCore: true },
  { id: 'dxf', name: 'CAD drawing', phrase: 'a new CAD drawing', extensions: ['dxf'], fileType: { core: 'cad', type: 'dxf' }, icon: 'cad', searchWords: ['cad', 'drawing', 'drafting', 'plan'], productSearchWords: ['autocad'], make: { textTemplate: 'blank.dxf' }, group: 'draw', needsCore: false },
  { id: 'pptx', name: 'Slides', phrase: 'a new slide deck', extensions: ['pptx'], fileType: { core: 'slides', type: 'pptx' }, icon: 'presentation', searchWords: ['slides', 'presentation', 'deck', 'ppt'], productSearchWords: ['powerpoint'], make: { binaryTemplate: 'blank.pptx' }, group: 'present', needsCore: true },
]

/** The extension a new file of `kind` gets. */
export function newExtension(kind: DocKind): string {
  return kind.extensions[0]
}

/** The kinds' product search words, by kind id (search-only, never shown). */
export function productSearchWordsByKind(kinds: readonly DocKind[] = DOC_KINDS): Readonly<Record<string, readonly string[]>> {
  const out: Record<string, readonly string[]> = {}
  for (const k of kinds) if (k.productSearchWords.length > 0) out[k.id] = k.productSearchWords
  return out
}

/** The shipped kinds' product search words, by kind id. SEARCH-ONLY: never
 *  shown on screen. Read from the entries, so a kind carries its own. */
export const PRODUCT_SEARCH_WORDS: Readonly<Record<string, readonly string[]>> = productSearchWordsByKind()

/** Every product name the given kinds carry, once each, in list order: what
 *  a screen built from these kinds must never show. */
export function productNamesOf(kinds: readonly DocKind[] = DOC_KINDS): string[] {
  return [...new Set(kinds.flatMap((k) => k.productSearchWords))]
}

/** Case, spaces, dots and hyphens don't count: "Auto CAD" = "autocad". */
export function normalizeKindWords(text: string): string {
  return text.toLowerCase().replace(/[\s.\-_]+/g, '')
}

/** The kinds that `query` finds by name, extension, search words or product
 *  words. `shown` is the word to show beside the kind: the extension or a
 *  plain search word that matched, never a product word (null then). */
export function findDocKinds(query: string, kinds: readonly DocKind[] = DOC_KINDS): Array<{ kind: DocKind; shown: string | null }> {
  const q = normalizeKindWords(query)
  if (!q) return kinds.map((kind) => ({ kind, shown: null }))
  const out: Array<{ kind: DocKind; shown: string | null }> = []
  for (const kind of kinds) {
    if (normalizeKindWords(kind.name).includes(q)) out.push({ kind, shown: null })
    else {
      const ext = kind.extensions.find((e) => normalizeKindWords(e).includes(q))
      const word = ext ? undefined : kind.searchWords.find((w) => normalizeKindWords(w).includes(q))
      if (ext) out.push({ kind, shown: `.${ext}` })
      else if (word) out.push({ kind, shown: word })
      else if (kind.productSearchWords.some((w) => normalizeKindWords(w).includes(q))) out.push({ kind, shown: `.${newExtension(kind)}` })
    }
  }
  return out
}

/** The kind by its id, if K5 can make one. */
export function docKind(id: string, kinds: readonly DocKind[] = DOC_KINDS): DocKind | undefined {
  return kinds.find((k) => k.id === id)
}

/** The kind a file is, by its name's extension; undefined: none of these. */
export function docKindOfFile(path: string, kinds: readonly DocKind[] = DOC_KINDS): DocKind | undefined {
  const name = path.split(/[\\/]/).pop() ?? ''
  const dot = name.lastIndexOf('.')
  if (dot <= 0) return undefined
  const extension = name.slice(dot + 1).toLowerCase()
  return kinds.find((k) => k.extensions.includes(extension) || k.alsoExtensions?.includes(extension))
}

/** What the + panel says for a kind whose core is off: to someone who may
 *  turn it on (beside a "Turn on in Settings" button), or to anyone else. */
export function coreOffLine(kind: DocKind, canChange: boolean, opts: { elsewhere?: string } = {}): string {
  if (!canChange) return `${kind.name} is off on this server. An owner or admin can turn it on.`
  // `elsewhere`: the server's name, when Settings here opens the window's
  // own server and not this one.
  if (opts.elsewhere) return `${kind.name} is off on ${opts.elsewhere}. To turn it on, switch this window to ${opts.elsewhere} and open Settings.`
  return `${kind.name} is off on this server.`
}

/** What the + panel says for a kind this server has no editor for. */
export function coreMissingLine(kind: DocKind): string {
  return `${kind.name} can’t be made on this server: it has no ${kind.name} editor.`
}

/** Does a new file of `kind` open in multiplayer on this server? With the
 *  file-types feature, the core's switch and the type's own both have to be
 *  on (no core row or no type row: no). A core with no types of its own (an
 *  empty list, Board) follows its own switch. Without the feature, the core's
 *  switch alone decides. While the cores aren't known (loading, failed): no. */
export function opensMultiplayer(kind: DocKind, cores: DocCores | null, typesFeature: boolean): boolean {
  if (!cores) return false
  const core = cores.cores.find((c) => c.id === kind.fileType.core)
  if (!core || !core.on) return false
  if (!typesFeature || core.types?.length === 0) return true
  return core.types?.find((t) => t.id === kind.fileType.type)?.on === true
}
