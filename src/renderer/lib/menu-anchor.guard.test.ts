// Every file that places the shared right-click menu itself, and how: from a
// button's box (lib/menu-anchor, which knows how each engine reports a box
// under the app zoom) or at the pointer. A file that isn't here fails: use
// `menuBelow` or `menuAbove`, or `showContextMenu` at the pointer, and add it.

import { readFileSync, readdirSync } from 'node:fs'
import { join, relative, sep } from 'node:path'
import { describe, expect, it } from 'vitest'

const RENDERER = join(__dirname, '..')

const PLACES: Record<string, 'button' | 'pointer' | 'own'> = {
  'components/DesktopMode/DesktopDock.tsx': 'button',
  'components/HomeChat/HomeChatMessageRow.tsx': 'button',
  'components/HomeChat/HomeChatNotifyMenu.tsx': 'button',
  'components/Projects/ProjectBar.tsx': 'button',
  'components/PlusMenu/old-plus-list.tsx': 'button',
  'components/PromptStash/composeStash.tsx': 'button',
  'components/SessionView/SessionViewMenu.tsx': 'button',
  'components/Terminal/TerminalComposeBar.tsx': 'button',
  'components/Thread/ThreadMessageMenu.tsx': 'button',
  'components/PaneLayout/PaneTabBar.tsx': 'pointer',
  'components/common/chat-copy.tsx': 'pointer',
  'kessel-term/TerminalPane.tsx': 'pointer',
  'lib/context-menu.ts': 'pointer',
  // Still with arithmetic of their own.
  'components/TabBar/TabBar.tsx': 'own',
}

/** The store's own `show`, called straight or through a local name for its state. */
function places(src: string): boolean {
  if (/useContextMenuStore\s*\.getState\(\)\s*\.show\(/.test(src)) return true
  const name = /const (\w+) = useContextMenuStore\.getState\b/.exec(src)?.[1]
  return name !== undefined && new RegExp(`\\b${name}(\\(\\))?\\.show\\(`).test(src)
}

function sources(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((e) => {
    const p = join(dir, e.name)
    if (e.isDirectory()) return e.name === 'test-utils' ? [] : sources(p)
    return /\.tsx?$/.test(e.name) && !/\.(test|wktest|checks)\.tsx?$/.test(e.name) ? [p] : []
  })
}

describe('menus opened from a button', () => {
  const found = sources(RENDERER)
    .map((p) => ({ file: relative(RENDERER, p).split(sep).join('/'), src: readFileSync(p, 'utf8') }))
    .filter((f) => places(f.src))

  it('guard: every file that places the menu is listed', () => {
    expect(found.length).toBeGreaterThan(5)
    expect(found.map((f) => f.file).filter((f) => !(f in PLACES))).toEqual([])
  })

  it('guard: the ones that open from a button ask lib/menu-anchor where', () => {
    const button = found.filter((f) => PLACES[f.file] === 'button')
    expect(button.filter((f) => !/from '@\/lib\/menu-anchor'/.test(f.src)).map((f) => f.file)).toEqual([])
    expect(button.filter((f) => /\.show\([^)]*(clientToCssPx|\b(r|rect)\.(left|right|top|bottom))/.test(f.src)).map((f) => f.file)).toEqual([])
  })
})
