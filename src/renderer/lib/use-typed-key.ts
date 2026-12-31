// A box whose words are kept in memory, by whose they are (`typedKey`).

import { useCallback, useEffect, useRef, type RefObject } from 'react'
import type { ServerScope } from '@/kessel/server-scope'
import { useSignIn } from '@/lib/sign-in-here'
import { typedKey } from '@/lib/unsent-words'

export interface TypedBox {
  /** Where its words are kept. */
  key: string
  /** The box itself, for React: another one only when somebody signs in anew
   *  on that server. When the server says who this is, it stays, with the
   *  cursor in it. */
  box: string
  /** Is this box, of this render, still the one on screen? What was begun in
   *  it (a send, an upload) may end after another ticket or another sign-in. */
  here: () => boolean
}

/** `words` reads what is kept, `api` is the box that shows it. */
export function useTypedBox(scope: ServerScope, id: string, words: (key: string) => string, api: RefObject<{ get: () => string; set: (text: string) => void } | null>): TypedBox {
  const box = `${useSignIn(scope)}|${id}`
  const key = typedKey(scope, id)
  const read = useRef(words)
  read.current = words
  const shown = useRef(box)
  shown.current = box
  const here = useCallback(() => shown.current === box, [box])
  const was = useRef({ box, key })
  useEffect(() => {
    const before = was.current
    was.current = { box, key }
    if (before.box !== box || before.key === key) return
    // Something of that login's waited there: it is above what was typed here.
    const all = read.current(key)
    if (api.current && all !== api.current.get()) api.current.set(all)
  }, [box, key, api])
  return { key, box, here }
}
