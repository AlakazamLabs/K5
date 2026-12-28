// What of an HTML mail (or a ticket's brief) is shown: the elements and
// attributes a mail needs to look right, and nothing else.
//
// The HTML is read once by the browser's own parser, into a document that
// belongs to no window, and a NEW document is built from what is on the lists
// below. Nothing is cut out of the text, so odd nesting has nothing to slip
// through. What isn't listed goes; its text and its listed children stay,
// except for the few elements whose content isn't text to read.
//
// Links don't navigate: the frame shows where a link goes when somebody
// points at it, as the Mail page does. Pictures are shown when they are in the
// mail itself; the others show their description.
//
// The frame's policy and sandbox (frame-csp.ts) stand beside this.

/** Elements that are shown. */
const TAGS = new Set(
  ('html head body a abbr acronym address article aside b bdi bdo big blockquote br caption center cite code col colgroup ' +
    'dd del details dfn dir div dl dt em figcaption figure font footer h1 h2 h3 h4 h5 h6 header hr i img ins kbd label li ' +
    'main mark menu nav nobr ol p pre q s samp section small span strike strong style sub summary sup table tbody td tfoot ' +
    'th thead time tr tt u ul var wbr').split(' '),
)

/** Elements that go with what is in them: it isn't text to read. */
const GONE_WHOLE = new Set(
  'script title template iframe noframes noembed svg math select datalist textarea'.split(' '),
)

/** Attributes any shown element may have. */
const ATTRIBUTES = new Set(
  ('align alt aria-hidden aria-label bgcolor border bordercolor cellpadding cellspacing char charoff class color colspan data-k2-link dir ' +
    'face frame headers height hspace id lang leftmargin marginheight marginwidth noshade nowrap open reversed role rowspan rules ' +
    'scope size span start summary text title topmargin type valign value vspace width').split(' '),
)

const HTML = 'http://www.w3.org/1999/xhtml'
/** A mail nested deeper is shown as its text. Real ones stay far below. */
const DEEPEST = 500
const SCHEME = /^[a-z ]*$/i
/** A picture that is in the mail itself. */
const PICTURE = /^data:image\/(?:png|jpe?g|gif|webp|bmp|avif);base64,[A-Za-z0-9+/=\s]*$/i
const BLANK = 'data:image/gif;base64,R0lGODlhAQABAAAAACH5BAEKAAEALAAAAAABAAEAAAICTAEAOw=='
const LINK = /^(?:https?|mailto):/i
/** As frame-csp.ts reads it: the page keeps its own kind (standards or not). */
const LEADING_DOCTYPE = /^\uFEFF?[\t\n\f\r ]*<!doctype\b[^>]*>/i
/** In a style: whatever can name something outside, or could be spelled to. */
const OUTSIDE = /[\\<]|@import|@namespace|@charset|@font-face|(?:url|src|image|image-set|cross-fade|element|paint)\s*\(/i
const INLINE_URL = /url\(\s*(["']?)data:image\/(?:png|jpe?g|gif|webp);base64,[A-Za-z0-9+/=]*\1\s*\)/gi
/** Before the mail's own styles, so those win. */
const LINK_STYLE = ':where(a[data-k2-link]){color:LinkText;text-decoration:underline;cursor:help}'

const plain = (css: string): boolean => !OUTSIDE.test(css.replace(INLINE_URL, ''))

/** The declarations that name nothing outside, as the browser reads them. */
function declarations(style: CSSStyleDeclaration): string {
  const kept: string[] = []
  for (let i = 0; i < style.length; i++) {
    const name = style[i]
    const value = style.getPropertyValue(name)
    if (value && plain(name) && plain(value)) kept.push(`${name}:${value}${style.getPropertyPriority(name) ? ' !important' : ''}`)
  }
  return kept.join(';')
}

/** Style and media rules, built anew; every other kind of rule goes. */
function rules(list: CSSRuleList): string {
  let out = ''
  for (const rule of Array.from(list)) {
    const r = rule as CSSStyleRule & CSSMediaRule
    if (typeof r.selectorText === 'string' && r.style) {
      if (plain(r.selectorText)) out += `${r.selectorText}{${declarations(r.style)}}\n`
    } else if (r.media && r.cssRules && plain(r.media.mediaText)) {
      out += `@media ${r.media.mediaText}{${rules(r.cssRules)}}\n`
    }
  }
  return out
}

/** A `<style>`'s text. `scratch` belongs to no window: nothing in it loads. */
function sheet(css: string, scratch: Document): string {
  if (plain(css)) return css
  const el = scratch.createElement('style')
  el.textContent = css
  scratch.head.append(el)
  const read = el.sheet ? rules(el.sheet.cssRules) : ''
  el.remove()
  return plain(read) ? read : ''
}

function attributes(from: Element, to: Element): void {
  const tag = to.localName
  for (const { name, value } of Array.from(from.attributes)) {
    if (ATTRIBUTES.has(name)) to.setAttribute(name, value)
    else if (name === 'style') {
      const css = plain(value) ? value : declarations((from as HTMLElement).style)
      if (css) to.setAttribute('style', css)
    } else if (name === 'background' && PICTURE.test(value.trim())) to.setAttribute(name, value.trim())
  }
  if (tag === 'img') {
    const src = (from.getAttribute('src') ?? '').trim()
    if (PICTURE.test(src)) to.setAttribute('src', src)
    // Its room stays; a description is shown instead of it.
    else if (!from.getAttribute('alt')) to.setAttribute('src', BLANK)
  }
  if (tag === 'a') {
    const target = (from.getAttribute('href') ?? '').trim()
    if (LINK.test(target)) {
      to.setAttribute('data-k2-link', target)
      if (!to.getAttribute('title')) to.setAttribute('title', target)
    }
  }
}

/** The listed children of `from`, built in `to`. False: nested too deep. */
function copy(from: Node, to: Element, scratch: Document, depth = 0): boolean {
  if (depth > DEEPEST) return false
  for (const node of Array.from(from.childNodes)) {
    if (node.nodeType === Node.TEXT_NODE) to.append(node.nodeValue ?? '')
    if (node.nodeType !== Node.ELEMENT_NODE) continue
    const el = node as Element
    const tag = el.localName
    if (el.namespaceURI !== HTML || GONE_WHOLE.has(tag)) continue
    if (tag === 'meta' && el.getAttribute('name')?.toLowerCase() === 'color-scheme' && SCHEME.test(el.getAttribute('content') ?? '')) {
      const meta = scratch.createElement('meta')
      meta.setAttribute('name', 'color-scheme')
      meta.setAttribute('content', el.getAttribute('content') ?? '')
      to.append(meta)
    } else if (tag === 'style') {
      const css = sheet(el.textContent ?? '', scratch)
      if (!css) continue
      const style = scratch.createElement('style')
      if (el.hasAttribute('media') && plain(el.getAttribute('media') ?? '')) style.setAttribute('media', el.getAttribute('media') ?? '')
      style.textContent = css
      to.append(style)
    } else if (TAGS.has(tag)) {
      const made = scratch.createElement(tag)
      attributes(el, made)
      if (!copy(el, made, scratch, depth + 1)) return false
      to.append(made)
    } else if (!copy(el, to, scratch, depth + 1)) return false
  }
  return true
}

/** The text to read in `root`, however deep it is nested. */
function words(root: Node): string {
  const walk = root.ownerDocument!.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, (n) => {
    const el = n.nodeType === Node.ELEMENT_NODE ? (n as Element) : null
    return el && (el.namespaceURI !== HTML || GONE_WHOLE.has(el.localName) || el.localName === 'style') ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT
  })
  let out = ''
  while (walk.nextNode()) if (walk.currentNode.nodeType === Node.TEXT_NODE) out += walk.currentNode.nodeValue
  return out
}

const parse = (html: string): Document => new DOMParser().parseFromString(html, 'text/html')

/** Is everything in `doc` on the lists? The same questions as when it is built. */
export function onlyListed(doc: Document): boolean {
  return Array.from(doc.querySelectorAll('*')).every(
    (el) =>
      el.namespaceURI === HTML &&
      (TAGS.has(el.localName) || (el.localName === 'meta' && el.getAttribute('name') === 'color-scheme' && el.attributes.length === 2)) &&
      Array.from(el.attributes).every(
        ({ name, value }) =>
          ATTRIBUTES.has(name) ||
          (name === 'style' && plain(value)) ||
          ((name === 'src' || name === 'background') && PICTURE.test(value)) ||
          (el.localName === 'style' && name === 'media' && plain(value)) ||
          (el.localName === 'meta' && (name === 'name' || (name === 'content' && SCHEME.test(value)))),
      ) &&
      (el.localName !== 'style' || plain(el.textContent ?? '')),
  )
}

/** `html` with what a mail needs, for a frame of the `inert` profile. */
export function mailHtml(html: string): string {
  const read = parse(html)
  const made = document.implementation.createHTMLDocument('')
  made.head.replaceChildren()
  if (read.documentElement) attributes(read.documentElement, made.documentElement)
  let whole = !read.head || copy(read.head, made.head, made)
  if (read.body?.localName === 'body') {
    attributes(read.body, made.body)
    whole = copy(read.body, made.body, made) && whole
  }
  if (made.querySelector('a[data-k2-link]') && read.querySelector('a[href]')) {
    const links = made.createElement('style')
    links.textContent = LINK_STYLE
    made.head.prepend(links)
  }
  const doctype = LEADING_DOCTYPE.exec(html)?.[0] ?? ''
  // The frame reads this once more, and has to find the same: some nestings
  // change once when they are read again.
  let out = whole ? made.documentElement.outerHTML : ''
  for (let i = 0; whole && i < 4; i++) {
    const again = parse(out)
    if (again.documentElement.outerHTML !== out) out = again.documentElement.outerHTML
    else if (onlyListed(again)) return doctype + out
    else break
  }
  const text = made.createElement('pre')
  text.setAttribute('style', 'white-space:pre-wrap;font-family:inherit')
  text.textContent = read.body ? words(read.body) : ''
  made.body.replaceChildren(text)
  made.head.replaceChildren()
  return doctype + made.documentElement.outerHTML
}
