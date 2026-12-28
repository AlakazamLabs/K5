// The links of an HTML mail, for the list K2 shows below it: the mail's own
// frame opens nothing (mail-html.ts). Each address once, as it really is, and
// a word where a link's text names another place than it leads to.

import { externalLinkUrl } from './open-external-link'
import { asPlainText } from './plain-text'

export interface MailLink {
  /** What the mail says there; '' for a picture without a description. */
  text: string
  picture: boolean
  /** What opens, normalized (its letters are plain ASCII, a name in other
   *  letters in its `xn--` form); null: not a kind K2 opens. */
  url: string | null
  /** The address in three parts, the middle one the place it leads to. */
  address: [before: string, place: string, after: string]
  /** The place the text names and the one the link leads to, when they differ. */
  names: { said: string; leads: string } | null
}

/** More than these aren't listed: no mail for people has as many. */
export const MOST_LINKS = 500
const LONGEST_TEXT = 160

const HTML = 'http://www.w3.org/1999/xhtml'
const FILE = /\.(?:pdf|docx?|xlsx?|pptx?|zip|png|jpe?g|gif|svg|txt|csv|html?|js|ts|md|ics)$/i

const short = (s: string): string => (s.length > LONGEST_TEXT ? `${s.slice(0, LONGEST_TEXT)}…` : s)
const bare = (host: string): string => host.toLowerCase().replace(/^www\./, '').replace(/\.$/, '')

function hostOf(address: string): string {
  try {
    return bare(new URL(address).hostname)
  } catch {
    return ''
  }
}

/** The host a text names when it reads as an address, else ''. */
function named(text: string): string {
  const full = /(?:https?:\/\/|www\.)[^\s<>"'()]+/i.exec(text)?.[0]
  if (full) return hostOf(/^https?:/i.test(full) ? full : `http://${full}`)
  const mail = /[^\s@<>"'()]+@([^\s@<>"'(),;]+\.[^\s@<>"'(),;.]{2,})/.exec(text)?.[1]
  if (mail) return hostOf(`http://${mail}`)
  // A name alone ("shop.example/sale"): only when it is the whole text.
  const alone = /^[^\s/@:]+\.[^\s/@:.\d]{2,}(?:[/?#]\S*)?$/u.test(text) && !FILE.test(text) ? hostOf(`http://${text}`) : ''
  return alone
}

function parts(url: string): MailLink['address'] {
  const u = new URL(url)
  if (u.protocol === 'mailto:') {
    const to = url.slice('mailto:'.length).split('?')[0]
    return ['mailto:', to, url.slice('mailto:'.length + to.length)]
  }
  const user = u.username || u.password ? `${u.username}${u.password ? `:${u.password}` : ''}@` : ''
  const before = `${u.protocol}//${user}`
  return [before, u.host, url.slice(before.length + u.host.length)]
}

/** Everybody a mail address writes to, the ones in `?to=`, `cc` and `bcc` too. */
function recipients(url: string): string[] {
  const [to, query] = url.slice('mailto:'.length).split(/\?(.*)/s)
  const more = [...new URLSearchParams(query ?? '')].filter(([k]) => /^(?:to|cc|bcc)$/i.test(k)).map(([, v]) => v)
  let first = to
  try {
    first = decodeURIComponent(to)
  } catch {
    // As it is written.
  }
  return [first, ...more].flatMap((s) => s.split(/[,;]/)).map((s) => s.trim()).filter(Boolean)
}

/** Every place a link leads to: what is shown, and its host ('' unknown). */
function places(url: string): { shown: string; host: string }[] {
  if (!url.startsWith('mailto:')) return [{ shown: new URL(url).host, host: hostOf(url) }]
  return recipients(url).map((r) => {
    const domain = r.slice(r.lastIndexOf('@') + 1).replace(/>$/, '')
    return { shown: short(asPlainText(r)), host: r.includes('@') ? hostOf(`http://${domain}`) : '' }
  })
}

const same = (a: string, b: string): boolean => a === b || a.endsWith(`.${b}`) || b.endsWith(`.${a}`)

export function mailLinks(html: string): MailLink[] {
  const read = new DOMParser().parseFromString(html, 'text/html')
  const found = new Map<string, MailLink>()
  for (const a of Array.from(read.querySelectorAll('a[href], area[href]'))) {
    const href = (a.getAttribute('href') ?? '').trim()
    if (a.namespaceURI !== HTML || !href || href.startsWith('#')) continue
    const url = externalLinkUrl(href)
    const said = asPlainText((a.textContent ?? '').replace(/\s+/g, ' ').trim())
    const alt = [a, ...Array.from(a.querySelectorAll('img'))].map((i) => i.getAttribute('alt') ?? '').join(' ')
    const about = said || asPlainText(alt.replace(/\s+/g, ' ').trim())
    const other = url && said ? named(said) : ''
    const elsewhere = url && other ? places(url).find((p) => !same(other, p.host)) : undefined
    const link: MailLink = {
      text: short(about),
      picture: !said && (a.localName === 'area' || a.querySelector('img') !== null),
      url,
      address: url ? parts(url) : ['', '', short(asPlainText(href))],
      names: elsewhere ? { said: other, leads: elsewhere.shown } : null,
    }
    const key = url ?? href
    const had = found.get(key)
    // One address, several texts: the one to be careful with, else the first in words.
    if (!had) found.set(key, link)
    else if ((!had.names && link.names) || (!had.names && (had.picture || !had.text) && link.text && !link.picture)) found.set(key, link)
  }
  return Array.from(found.values())
}
