// Where "Your 2026" opens, once per window. The look back itself is a chunk
// of its own, fetched only when somebody opens it. Here too the window asks
// the server for this person's one stored choice (and nothing else).

import { Suspense, lazy, useEffect } from 'react'
import type { ServerScope } from '@/kessel/server-scope'
import { useLookBackStore, watchLookBackOffer } from '@/stores/look-back'

const LookBackPage = lazy(() => import('./LookBackPage').then((m) => ({ default: m.LookBackPage })))

export function LookBackHost({ scope }: { scope: ServerScope }): React.JSX.Element | null {
  useEffect(() => watchLookBackOffer(scope), [scope])
  const open = useLookBackStore((s) => s.open)
  const close = useLookBackStore((s) => s.close)
  if (!open) return null
  return (
    <Suspense fallback={null}>
      <LookBackPage scope={scope} onClose={close} />
    </Suspense>
  )
}
