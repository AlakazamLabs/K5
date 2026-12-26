/** Focus that shows its ring: the keyboard's, or a text field's. */
export function focusIsVisible(el: Element): boolean {
  try {
    return el.matches(':focus-visible')
  } catch {
    return true
  }
}
