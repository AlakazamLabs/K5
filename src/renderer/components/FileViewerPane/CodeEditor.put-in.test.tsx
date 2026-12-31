// @vitest-environment jsdom
//
// The text a parent hands to the editor is shown, and never told back to the
// parent as typed: by then the parent can hold a newer one. What a person
// types is told.

import { afterEach, expect, it, vi } from 'vitest'
import { act, cleanup, render } from '@testing-library/react'
import { EditorView } from '@codemirror/view'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))

import { primaryScope } from '@/kessel/server-scope'
import { CodeEditor } from './CodeEditor'

afterEach(cleanup)

it('a new text from outside is shown and not told as typed; typing is told', () => {
  const told: string[] = []
  const editor = (code: string): React.JSX.Element => <CodeEditor code={code} filePath="/ws/a.ts" scope={primaryScope()} onSave={() => undefined} onChange={(t) => told.push(t)} />
  const { container, rerender } = render(editor('one'))
  const view = EditorView.findFromDOM(container.querySelector<HTMLElement>('.cm-editor')!)!
  rerender(editor('two'))
  expect(view.state.doc.toString()).toBe('two')
  expect(told).toEqual([])
  act(() => view.dispatch({ changes: { from: 3, insert: '!' } }))
  expect(told).toEqual(['two!'])
})
