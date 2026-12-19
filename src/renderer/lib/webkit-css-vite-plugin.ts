// Two shapes Tailwind writes that make WebKit (the engine of the Mac and Linux apps) look at every element in the
// window when one changes, put another way as the CSS is built. They match the same elements with the same weight.
// The cost grew with every chat kept ready in the background, and was most of the time a switch between agents took.
//
// 1. `space-y-*`, `space-x-*`, `divide-*`:
//      :where(.space-y-2 > :not(:last-child))          as written
//      :where(:nth-last-child(n + 2 of .space-y-2 > *))  as built
//    WebKit reads a selector from its right end, so it asked `:last-child` of every element before it looked for the
//    class, and took every parent in the window for one whose look depends on which child is last. A child added or
//    removed anywhere then had the styles of everything in the children before it worked out again: a second column
//    coming or going beside the chats cost about 110 ms, now 2.
//
// 2. `group-focus-within:*`, `group-hover:*` and the like:
//      .x:is(:where(.group):focus-within *)            as written
//      .x:is(:where(.group:focus-within) *):not(._)    as built
//    WebKit files what a state change can reach under the class beside the state. Inside its own `:where()` the class
//    is not beside it, so a cursor moving from one box to another looked through everything under each element around
//    both: about 10 ms, now none. (`:not(._)` is the weight of the class the first form had; nothing is called `_`.)
import type { Plugin } from 'vite'

const LAST_CHILD = /:where\(((?:[^\s(){}>\\]|\\.|\([^(){}]*\))+)\s*>\s*:not\(:last-child\)\)/g
const GROUP = /:is\(:where\((\.(?:group|peer)(?:\\\/[\w-]+)?)\)((?::[\w-]+(?:\([^(){}]*\))?|\[[^\]{}]*\])+) \*\)/g

/** What is left when Tailwind writes one of them another way, or a rule of ours does the same. */
const LEFT = [/>\s*:not\(:last-child\)\s*\)?\s*[{,]/, /:where\(\.(?:group|peer)[^(){}]*\)(?::|\[)[^{},]*\*\)/]

export function rewriteSlowSelectors(css: string): string {
  return css
    .replace(LAST_CHILD, (_, parent: string) => `:where(:nth-last-child(n + 2 of ${parent} > *))`)
    .replace(GROUP, (_, group: string, state: string) => `:is(:where(${group}${state}) *):not(._)`)
}

/** The first slow selector left in built CSS, or null. */
export function slowSelectorLeft(css: string): string | null {
  for (const re of LEFT) {
    const at = css.search(re)
    if (at >= 0) return css.slice(Math.max(0, at - 80), at + 100)
  }
  return null
}

/** After `tailwindcss()` in a config's plugins. A build that still has a slow shape fails. */
export function webkitCssPlugin(): Plugin {
  return {
    name: 'k2-webkit-css',
    enforce: 'pre',
    transform(code, id) {
      if (!/\.css(?:$|\?)/.test(id)) return null
      const out = rewriteSlowSelectors(code)
      return out === code ? null : { code: out, map: null }
    },
    generateBundle(_, bundle) {
      for (const file of Object.values(bundle)) {
        if (file.type !== 'asset' || !file.fileName.endsWith('.css')) continue
        const left = slowSelectorLeft(String(file.source))
        if (left) this.error(`${file.fileName}: a selector WebKit checks against the whole window (src/renderer/lib/webkit-css-vite-plugin.ts): ${left}`)
      }
    },
  }
}
