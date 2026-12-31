// A secret shown once (a password, a key, a pairing code) is for whoever asked
// for it: it goes when the sign-in on the window's server does, or the window
// goes to another server, and the next person's page never draws it. A silent renewal is the same sign-in.

import { useState, type ReactNode } from 'react'
import { primaryScope } from '@/kessel/server-scope'
import { useSignInAt } from '@/lib/sign-in-here'

export function OneSignIn({ children }: { children: ReactNode }): ReactNode {
  const now = useSignInAt(primaryScope())
  const [asked] = useState(now)
  return now === asked ? children : null
}
