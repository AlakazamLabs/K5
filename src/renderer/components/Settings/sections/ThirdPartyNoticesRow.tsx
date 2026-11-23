// Settings → General: the third-party notices, read-only. The text is
// third-party licence and NOTICE text, so it is shown as plain preformatted
// text (React escapes it), never as markup.
import React, { useCallback, useEffect, useId, useState } from 'react'
import { createPortal } from 'react-dom'
import { Button, Callout, DialogFrame, DialogScrim, Spinner } from '@/components/ui'
import { SettingRow } from '@/components/Settings/controls/SettingControls'
import { fetchThirdPartyNotices } from '@/lib/third-party-notices'

type Load = { state: 'loading' } | { state: 'ready'; text: string } | { state: 'error'; message: string }

function ThirdPartyNoticesDialog({ onClose }: { onClose: () => void }): React.JSX.Element {
  const titleId = useId()
  const [load, setLoad] = useState<Load>({ state: 'loading' })
  useEffect(() => {
    let live = true
    fetchThirdPartyNotices().then(
      (text) => live && setLoad({ state: 'ready', text }),
      (e: unknown) => live && setLoad({ state: 'error', message: e instanceof Error ? e.message : String(e) }),
    )
    return () => {
      live = false
    }
  }, [])
  return createPortal(
    <>
      <DialogScrim />
      <DialogFrame
        onCancel={onClose}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        data-testid="third-party-notices-dialog"
        className="w-[min(48rem,calc(var(--k2-vw)-2.5rem))] h-[calc(var(--k2-vh)-2.5rem)] flex flex-col"
      >
        <div className="flex-shrink-0 px-5 pt-5 pb-3 pr-10">
          <h3 id={titleId} className="type-heading text-[var(--color-text-primary)]">
            Third-party notices
          </h3>
        </div>
        <div className="flex-1 min-h-0 px-5 pb-5 flex flex-col">
          {load.state === 'loading' && (
            <div className="flex items-center gap-2 type-hint text-[var(--color-text-secondary)]">
              <Spinner /> Loading…
            </div>
          )}
          {load.state === 'error' && (
            <Callout data-testid="third-party-notices-error">
              Couldn&apos;t load the notices: {load.message}
            </Callout>
          )}
          {load.state === 'ready' && (
            <pre
              data-testid="third-party-notices-text"
              className="flex-1 min-h-0 overflow-auto whitespace-pre font-mono text-xs leading-relaxed text-[var(--color-text-primary)] select-text"
            >
              {load.text}
            </pre>
          )}
        </div>
      </DialogFrame>
    </>,
    document.body,
  )
}

export function ThirdPartyNoticesRow(): React.JSX.Element {
  const [open, setOpen] = useState(false)
  const close = useCallback(() => setOpen(false), [])
  return (
    <SettingRow
      label="Third-party notices"
      hint="The licences of the open-source code built into this server's programs."
      settingId="general.third-party-notices"
    >
      <Button className="flex-shrink-0" onClick={() => setOpen(true)}>
        View
      </Button>
      {open && <ThirdPartyNoticesDialog onClose={close} />}
    </SettingRow>
  )
}
