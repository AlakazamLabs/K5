// An HTML mail looks like itself in a real browser: jsdom lays nothing out and
// reads no style sheet outside a window. The same newsletter twice, as it came
// and as K2 shows it: every shown element has the same place, size and colours.
//
//   bun run test:chromium -- mail-html
//
// CHROMIUM_PATH runs it in another build of Chrome.

import { resolve } from 'node:path'
import { build } from 'esbuild'
import { chromium, type Browser, type Page } from 'playwright'
import { afterAll, beforeAll, expect, it } from 'vitest'

const renderer = resolve(__dirname, '..')
const PNG = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=='

export const NEWSLETTER = `<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.0 Transitional//EN" "http://www.w3.org/TR/xhtml1/DTD/xhtml1-transitional.dtd">
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:o="urn:schemas-microsoft-com:office:office" lang="en"><head>
<meta http-equiv="Content-Type" content="text/html; charset=utf-8" /><meta name="viewport" content="width=device-width" /><title>Spring news</title>
<!--[if mso]><xml><o:OfficeDocumentSettings><o:AllowPNG/></o:OfficeDocumentSettings></xml><![endif]-->
<style type="text/css"><!--
#outlook a{padding:0} body{width:100%!important;margin:0;-webkit-text-size-adjust:100%} table td{border-collapse:collapse;mso-table-lspace:0pt}
.h1,.h2{font-family:Georgia,serif;color:#114488;line-height:120%} .btn{background-color:#e4572e;border-radius:4px;color:#ffffff!important;display:inline-block;padding:12px 24px;text-decoration:none!important}
td.hero{background:#f4f1ea url(https://mail.example/hero.png) no-repeat} td.dots{background-image:url(${PNG})}
@media only screen and (max-width:480px){table[class=full]{width:100%!important} .hide{display:none!important} .h1{color:#aa0000!important}}
--></style></head>
<body bgcolor="#eeeeee" style="margin:0;padding:0" leftmargin="0" topmargin="0" marginwidth="0" marginheight="0">
<div style="display:none;max-height:0;overflow:hidden;mso-hide:all">What is new this spring</div>
<table width="100%" border="0" cellpadding="0" cellspacing="0" bgcolor="#eeeeee"><tr><td align="center" valign="top" style="padding:20px 0">
<!--[if (gte mso 9)|(IE)]><table width="600"><tr><td><![endif]-->
<table class="full" width="600" border="0" cellpadding="0" cellspacing="0" style="background:#ffffff;border:1px solid #dddddd">
<tr><td class="hero" height="90" align="center"><img src="https://mail.example/logo.png" width="120" height="40" alt="Acme" border="0" style="display:block" /></td></tr>
<tr><td style="padding:24px 30px;font:16px/24px Arial,Helvetica,sans-serif;color:#333333"><h1 class="h1" style="margin:0 0 12px;font-size:28px">Spring news</h1>
<p style="margin:0 0 16px">Hello <b>Ana</b>, here is what is <i>new</i>.<o:p></o:p></p>
<table width="100%" cellpadding="6" cellspacing="0" border="1" bordercolor="#cccccc"><thead><tr><th align="left" scope="col">Item</th><th align="right" width="90">Price</th></tr></thead>
<tbody><tr><td>Tea <font color="#888888" size="2">(green)</font></td><td align="right" nowrap="nowrap">4.50</td></tr><tr bgcolor="#f7f7f7"><td colspan="2" class="dots">Free <small>delivery</small></td></tr></tbody></table>
<ul style="margin:16px 0;padding-left:20px"><li>One</li><li>Two</li></ul>
<img src="https://mail.example/spacer.gif" width="540" height="10" style="display:block" />
<center><a class="btn" href="https://mail.example/shop" target="_blank">Shop now</a></center></td></tr>
<tr><td align="center" style="padding:16px;font-size:12px;color:#999999">Acme &middot; <a href="https://mail.example/off" style="color:#999999">Unsubscribe</a></td></tr></table>
<!--[if (gte mso 9)|(IE)]></td></tr></table><![endif]--></td></tr></table></body></html>`

let browser: Browser
let page: Page

beforeAll(async () => {
  const out = await build({ stdin: { contents: `import { mailHtml } from './mail-html'; window.mailHtml = mailHtml`, loader: 'ts', resolveDir: __dirname }, bundle: true, write: false, format: 'iife', alias: { '@': renderer }, logLevel: 'silent' })
  const exe = process.env.CHROMIUM_PATH
  browser = await chromium.launch({ chromiumSandbox: true, ...(exe ? { executablePath: exe } : { channel: 'chromium' }) })
  page = await browser.newPage({ viewport: { width: 700, height: 900 } })
  // Nothing outside this computer is asked: remote pictures stay away, as in K2.
  await page.route('**/*', (r) => (r.request().url().startsWith('http') ? r.abort() : r.continue()))
  await page.evaluate(out.outputFiles[0].text)
}, 120_000)
afterAll(async () => browser?.close())

/** Place, size, font and colours of each shown element, as a frame draws them. */
async function drawn(html: string, asK2: boolean, width = 700): Promise<string[]> {
  return page.evaluate(
    async ({ html, asK2, width }) => {
      const f = document.createElement('iframe')
      f.style.cssText = `position:absolute;left:0;top:0;width:${width}px;height:900px;border:0`
      f.srcdoc = asK2 ? (window as unknown as { mailHtml: (h: string) => string }).mailHtml(html) : html
      const ready = new Promise((ok) => (f.onload = ok))
      document.body.append(f)
      await ready
      const d = f.contentDocument!
      const rows = Array.from(d.body.querySelectorAll('table,td,th,h1,p,b,i,font,small,ul,li,center,a')).map((el) => {
        const r = el.getBoundingClientRect()
        const s = d.defaultView!.getComputedStyle(el)
        return [el.localName, r.x, r.y, r.width, r.height, s.color, s.backgroundColor, s.fontSize, s.fontFamily, s.fontWeight, s.textDecorationLine, s.display, el.textContent!.trim().slice(0, 12)].join('|')
      })
      rows.push(d.compatMode, getComputedStyle(d.querySelector('.dots')!).backgroundImage.slice(0, 20))
      f.remove()
      return rows
    },
    { html, asK2, width },
  )
}

it('a newsletter has every element at the same place, size and colours', async () => {
  for (const width of [700, 400]) {
    const came = await drawn(NEWSLETTER, false, width)
    expect(came.length).toBeGreaterThan(20)
    expect(await drawn(NEWSLETTER, true, width)).toEqual(came)
  }
})

it('a style sheet that names something outside keeps its other rules', async () => {
  const css = await page.evaluate((h) => new DOMParser().parseFromString((window as unknown as { mailHtml: (h: string) => string }).mailHtml(h), 'text/html').querySelectorAll('style')[1].textContent, NEWSLETTER)
  expect(css).toContain('.btn')
  expect(css).toContain('@media')
  expect(css).toContain('data:image/png')
  expect(css).not.toContain('mail.example')
})
