// @vitest-environment jsdom
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'
import { compile } from 'tailwindcss'
import { rewriteSlowSelectors, slowSelectorLeft } from './webkit-css-vite-plugin'

async function tailwind(...classes: string[]): Promise<string> {
  const root = resolve(__dirname, '../../../node_modules/tailwindcss')
  const { build } = await compile('@import "tailwindcss/utilities";\n@theme { --spacing: 0.25rem; }', {
    loadStylesheet: async (id, base) => ({ path: id, base, content: readFileSync(resolve(root, `${id.replace('tailwindcss/', '')}.css`), 'utf8') }),
  })
  return build(classes)
}

describe('selectors WebKit checks against the whole window', () => {
  it('what this Tailwind writes for spacing, dividers and groups is put the other way', async () => {
    const css = await tailwind('space-y-2', 'space-y-0.5', '-space-x-1.5', 'divide-y', 'divide-[var(--color-border)]', 'group-focus-within:inline', 'group-hover/row:visible', 'group-focus-visible:opacity-100')
    // The shapes are still Tailwind's: a release that writes them another way has to be looked at again.
    expect(slowSelectorLeft(css)).not.toBeNull()
    const out = rewriteSlowSelectors(css)
    expect(slowSelectorLeft(out)).toBeNull()
    expect(out.match(/:nth-last-child\(n \+ 2 of /g)).toHaveLength(5)
    expect(out.match(/:not\(\._\)/g)).toHaveLength(3)
    // Nested as Tailwind hands it to the dev server; flat in a build, where `&` is the class.
    expect(out).toContain(':where(:nth-last-child(n + 2 of & > *))')
    expect(rewriteSlowSelectors(':where(.space-y-0\\.5 > :not(:last-child)) {}')).toBe(':where(:nth-last-child(n + 2 of .space-y-0\\.5 > *)) {}')
    expect(out).toContain(':is(:where(.group\\/row:hover) *):not(._)')
  })

  it('a rule of ours in one of the shapes is found', () => {
    expect(slowSelectorLeft('.list > :not(:last-child) { margin: 0 }')).not.toBeNull()
    expect(slowSelectorLeft('.list > li:last-child { margin: 0 }')).toBeNull()
  })

  it('the group form matches the same elements', () => {
    document.body.innerHTML = '<div class="group"><input id="in"><i class="x" id="a"></i></div><div class="group"><i class="x" id="b"></i></div><i class="x" id="c"></i>'
    document.getElementById('in')!.focus()
    const was = '.x:is(:where(.group):focus-within *)'
    const now = rewriteSlowSelectors(was)
    expect(now).not.toBe(was)
    const ids = (sel: string): string[] => [...document.querySelectorAll(sel)].map((e) => e.id)
    expect(ids(was)).toEqual(['a'])
    expect(ids(now)).toEqual(['a'])
  })
})
