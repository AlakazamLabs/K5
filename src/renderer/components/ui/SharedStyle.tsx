// A component's own rules, in the document once and kept there.
//
// A `<style>` drawn inside a component comes and goes with it, and each time the browser works out the style of every
// element in the window again, not only the component's. With a few agents' chats kept ready that is thousands of
// elements: moving a kept chat into view took its <style> along and cost about 100 ms each way, the most of an agent
// switch. So the first use adds the rules at the end of <body> and they stay. Being last, they win ties against the
// app's own sheets, as a <style> in the page did.
//
// For rules that only reach the component's own elements (they say so with an attribute): once shown they apply for
// as long as the window lives.
import { useInsertionEffect } from 'react'

const added = new Map<string, HTMLStyleElement>()

/** `attr` names the sheet: one per name in the document, found by `style[<attr>]`. */
export function SharedStyle({ attr, css }: { attr: `data-${string}`; css: string }): null {
  // Before the layout effects of the same commit: whatever measures finds the rules in place.
  useInsertionEffect(() => {
    const had = added.get(attr)
    if (had?.isConnected) {
      if (had.textContent !== css) had.textContent = css
      return
    }
    const el = document.createElement('style')
    el.setAttribute(attr, '')
    el.textContent = css
    document.body.appendChild(el)
    added.set(attr, el)
  }, [attr, css])
  return null
}
