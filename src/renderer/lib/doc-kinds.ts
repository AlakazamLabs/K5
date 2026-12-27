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

/** The glyph a kind is drawn with. */
export type DocKindIcon = 'document' | 'text' | 'code' | 'table' | 'board' | 'cad' | 'slides'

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
}


export const DOC_KINDS: readonly DocKind[] = [
  { id: 'plain', name: 'Text', phrase: 'a new text file', extensions: ['txt'], fileType: { core: 'text', type: 'plain' }, icon: 'text', searchWords: ['text', 'plain text', 'notes'], productSearchWords: [], make: { content: '' } },
  { id: 'tables', name: 'Table', phrase: 'a new table', extensions: ['csv'], fileType: { core: 'text', type: 'tables' }, icon: 'table', searchWords: ['csv', 'table', 'comma separated', 'data'], productSearchWords: [], make: { content: '' } },
  { id: 'web', name: 'Web page', phrase: 'a new web page', extensions: ['html'], fileType: { core: 'text', type: 'web' }, icon: 'code', searchWords: ['html', 'web page', 'website'], productSearchWords: [], make: { content: '' } },
  { id: 'code', name: 'Code', phrase: 'a new code file', extensions: ['py', 'js'], fileType: { core: 'text', type: 'code' }, icon: 'code', searchWords: ['code', 'script', 'source', 'python', 'javascript'], productSearchWords: [], make: { content: '' } },
  { id: 'data', name: 'Data', phrase: 'a new data file', extensions: ['json'], fileType: { core: 'text', type: 'data' }, icon: 'code', searchWords: ['json', 'data', 'config'], productSearchWords: [], make: { content: '' } },
  { id: 'markdown', name: 'Document', phrase: 'a new document', extensions: ['md'], fileType: { core: 'markdown', type: 'markdown' }, icon: 'document', searchWords: ['markdown', 'notes', 'doc', 'writing'], productSearchWords: [], make: { content: '' } },
  { id: 'board', name: 'Board', phrase: 'a new board', extensions: ['k5board'], fileType: { core: 'board', type: 'board' }, icon: 'board', searchWords: ['whiteboard', 'canvas', 'drawing board'], productSearchWords: [], make: { board: true } },
  { id: 'dxf', name: 'CAD drawing', phrase: 'a new CAD drawing', extensions: ['dxf'], fileType: { core: 'cad', type: 'dxf' }, icon: 'cad', searchWords: ['cad', 'drawing', 'drafting', 'plan'], productSearchWords: ['autocad'], make: { textTemplate: 'blank.dxf' } },
  { id: 'pptx', name: 'Slides', phrase: 'a new slide deck', extensions: ['pptx'], fileType: { core: 'slides', type: 'pptx' }, icon: 'slides', searchWords: ['slides', 'presentation', 'deck', 'ppt'], productSearchWords: ['powerpoint'], make: { binaryTemplate: 'blank.pptx' } },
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
