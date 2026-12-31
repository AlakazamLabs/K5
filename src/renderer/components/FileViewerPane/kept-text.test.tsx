// @vitest-environment jsdom
// The bar that offers a kept text, by itself: another file in its place, and a
// store that takes nothing more.
import 'fake-indexeddb/auto'
import { IDBFactory } from 'fake-indexeddb'
import React, { useLayoutEffect, useState } from 'react'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'

/** Bringing a dropped text back waits for this. */
const slow = vi.hoisted(() => ({ back: Promise.resolve() as Promise<void> }))
vi.mock('@/lib/editor/save-model/drafts', async (orig) => {
  const real = await orig<typeof import('@/lib/editor/save-model/drafts')>()
  return { ...real, bringBack: async (d: Parameters<typeof real.bringBack>[0]) => (await slow.back, real.bringBack(d)) }
})

import { OWN_DRAFTS, putDraft, resetDraftsForTests, type DraftHome } from '@/lib/editor/save-model/drafts'
import { useKeptText } from './kept-text'

const A = '/ws/a.md'
const B = '/ws/b.md'
const BAR = 'file-viewer-save-notice'
const settle = (ms = 40): Promise<void> => act(async () => void (await new Promise((r) => setTimeout(r, ms))))
let text: string | null = null
/** Was there a bar, in every drawing that reached the screen? */
let drawn: boolean[] = []
function View({ path, home = OWN_DRAFTS }: { path: string; home?: DraftHome }): React.JSX.Element {
  const [held, setHeld] = useState<string | null>(null)
  text = held
  const bar = useKeptText({ home, path, content: 'disk', absent: false, held, on: true, setText: setHeld })
  useLayoutEffect(() => void drawn.push(Boolean(bar)))
  return <>{bar}</>
}
/** Under what the texts are stored on this computer. */
const keys = (): Promise<IDBValidKey[]> =>
  new Promise((done, fail) => {
    const db = indexedDB.open('k2.editor-drafts')
    db.onerror = () => fail(db.error)
    db.onsuccess = () => {
      const all = db.result.transaction('drafts').objectStore('drafts').getAllKeys()
      all.onsuccess = () => (db.result.close(), done(all.result))
    }
  })
const press = (label: string): void => void fireEvent.click(screen.getByRole('button', { name: label }))
const says = (words: string): Promise<void> => waitFor(() => expect(screen.getByTestId(BAR).textContent).toContain(words))

beforeEach(async () => {
  globalThis.indexedDB = new IDBFactory()
  resetDraftsForTests()
  text = null
  slow.back = Promise.resolve()
  await putDraft(OWN_DRAFTS, A, 'mine', 'disk')
})
afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
})

it('Undo, and another file is shown before it is done: nothing is offered there', async () => {
  const view = render(<View path={A} />)
  await says('You have text here that was never saved.')
  press('Drop it')
  await says('Dropped.')
  await settle()
  let go = (): void => {}
  slow.back = new Promise((r) => (go = r))
  press('Undo')
  view.rerender(<View path={B} />)
  // The other file has looked for its own texts already.
  await settle()
  go()
  await settle()
  expect(screen.queryByTestId(BAR)).toBeNull()
  // It is back where it was.
  view.rerender(<View path={A} />)
  await says('You have text here that was never saved.')
})

it('shown, and the store takes nothing more: it isn’t offered beside itself', async () => {
  render(<View path={A} />)
  await says('You have text here that was never saved.')
  vi.spyOn(IDBObjectStore.prototype, 'put').mockImplementation(function (this: IDBObjectStore) {
    const r = this.getAll()
    this.transaction.abort()
    return r as never
  })
  press('Show it')
  await waitFor(() => expect(text).toBe('mine'))
  await settle()
  expect(screen.queryByTestId(BAR)).toBeNull()
})

it('may still be open in another window: shown once, not offered again beside itself', async () => {
  vi.stubGlobal('navigator', Object.create(navigator, { locks: { value: undefined } }))
  cleanup()
  // Another page wrote it.
  resetDraftsForTests()
  render(<View path={A} />)
  await says('It may still be open in another window.')
  press('Show it')
  await waitFor(() => expect(text).toBe('mine'))
  await settle()
  expect(screen.queryByTestId(BAR)).toBeNull()
  vi.unstubAllGlobals()
})

it('may still be open in another window, dropped and Undo: it still says so, and showing it leaves the other window its text', async () => {
  vi.stubGlobal('navigator', Object.create(navigator, { locks: { value: undefined } }))
  cleanup()
  // Another page wrote it.
  resetDraftsForTests()
  render(<View path={A} />)
  await says('It may still be open in another window.')
  press('Drop it')
  await says('Dropped.')
  await settle()
  press('Undo')
  await says('It may still be open in another window.')
  await settle()
  const stored = await keys()
  expect(stored).toHaveLength(1)
  press('Show it')
  await waitFor(() => expect(text).toBe('mine'))
  await settle()
  expect(await keys()).toContain(stored[0])
  vi.unstubAllGlobals()
})
