// @vitest-environment jsdom
import { readdirSync, readFileSync } from 'node:fs'
import { join, relative, resolve } from 'node:path'
import { cleanup, render } from '@testing-library/react'
import { afterEach, describe, expect, it } from 'vitest'
import { SharedStyle } from './SharedStyle'

const sheets = (): HTMLStyleElement[] => [...document.querySelectorAll<HTMLStyleElement>('style[data-test-styles]')]
afterEach(() => {
  cleanup()
  document.body.innerHTML = ''
})

describe('SharedStyle', () => {
  it('one sheet for any number of components, and it stays when they go', () => {
    const view = render(<><SharedStyle attr="data-test-styles" css=".a{color:red}" /><SharedStyle attr="data-test-styles" css=".a{color:red}" /></>)
    const [sheet, ...more] = sheets()
    expect(more).toEqual([])
    expect(sheet.textContent).toBe('.a{color:red}')
    view.unmount()
    render(<SharedStyle attr="data-test-styles" css=".a{color:red}" />)
    expect(sheets()).toEqual([sheet])
  })

  it('it is there before anything in the same draw measures', () => {
    let seen = 0
    render(<><SharedStyle attr="data-test-styles" css=".a{}" /><i ref={() => { seen = sheets().length }} /></>)
    expect(seen).toBe(1)
  })
})

// Each `<style>` drawn inside a component has the whole window's styles worked out again as it comes and goes. In what
// an agent's page draws, that is a part of every switch.
describe('what an agent page draws has no <style> of its own', () => {
  const root = resolve(__dirname, '..')
  const dirs = ['AgentPane', 'SessionView', 'SessionsPane', 'Thread', 'Terminal', 'TabBar', 'PaneLayout', 'PromptStash', 'Sidebar', 'FileTree', 'AgentPanel', 'Layout', 'ui', 'common', 'Toast']
  const files = (dir: string): string[] => readdirSync(dir, { withFileTypes: true }).flatMap((e) => e.isDirectory() ? files(join(dir, e.name)) : /\.tsx$/.test(e.name) && !/\.test\./.test(e.name) ? [join(dir, e.name)] : [])
  it('uses SharedStyle', () => {
    const found = dirs.flatMap((d) => files(join(root, d))).filter((f) => /<style[\s>]/.test(readFileSync(f, 'utf8').replace(/\/\/.*|\/\*[\s\S]*?\*\//g, '')))
    expect(found.map((f) => relative(root, f))).toEqual([])
  })
})
