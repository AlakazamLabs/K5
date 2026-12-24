// The client page's own policy: its frames show only pages of the client's own
// address and what the client puts in them (`HtmlFrame`). One directive, because
// every sealed page inherits the rest: a script or default rule here would leave
// them all empty.
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { expect, it } from 'vitest'

it('the client page limits its frames, and nothing else', () => {
  const html = readFileSync(resolve(__dirname, '../index.html'), 'utf8')
  const metas = [...html.matchAll(/<meta[^>]*content-security-policy[^>]*>/gi)].map((m) => m[0])
  expect(metas).toEqual(['<meta http-equiv="Content-Security-Policy" content="frame-src \'self\'" />'])
  // A policy in the markup counts only for what comes after it.
  expect(html.indexOf(metas[0])).toBeLessThan(html.indexOf('<script'))
})
