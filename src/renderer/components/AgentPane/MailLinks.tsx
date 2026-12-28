// "Links in this mail", below an HTML mail: each link's text and its whole
// address, opened in the person's own browser or mail program.
//
// Buttons, not `<a href>`: a browser may reach out to an address it knows as
// soon as the pointer rests on the link. They say they are links, take Tab and
// Enter, and a middle click opens as a click does.

import { useId, useMemo, useState } from 'react'
import { Button } from '@/components/ui'
import { copyWithToast } from '@/lib/copy-path'
import { mailLinks, MOST_LINKS, type MailLink } from '@/lib/mail-links'
import { openExternalLink } from '@/lib/open-external-link'

const FIRST = 4

function Row({ link }: { link: MailLink }): React.JSX.Element {
  const id = useId()
  const { url, address, names } = link
  const label = link.picture ? (link.text ? `Picture: ${link.text}` : 'A picture') : link.text || 'A link without words'
  const [before, place, after] = address
  return (
    <li data-testid="mail-link" className="flex items-start gap-2 py-1.5 border-t border-[var(--color-border)] first:border-t-0">
      <div className="min-w-0 flex-1 leading-snug">
        {url ? (
          <button
            type="button"
            role="link"
            aria-describedby={names ? `${id}-a ${id}-n` : `${id}-a`}
            onClick={() => openExternalLink(url)}
            onAuxClick={(e) => {
              if (e.button === 1) openExternalLink(url)
            }}
            className="k2-focus max-w-full text-left text-[var(--color-accent-text)] hover:underline cursor-pointer [overflow-wrap:anywhere]"
          >
            <bdi>{label}</bdi>
          </button>
        ) : (
          <span className="text-[var(--color-text-secondary)] [overflow-wrap:anywhere]">
            <bdi>{label}</bdi>
          </span>
        )}
        <div id={`${id}-a`} data-testid="mail-link-address" dir="ltr" className="mt-1 type-hint text-[var(--color-text-secondary)] selectable-copy [overflow-wrap:anywhere]">
          {!url && 'Not a web or mail address, so it isn’t opened: '}
          {before}
          <strong className="font-semibold text-[var(--color-text-primary)]">{place}</strong>
          {after}
        </div>
        {names && (
          <div id={`${id}-n`} data-testid="mail-link-names" className="type-hint text-[var(--color-status-warn-text)]">
            Its text names <bdi>{names.said}</bdi>, but it leads to <bdi>{names.leads}</bdi>.
          </div>
        )}
      </div>
      {url && (
        <Button variant="quiet" className="flex-shrink-0" aria-label={`Copy the address of ${label}`} onClick={() => void copyWithToast(url, 'Address copied', 'Couldn’t copy the address')}>
          Copy
        </Button>
      )}
    </li>
  )
}

export function MailLinks({ html }: { html: string }): React.JSX.Element | null {
  const links = useMemo(() => mailLinks(html), [html])
  // Another mail starts with its first ones again.
  const [openFor, setOpenFor] = useState<string | null>(null)
  const all = openFor === html
  if (links.length === 0) return null
  const shown = links.slice(0, all ? MOST_LINKS : FIRST)
  // A link to be careful with isn't kept back in silence.
  const careful = links.slice(shown.length).filter((l) => l.names).length
  return (
    <section aria-label="Links in this mail" data-testid="mail-links" className="mx-2 px-1 mb-3 flex-none max-h-[40%] overflow-y-auto text-xs text-[var(--color-text-primary)]">
      <div className="flex items-baseline gap-2">
        <h3 className="type-section uppercase tracking-wider text-[var(--color-text-secondary)]">Links in this mail</h3>
        <span className="type-hint text-[var(--color-text-secondary)]">{links.length === 1 ? 'It opens in your own browser.' : 'They open in your own browser.'}</span>
      </div>
      <ul>
        {shown.map((l, i) => (
          <Row key={i} link={l} />
        ))}
      </ul>
      {all && links.length > MOST_LINKS && <p className="type-hint text-[var(--color-text-secondary)]">{links.length - MOST_LINKS} more aren’t listed.</p>}
      {links.length > FIRST && (
        <div className="flex items-center gap-2">
          <Button variant="quiet" aria-expanded={all} onClick={() => setOpenFor(all ? null : html)}>
            {all ? 'Show fewer' : links.length > MOST_LINKS ? `Show the first ${MOST_LINKS}` : `Show all ${links.length}`}
          </Button>
          {careful > 0 && (
            <span data-testid="mail-links-careful" className="type-hint text-[var(--color-status-warn-text)]">
              {careful === 1 ? 'One of the others leads elsewhere than its text says.' : `${careful} of the others lead elsewhere than their text says.`}
            </span>
          )}
        </div>
      )}
    </section>
  )
}
