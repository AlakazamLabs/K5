// A secret card that no longer waits: saved, not given, dismissed or
// withdrawn (with who and why), or expired. The closed permission card's
// pattern: the kind and a state tag in the header, then what happened.

import { CardOutcome } from '@/components/Thread/SystemTime'
import type { JSX } from 'react'
import type { TagTone } from '@/components/ui'
import { closedCardLine, type OverlaySecret } from './overlayThread'
import { CARD_MUTED, CARD_OK_TEXT, CARD_TEXT2, CardFrame, CardKind, CardTag } from './cardControls'

/** A closed card's tag: its tone, ink and word. */
function closedTag(secret: OverlaySecret, closed: boolean): [TagTone, string, string] {
  if (secret.status === 'set') return ['ok', CARD_OK_TEXT, 'Saved']
  if (secret.status === 'expired') return ['muted', CARD_MUTED, 'Expired']
  if (closed) return ['neutral', CARD_TEXT2, secret.closedAs === 'withdrawn' ? 'Withdrawn' : 'Dismissed']
  return ['neutral', CARD_TEXT2, 'Not given']
}

export function SecretCardClosed({
  secret,
  answeredBy,
  answeredAt,
  agent,
}: {
  secret: OverlaySecret
  answeredBy: string | null
  /** When it was answered or closed (unix seconds). */
  answeredAt?: number | null
  agent: string
}): JSX.Element {
  // 0.46.11: a dismissed or withdrawn card says who and why
  // (prd-popup-close-and-card-dismiss-v1 B8), as a closed choice card does:
  // the secret's name, then one muted line ("Dismissed by You: …").
  const closedHead =
    secret.status === 'voided' && (secret.closedAs === 'dismissed' || secret.closedAs === 'withdrawn')
      ? closedCardLine(secret.closedAs, answeredBy, agent)
      : null
  const closedWhy = secret.closeReason?.trim() || null
  const by = secret.status === 'set' && answeredBy ? ` by ${answeredBy}` : ''
  const says = closedHead ?? `${secret.status === 'set' ? 'Saved' : secret.status === 'expired' ? 'Request expired' : 'Not given'}${by}`
  const [tone, ink, word] = closedTag(secret, closedHead !== null)
  return (
    <CardFrame
      testId="thread-secret-card"
      label="Secret request"
      attrs={{ 'data-status': secret.status, 'data-closed-as': closedHead ? secret.closedAs : undefined }}
    >
      <div className="flex items-center gap-1.5">
        <CardKind>Secret</CardKind>
        <CardTag tone={tone} ink={ink} testId="thread-secret-state">
          {word}
        </CardTag>
      </div>
      <div style={{ color: CARD_TEXT2 }} data-testid="thread-secret-set">
        <span className="font-mono">{secret.name}</span>
        {secret.status === 'set' && secret.ref ? (
          <>
            {' '}
            as <span className="font-mono select-all">{secret.ref}</span>
          </>
        ) : null}
      </div>
      <CardOutcome
        testId={closedHead ? 'thread-secret-closed' : 'thread-secret-answered-by'}
        says={says}
        why={closedHead ? closedWhy : null}
        at={answeredAt}
        timeTestId="thread-secret-answered-at"
      />
    </CardFrame>
  )
}
