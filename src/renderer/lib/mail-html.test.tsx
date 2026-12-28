// @vitest-environment jsdom
// An HTML mail is shown with what a mail needs: every element and attribute
// of the page the frame gets is on a list, whatever the mail holds.
import DOMPurify from 'dompurify'
import { describe, expect, it } from 'vitest'
import { render } from '@testing-library/react'
import { HtmlFrame } from '@/components/HtmlFrame/HtmlFrame'
import { mailHtml, onlyListed as shownOnly } from './mail-html'

const SHOWN =
  ('a abbr acronym address article aside b bdi bdo big blockquote body br caption center cite code col colgroup dd del ' +
    'details dfn dir div dl dt em figcaption figure font footer h1 h2 h3 h4 h5 h6 head header hr html i img ins kbd label ' +
    'li main mark menu nav nobr ol p pre q s samp section small span strike strong style sub summary sup table tbody td ' +
    'tfoot th thead time tr tt u ul var wbr').split(' ')
const OTHERS =
  ('applet area audio base basefont bgsound button canvas data datalist dialog embed fencedframe fieldset foreignObject form ' +
    'frame frameset hgroup iframe image input isindex keygen legend link listing map marquee math meta meter noembed ' +
    'noframes noscript object optgroup option output param picture plaintext portal progress rp rt ruby script search ' +
    'select slot source svg template textarea title track use video xmp x-own o:p').split(' ')
const ATTRIBUTES =
  ('align alt aria-hidden aria-label background bgcolor border bordercolor cellpadding cellspacing char charoff class color ' +
    'colspan content data-k2-link dir face frame headers height hspace id lang leftmargin marginheight marginwidth media name noshade ' +
    'nowrap open reversed role rowspan rules scope size span src start style summary text title topmargin type valign value ' +
    'vspace width').split(' ')
/** Everything after one of these is its text, or is dropped with it. */
const SWALLOWS = new Set(['plaintext', 'frameset', 'html', 'head', 'body', 'template', 'select', 'svg', 'math', 'title', 'textarea'])
const GIF = 'data:image/gif;base64,R0lGODlhAQABAAAAACwAAAAAAQABAAA='
const AT = 'https://mail.example/1'

const page = (html: string): Document => new DOMParser().parseFromString(html, 'text/html')
const every = (d: Document): Element[] => Array.from(d.querySelectorAll('*'))

/** What the frame of a mail gets, without the two metas K2 puts first. */
function framed(html: string): Document {
  const { container, unmount } = render(<HtmlFrame title="Mail" html={html} profile="inert" />)
  const d = page(container.querySelector('iframe')!.getAttribute('srcdoc')!)
  unmount()
  const metas = Array.from(d.querySelectorAll('meta')).slice(0, 2)
  expect(metas.map((m) => m.getAttribute('http-equiv'))).toEqual(['x-dns-prefetch-control', 'Content-Security-Policy'])
  metas.forEach((m) => m.remove())
  return d
}

function onlyListed(d: Document, about: string): void {
  for (const el of every(d)) {
    expect(el.namespaceURI, about).toBe('http://www.w3.org/1999/xhtml')
    if (el.localName === 'meta') expect(el.getAttribute('name'), about).toBe('color-scheme')
    else expect(SHOWN, about).toContain(el.localName)
    for (const { name, value } of Array.from(el.attributes)) {
      expect(ATTRIBUTES, `${about}: ${el.localName}`).toContain(name)
      if (name === 'src' || name === 'background') expect(value, about).toMatch(/^data:image\//)
      if (name === 'content') expect(el.localName, about).toBe('meta')
    }
  }
}

describe('an HTML mail is shown with what a mail needs', () => {
  const own = (tag: string): string =>
    `<${tag} href="${AT}" src="${AT}" data="${AT}" srcset="${AT} 2x" action="${AT}" ping="${AT}" background="${AT}" name=n rel=r http-equiv=h content="${AT}" onclick="1" target=t>in</${tag}>`

  it('holds listed elements only', () => {
    for (const tag of [...SHOWN, ...OTHERS]) {
      onlyListed(page(mailHtml(own(tag))), tag)
      onlyListed(page(mailHtml(`<html><head>${own(tag)}</head><body>x</body></html>`)), `${tag} in the head`)
    }
    // As the frame gets it, all in one.
    onlyListed(framed([...SHOWN, ...OTHERS].filter((t) => !SWALLOWS.has(t)).map(own).join('')), 'the frame')
  }, 60_000)

  it('holds listed elements only, wherever a mail puts the others', () => {
    const all = [...SHOWN, ...OTHERS].filter((t) => !SWALLOWS.has(t)).map(own).join('')
    const inside = ['svg', 'math', 'svg><foreignObject', 'svg><desc', 'math><mtext', 'math><annotation-xml encoding="text/html"', 'template', 'noscript', 'select', 'select><option', 'textarea', 'title', 'style', 'xmp', 'button', 'form', 'p', 'a href=x', 'iframe', 'object', 'video', 'table', 'table><tr', 'table><tr><td', 'frameset']
    for (const html of [
      ...inside.map((o) => `<${o}>${all}`),
      `<svg><style><!--</style>${all}--></svg>`,
      `<math><mtext><table><mglyph><style><!--</style>${all}`,
      `<noscript><p title="</noscript>${all.replace(/"/g, '&quot;')}">`,
      `<!--><b>${all}</b>-->`,
      `<select><svg><style>${all}`,
      `<form><math><mtext></form><form><mglyph><style></math>${all}`,
    ])
      onlyListed(page(mailHtml(html)), html.slice(0, 60))
  }, 60_000)

  it('reads the same a second time, and a cleaner of its own finds nothing to take out', () => {
    for (const html of [`<div style="color:red">a<p>b<table><tr><td>c</table></div>`, `<svg><style><!--</style><p>x`, `<select><p>x</select><b>y`, `<p><button><p>x</p></button>`, `<pre>\n\nx</pre>`, `<a>x<a>y</a></a>`]) {
      const once = mailHtml(html)
      expect(mailHtml(once)).toBe(once)
      DOMPurify.sanitize(once, { WHOLE_DOCUMENT: true, ADD_ATTR: ['data-k2-link'], ADD_TAGS: ['head'] })
      expect(DOMPurify.removed).toEqual([])
    }
  })

  it('keeps how a mail looks: its kind of page, tables, classes, sizes, colours and styles', () => {
    const doctype = '<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.0 Transitional//EN" "http://www.w3.org/TR/xhtml1/DTD/xhtml1-transitional.dtd">'
    const css = '@media only screen and (max-width:600px){.w{width:100%!important}} td>p{margin:0} a:hover{color:red}'
    const body = `<center><table class="w" width="600" cellpadding="0" cellspacing="0" border="0" align="center" bgcolor="#ffffff" style="border-collapse: collapse; font-family: 'Segoe UI', Arial"><tbody><tr><td colspan="2" valign="top" style="padding:10px 20px"><h1 style="color:#123456">Hi</h1><img alt="Logo" width="40" height="40" src="${GIF}"><ul type="disc"><li>One</li></ul></td></tr></tbody></table></center>`
    const out = mailHtml(`${doctype}<html lang="en"><head><style type="text/css">${css}</style></head><body bgcolor="#eeeeee" style="margin:0">${body}</body></html>`)
    expect(out.startsWith(doctype)).toBe(true)
    expect(out).toContain(`<style>${css}</style>`)
    expect(out).toContain(`<body bgcolor="#eeeeee" style="margin:0">${body}</body>`)
    expect(out).toContain('<html lang="en">')
  })

  it('the text in elements that are not shown stays, unless it is no text to read', () => {
    expect(page(mailHtml('<form><fieldset><button>Press</button> <o:p>here</o:p></fieldset></form><picture><b>and</b></picture>')).body.textContent).toBe('Press here' + 'and')
    expect(page(mailHtml('<script>1</script><title>t</title><textarea>t</textarea><svg><text>t</text></svg><math><mi>t</mi></math>x')).body.textContent).toBe('x')
  })

  it('a mail nested deeper than any real one is shown as its text', () => {
    const nested = (n: number): string => `${'<div>'.repeat(n)}<style>p{}</style>Hello <b>Ana</b>${'</div>'.repeat(n)}`
    const near = page(mailHtml(nested(300)))
    expect([near.querySelectorAll('div').length, near.querySelectorAll('b').length]).toEqual([300, 1])
    const { container } = render(<HtmlFrame title="Mail" html={nested(4000)} profile="inert" />)
    const deep = page(container.querySelector('iframe')!.getAttribute('srcdoc')!)
    expect(deep.querySelectorAll('div, b, style').length).toBe(0)
    expect(deep.querySelector('pre')?.textContent).toBe('Hello Ana')
  }, 60_000)

  it('the look over the finished page asks what was asked when it was built', () => {
    expect(shownOnly(page('<head><meta name="color-scheme" content="light dark"><style media="screen">p{color:red}</style></head><p title=x>x'))).toBe(true)
    for (const html of [`<style media="screen,url(${AT})">p{}</style>`, `<meta name="color-scheme" content="${AT}">`, `<style>p{background:url(${AT})}</style>`, `<img src="${AT}">`, `<p style="background:url(${AT})">x`, '<p onclick=1>x', '<button>x</button>', '<svg></svg>'])
      expect(shownOnly(page(html)), html).toBe(false)
  })

  it('a style names nothing outside the mail, however it is written, and the rest of it stays', () => {
    expect(mailHtml(`<style>p{color:red}</style>x`)).toContain('<style>p{color:red}</style>')
    const d = page(mailHtml(`<style>@import "${AT}";p{color:red;background:url(${AT})}<!-- b{color:blue} --></style><p style="color:green;background:u\\72l(${AT})">x<p style="background-image:url(${GIF})">y`))
    const all = every(d).map((e) => (e.localName === 'style' ? e.textContent : e.getAttribute('style')) ?? '').join('\n')
    expect(all).not.toContain('mail.example')
    // jsdom reads no style sheet outside a window: mail-html.chromium.wktest.ts has that half.
    expect(d.querySelectorAll('p')[0].getAttribute('style')).toMatch(/color:\s*green/)
    expect(d.querySelectorAll('p')[1].getAttribute('style')).toContain(GIF)
  })

  it('a picture is shown when it is in the mail; the others show their description, or keep their room', () => {
    const imgs = page(mailHtml(`<img src="${GIF}"><img src="${AT}" alt="A shoe" width=9><img src="cid:1" width=600 height=2>`)).querySelectorAll('img')
    expect(imgs[0].getAttribute('src')).toBe(GIF)
    expect([imgs[1].getAttribute('src'), imgs[1].alt]).toEqual([null, 'A shoe'])
    expect([imgs[2].getAttribute('src')?.slice(0, 14), imgs[2].getAttribute('width')]).toEqual(['data:image/gif', '600'])
  })

  it('a link says where it goes and goes nowhere; a place in the mail is plain text', () => {
    const d = page(mailHtml(`<a href="${AT}">one</a><a href="${AT}" title="Shop">two</a><a href="#top">three</a><a href="javascript:1">four</a><a href="mailto:a@mail.example">five</a>`))
    const links = Array.from(d.querySelectorAll('a'))
    expect(links.map((a) => a.hasAttribute('href'))).toEqual([false, false, false, false, false])
    expect(links.map((a) => a.getAttribute('data-k2-link'))).toEqual([AT, AT, null, null, 'mailto:a@mail.example'])
    expect(links.map((a) => a.getAttribute('title'))).toEqual([AT, 'Shop', null, null, 'mailto:a@mail.example'])
    expect(d.head.querySelector('style')?.textContent).toContain('data-k2-link')
    // The Mail page and a ticket's brief took their links out already.
    expect(mailHtml(`<a title="${AT}" data-k2-link="${AT}">x</a>`)).not.toContain('<style>')
  })
})
