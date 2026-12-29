// "Your 2026", opened: asks the window's server for this person's numbers
// (the first moment anything is counted), then plays them. A failure is said
// in words, with Try again; it never shows a made-up or missing number.

import { useCallback, useEffect, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { DialogFrame, DialogScrim, Button, Spinner } from '@/components/ui'
import { useReducedMotion } from '@/hooks/useReducedMotion'
import { useAppIsDark } from '@/hooks/useAppIsDark'
import { APP_LOGO } from '@/lib/app-logo'
import { PRODUCT_NAME, logoSpellsName } from '@/lib/brand'
import { daemonCliGet } from '@/lib/daemon-cli'
import { httpCodeOf, httpDetailsOf, httpStatusOf } from '@/lib/daemon-http-error'
import { downloadChunks } from '@/lib/fs-transfer'
import { readBrandLook, type BrandLook } from '@/lib/look-back/brand-tone'
import type { Form } from '@/lib/look-back/board'
import { parseLookBack, type LookBackDoc } from '@/lib/look-back/doc'
import { makePicture } from '@/lib/look-back/picture'
import type { ServerScope } from '@/kessel/server-scope'
import { LOOK_BACK_PATH, LOOK_BACK_YEAR, useLookBackStore } from '@/stores/look-back'
import { useSettingsStore } from '@/stores/settings'
import { revealSetting } from '@/components/Settings/settings-reveal'
import { LOOK_BACK_Z } from '@/lib/overlay-layers'
import { isWebClient } from '@/lib/is-web'
import { LookBackStory, type SavedAt } from './LookBackStory'

/** A busy server is asked again, quietly, this many times. */
const MOST_RETRIES = 3
const wait = (ms: number): Promise<void> => new Promise((done) => setTimeout(done, ms))

/** This computer's zone, as a name the server knows; UTC when it has none. */
function zoneName(): string {
  const tz = Intl.DateTimeFormat().resolvedOptions().timeZone
  return typeof tz === 'string' && tz.includes('/') ? tz : 'UTC'
}

/** Read this person's look back from the window's server. `wanted`: false once
 *  nobody waits for it any more, so no further question is sent. */
export async function loadLookBack(scope: ServerScope, wanted: () => boolean = () => true): Promise<LookBackDoc> {
  let tz = zoneName()
  for (let retries = 0; ; ) {
    try {
      const doc = parseLookBack(await daemonCliGet(scope, LOOK_BACK_PATH, { year: LOOK_BACK_YEAR, tz }))
      if (!doc) throw new Error(`The server’s answer is one this ${PRODUCT_NAME} doesn’t know.`)
      return doc
    } catch (e) {
      if (!wanted()) throw e
      if (httpCodeOf(e) === 'bad_tz' && tz !== 'UTC') {
        tz = 'UTC'
        continue
      }
      if (httpStatusOf(e) !== 503 || retries >= MOST_RETRIES) throw e
      retries += 1
      const after = Number(httpDetailsOf(e)?.retryAfter)
      await wait(1000 * (after >= 1 && after <= 10 ? after : 2 * retries))
      if (!wanted()) throw e
    }
  }
}

function base64Of(bytes: Uint8Array): string {
  let s = ''
  for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode(...bytes.subarray(i, i + 0x8000))
  return btoa(s)
}

/** Save the picture like any other download: in Downloads on the desktop,
 *  through the browser on the web. */
export async function savePicture(doc: LookBackDoc, brand: BrandLook, form: Form, names: boolean): Promise<SavedAt> {
  const blob = await makePicture(doc, { brand, product: PRODUCT_NAME, names }, form)
  const bytes = new Uint8Array(await blob.arrayBuffer())
  const at = await downloadChunks(`My year with ${PRODUCT_NAME} in ${doc.year}${form === 'wide' ? ', wide' : ''}.png`, async (offset, len) => {
    const part = bytes.subarray(offset, offset + len)
    return { base64: base64Of(part), len: part.length, size: bytes.length, eof: offset + part.length >= bytes.length }
  }, { type: 'image/png' })
  // On the desktop it answers with the file's path in Downloads.
  return at === null ? null : isWebClient() ? 'browser' : 'downloads'
}

/** The row waits for the server's list of logins: look for about five
 *  seconds, not the half second a plain row takes. */
const REVEAL_FRAMES = 300
/** Where the person says which login is theirs. It only opens the place: they
 *  come back and ask for their year themselves. */
function openYourAccount(): void {
  useSettingsStore.getState().openSettings('general')
  revealSetting('general.your-account', REVEAL_FRAMES)
}

type State = { kind: 'loading' } | { kind: 'failed'; why: string } | { kind: 'ready'; doc: LookBackDoc; brand: BrandLook }

export function LookBackPage({ scope, onClose }: { scope: ServerScope; onClose: () => void }): React.JSX.Element {
  const [state, setState] = useState<State>({ kind: 'loading' })
  const still = useReducedMotion()
  const dark = useAppIsDark()
  const round = useRef(0)
  const load = useCallback(() => {
    const mine = ++round.current
    setState({ kind: 'loading' })
    Promise.all([loadLookBack(scope, () => mine === round.current), readBrandLook(APP_LOGO)]).then(
      ([doc, brand]) => {
        if (mine !== round.current) return
        setState({ kind: 'ready', doc, brand: { ...brand, spelled: logoSpellsName() } })
        if (!doc.loginUnknown) void useLookBackStore.getState().seen()
      },
      (e: unknown) => {
        if (mine === round.current) setState({ kind: 'failed', why: e instanceof Error ? e.message : String(e) })
      },
    )
  }, [scope])
  useEffect(() => {
    load()
    return () => {
      round.current += 1
    }
  }, [load])

  if (state.kind === 'ready') {
    return createPortal(
      <LookBackStory
        doc={state.doc} brand={state.brand} product={PRODUCT_NAME} dark={dark} still={still} onClose={onClose} onSave={(form, names) => savePicture(state.doc, state.brand, form, names)} onPickLogin={() => {
          onClose()
          openYourAccount()
        }}
      />,
      document.body,
    )
  }
  return createPortal(
    <>
      {/* Under the sign-in screen, like the look back itself. */}
      <DialogScrim zIndex={LOOK_BACK_Z} />
      <DialogFrame zIndex={LOOK_BACK_Z + 1} onCancel={onClose} asked role="dialog" aria-modal="true" aria-label={`Your ${LOOK_BACK_YEAR} with ${PRODUCT_NAME}`} className="flex w-[360px] max-w-[calc(var(--k2-vw)-2rem)] flex-col gap-3 p-5">
        {state.kind === 'loading' ? (
          <p className="flex items-center gap-3 pr-6 type-row text-[var(--color-text-primary)]" role="status">
            <Spinner /> Looking back over your year…
          </p>
        ) : (
          <>
            <p className="pr-6 type-row text-[var(--color-text-primary)]" role="alert">
              Your {LOOK_BACK_YEAR} couldn’t be put together: {state.why}
            </p>
            <div className="flex justify-end">
              <Button variant="accent" size="sm" onClick={load}>
                Try again
              </Button>
            </div>
          </>
        )}
      </DialogFrame>
    </>,
    document.body,
  )
}
