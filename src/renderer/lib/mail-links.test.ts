// @vitest-environment jsdom
// The links of an HTML mail, as the list below it shows them.
import { describe, expect, it } from 'vitest'
import { mailLinks } from './mail-links'

const one = (html: string) => {
  const l = mailLinks(html)
  expect(l).toHaveLength(1)
  return l[0]
}
const whole = (html: string): string => one(html).address.join('')

describe('mailLinks', () => {
  it('has the text and the whole address, the place it leads to apart', () => {
    expect(one('<a href=" https://user:pw@Shop.example:8443/a/b?c=d#e "> Shop <b>now</b>\n </a>')).toEqual({
      text: 'Shop now', picture: false, url: 'https://user:pw@shop.example:8443/a/b?c=d#e', names: null,
      address: ['https://user:pw@', 'shop.example:8443', '/a/b?c=d#e'],
    })
    expect(one('<a href="https://bank.example@evil.example/">Pay</a>').address[1]).toBe('evil.example')
    expect(one('<a href="mailto:ana@mail.example?subject=Hi">Write</a>').address).toEqual(['mailto:', 'ana@mail.example', '?subject=Hi'])
  })

  it('writes an address in plain letters and shows what a text hides', () => {
    expect(whole('<a href="https://m\u0430il.example/\u202Efdp.exe">x</a>')).toBe('https://xn--mil-6cd.example/%E2%80%AEfdp.exe')
    for (const l of mailLinks('<a href="https://a.example/\u200B">1</a><a href="mailto:a\u202E@b.example">2</a>')) expect(l.address.join('')).toMatch(/^[\x21-\x7e]+$/)
    expect(one('<a href="https://a.example/">ab\u202Ecd\u200B</a>').text).toBe('ab[U+202E]cd[U+200B]')
  })

  it('says so when the text names another place', () => {
    for (const [text, href, names] of [
      ['https://bank.example/login', 'https://evil.example/', 'bank.example'],
      ['www.bank.example', 'https://evil.example/', 'bank.example'],
      ['bank.example', 'https://bank.example.evil.example/', 'bank.example'],
      ['bank.example', 'https://evil.example/bank.example', 'bank.example'],
      ['b\u0430nk.example', 'https://bank.example/', 'xn--bnk-6cd.example'],
      ['Go to https://bank.example now', 'https://evil.example/', 'bank.example'],
      ['ana@bank.example', 'mailto:eve@evil.example', 'bank.example'],
      ['ana@bank.example', 'mailto:ana@bank.example', null],
      ['ana@bank.example', 'mailto:?subject=Hi', null],
      ['www.bank.example', 'https://click.bank.example/x', null],
      ['bank.example', 'https://www.bank.example/', null],
      ['Shop now', 'https://evil.example/', null],
      ['report.pdf', 'https://files.example/1', null],
      ['v2.0', 'https://files.example/1', null],
    ] as const)
      expect(one(`<a href="${href}">${text}</a>`).names?.said ?? null, `${text} -> ${href}`).toBe(names)
  })

  it('a mail address: everybody it writes to counts, and the hint names the one', () => {
    for (const [href, leads] of [
      ['mailto:eve@evil.example,ana@bank.example', 'eve@evil.example'],
      ['mailto:ana@bank.example,eve@evil.example', 'eve@evil.example'],
      ['mailto:?to=eve@evil.example', 'eve@evil.example'],
      ['mailto:ana@bank.example?subject=Hi&Bcc=eve%40evil.example', 'eve@evil.example'],
      ['mailto:ana%40bank.example%2Ceve%40evil.example', 'eve@evil.example'],
      ['mailto:nobody', 'nobody'],
    ])
      expect(one(`<a href="${href}">ana@bank.example</a>`).names, href).toEqual({ said: 'bank.example', leads })
    expect(one('<a href="mailto:ana@bank.example,ben@mail.bank.example">ana@bank.example</a>').names).toBeNull()
  })

  it('opens web and mail addresses only; the others are text', () => {
    for (const href of ['javascript:alert(1)', 'data:text/html,x', 'file:///etc/passwd', 'tel:+15550100', 'k5://open', '/shop', 'shop.example', '//shop.example/', 'https://']) {
      const l = one(`<a href="${href}">x</a>`)
      expect([l.url, l.address], href).toEqual([null, ['', '', href]])
    }
    expect(mailLinks('<a href="#top">up</a><a href="">x</a><a name="top">x</a><svg><a href="https://a.example/">x</a></svg>')).toEqual([])
  })

  it('names each address once, by its words, and by the text to be careful with', () => {
    const l = mailLinks('<a href="https://a.example/"><img alt="Logo"></a><a href="https://a.example">Home</a><a href="https://A.example/">Again</a><a href="https://b.example/">B</a><a href="https://b.example/">www.bank.example</a>')
    expect(l.map((x) => [x.text, x.picture, x.names])).toEqual([['Home', false, null], ['www.bank.example', false, { said: 'bank.example', leads: 'b.example' }]])
  })

  it('a picture is named by its description', () => {
    expect(one('<a href="https://a.example/"><img alt="Spring sale" src="x"></a>')).toMatchObject({ text: 'Spring sale', picture: true })
    expect(one('<a href="https://a.example/"><img src="x"></a>')).toMatchObject({ text: '', picture: true })
    expect(one('<map><area href="https://a.example/" alt="North"></map>')).toMatchObject({ text: 'North', picture: true })
  })
})
