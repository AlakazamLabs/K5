// Can the person write into the session from here? False in a view for
// reading (the "Needs you" window): no message box anywhere, and none of the
// Thread's own sends of the person's lines (Retry, Retry now, Send again,
// Reply, Delete). Cards stay: they are the server's, answered as everywhere.

import { createContext, useContext } from 'react'

export const SessionWritesContext = createContext(true)

export function useSessionWrites(): boolean {
  return useContext(SessionWritesContext)
}
