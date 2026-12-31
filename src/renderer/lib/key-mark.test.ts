import { expect, it } from 'vitest'
import { createHash } from 'node:crypto'
import { keyMark } from './key-mark'

it('the same for one key, another for any other key, name or store, and none without a key', () => {
  const mark = keyMark('message-boxes', 'Ana ', 'key-1')
  expect(mark).toMatch(/^[0-9a-f]{32}$/)
  expect(keyMark('message-boxes', 'ana', 'key-1')).toBe(mark)
  const others = [keyMark('waiting-posts', 'ana', 'key-1'), keyMark('message-boxes', 'ana', 'key-2'), keyMark('message-boxes', '', 'key-1'), keyMark('message-boxes', 'an', 'akey-1')]
  expect(new Set([mark, ...others]).size).toBe(5)
  expect(keyMark('message-boxes', 'ana', '')).toBeNull()
})

it('it is SHA-256 of the store, the name and the key, cut to 128 bits', () => {
  const of = JSON.stringify(['k5.waiting-posts.v1', '', 'ké-1'])
  expect(keyMark('waiting-posts', '', 'ké-1')).toBe(createHash('sha256').update(of).digest('hex').slice(0, 32))
})
