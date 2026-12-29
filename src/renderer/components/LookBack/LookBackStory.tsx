// The look back itself: scenes over the whole window, stepped through with
// the arrow keys, a click or a swipe. It follows the app's light or dark
// theme and the system's reduced motion. Esc and × close it at any scene;
// the last scene goes nowhere by itself.

import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { Checkbox } from '@/components/ui/Checkbox'
import { useDialogCancel } from '@/components/ui/dialog-cancel'
import { boxScale, clientToCssPx, cssViewport } from '@/lib/app-zoom'
import { useBrowserOverlay } from '@/lib/browser-overlay'
import { isWebClient } from '@/lib/is-web'
import type { BrandLook } from '@/lib/look-back/brand-tone'
import { boardOf, type Form } from '@/lib/look-back/board'
import { deckOf, type LookBackDoc } from '@/lib/look-back/doc'
import { LookBackStage, sceneColours, toneOn } from '@/lib/look-back/stage'
import { LOOK_BACK_PROMISE, boardAloud, dayWords, namesLine, wordsOf } from '@/lib/look-back/words'
import { LOOK_BACK_Z } from '@/lib/overlay-layers'
import { useTip } from '@/lib/tip'
import { titleBarDragOnMouseDown } from '@/lib/titlebar-drag'
import { BlockNumber } from './BlockNumber'
import './look-back.css'

/** `downloads`: in the Downloads folder, for sure. `browser`: the browser has
 *  it, and only the browser knows where. */
export type SavedAt = 'downloads' | 'browser' | null
const SAVED = { downloads: 'Saved to your Downloads.', browser: 'Saved.' }

export interface LookBackStoryProps {
  doc: LookBackDoc
  product: string
  brand: BrandLook
  dark: boolean
  still: boolean
  onClose: () => void
  /** Save the picture, tall or wide; `names`: with the agents' names in it.
   *  Where it is then; null: it wasn't saved. */
  onSave: (form: Form, names: boolean) => Promise<SavedAt>
  /** Where the person says which login is theirs. */
  onPickLogin: () => void
}

export function LookBackStory({ doc, product, brand, dark, still, onClose, onSave, onPickLogin }: LookBackStoryProps): React.JSX.Element {
  const deck = useMemo(() => deckOf(doc), [doc])
  const tip = useTip()
  const [at, setAt] = useState(0)
  const [names, setNames] = useState(false)
  const [saving, setSaving] = useState(false)
  const [saved, setSaved] = useState<{ ok: boolean; text: string } | null>(null)
  const root = useRef<HTMLDivElement>(null)
  const canvas = useRef<HTMLCanvasElement>(null)
  const room = useRef<HTMLDivElement>(null)
  const stage = useRef<LookBackStage | null>(null)
  const down = useRef<{ x: number; y: number } | null>(null)
  const cancel = useDialogCancel(onClose, false, { pressOutside: false, asked: true, keys: 'own' })
  useBrowserOverlay({ active: true, ref: root, fullscreen: true, kind: 'modal' })

  const id = deck[Math.min(at, deck.length - 1)]
  const last = at === deck.length - 1
  const look = sceneColours(id, dark)
  const words = wordsOf(doc, id, product)

  const go = (to: number): void => {
    if (to < 0 || to >= deck.length || to === at) return
    setAt(to)
  }

  // One stage for as long as it's open; the figures live on it.
  const options = { doc, still, dark, picture: { brand, product, names } }
  const latest = useRef(options)
  latest.current = options
  useEffect(() => {
    if (!canvas.current) return
    const c = canvas.current.getContext('2d')
    root.current?.focus({ preventScroll: true })
    // No canvas here: the words and numbers tell it alone.
    if (!c) return
    const s = new LookBackStage(
      canvas.current,
      c,
      {
        ...latest.current,
        room: () => {
          const r = room.current?.getBoundingClientRect()
          const z = boxScale()
          return { x: (r?.left ?? 0) / z, y: (r?.top ?? 0) / z, w: Math.max(40, (r?.width ?? 0) / z), h: Math.max(60, (r?.height ?? 0) / z) }
        },
      },
      deck[0],
    )
    stage.current = s
    const onResize = (): void => s.resize()
    window.addEventListener('resize', onResize)
    // The app zoom is <html>'s style.
    const zoom = new MutationObserver(onResize)
    zoom.observe(document.documentElement, { attributes: true, attributeFilter: ['style'] })
    return () => {
      zoom.disconnect()
      window.removeEventListener('resize', onResize)
      s.close()
      stage.current = null
    }
  }, [deck])
  useEffect(() => {
    stage.current?.update({ still, dark, picture: { brand, product, names } })
  }, [still, dark, brand, product, names])

  // After the words of the new scene are laid out: they decide its room.
  const shown = useRef(0)
  useLayoutEffect(() => {
    if (shown.current === at) return
    stage.current?.show(deck[at], at < shown.current)
    shown.current = at
  }, [at, deck])

  const onKeyDown = (e: React.KeyboardEvent): void => {
    if (e.metaKey || e.ctrlKey || e.altKey) return
    const onControl = (e.target as Element).closest('button, input, label') !== null
    if (e.key === 'ArrowRight' || e.key === 'PageDown') go(at + 1)
    else if (e.key === 'ArrowLeft' || e.key === 'PageUp') go(at - 1)
    else if (e.key === 'Home') go(0)
    else if (e.key === 'End') go(deck.length - 1)
    else if ((e.key === ' ' || e.key === 'Enter') && !onControl) go(at + 1)
    else return
    e.preventDefault()
    e.stopPropagation()
  }
  const onPointerUp = (e: React.PointerEvent): void => {
    const from = down.current
    down.current = null
    if (!from) return
    const [dx, dy] = [e.clientX - from.x, e.clientY - from.y]
    if (Math.abs(dx) > 44 && Math.abs(dx) > Math.abs(dy) * 1.3) go(at + (dx < 0 ? 1 : -1))
    else if (Math.abs(dx) < 10 && Math.abs(dy) < 10) go(at + (clientToCssPx(e.clientX) < cssViewport().width * 0.3 ? -1 : 1))
  }
  const board = useMemo(() => (id === 'picture' ? boardOf(doc, 'tall') : null), [doc, id])
  const save = async (form: Form): Promise<void> => {
    setSaving(true)
    setSaved(null)
    try {
      const at = await onSave(form, names)
      setSaved(at ? { ok: true, text: SAVED[at] } : { ok: false, text: 'The picture wasn’t saved.' })
    } catch (e) {
      setSaved({ ok: false, text: `The picture couldn’t be saved: ${e instanceof Error ? e.message : String(e)}` })
    } finally {
      setSaving(false)
    }
  }

  return (
    <div
      ref={root}
      role="dialog"
      aria-modal="true"
      aria-label={`Your ${doc.year} with ${product}`}
      className="lb-root no-drag"
      data-look-back={id}
      data-desktop={isWebClient() ? undefined : ''}
      style={{ zIndex: LOOK_BACK_Z, '--lb-ink': look.ink, '--lb-ground': look.ground, colorScheme: look.dark ? 'dark' : 'light' } as React.CSSProperties}
      onKeyDown={onKeyDown}
      onPointerDown={(e) => {
        down.current = e.button > 0 || (e.target as Element).closest('button, label, input, header') ? null : { x: e.clientX, y: e.clientY }
      }}
      onPointerUp={onPointerUp}
      onPointerCancel={() => {
        down.current = null
      }}
      onPointerMove={(e) => stage.current?.lookAt(e.pointerType === 'mouse' ? { x: clientToCssPx(e.clientX), y: clientToCssPx(e.clientY) } : null)}
      onPointerLeave={() => stage.current?.lookAt(null)}
      {...cancel}
      tabIndex={-1}
    >
      <canvas ref={canvas} className="lb-canvas" aria-hidden="true" />
      <header className="lb-head" onMouseDown={isWebClient() ? undefined : titleBarDragOnMouseDown}>
        <div className="lb-steps" role="group" aria-label="Scenes">
          {deck.length > 1 &&
            deck.map((s, i) => (
              <button key={s} type="button" aria-label={`Scene ${i + 1} of ${deck.length}`} aria-current={i === at ? 'step' : undefined} data-done={i <= at ? '' : undefined} onClick={() => go(i)}>
                <i />
              </button>
            ))}
        </div>
        <button type="button" className="lb-close" aria-label="Close" title={tip('Close (Esc)')} onClick={onClose}>
          <svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
            <path d="M2 2l10 10M12 2L2 12" stroke="currentColor" strokeWidth="2.4" strokeLinecap="square" />
          </svg>
        </button>
      </header>
      <main className="lb-main">
        <div ref={room} className="lb-room" {...(board ? { role: 'img', 'aria-label': boardAloud(doc, product, board.title, board.say) } : {})} />
        <section className="lb-words" aria-live="polite">
          {words.pair && (
            <div key={`${id}-pair`} className="lb-pair lb-in" style={{ '--lb-wait': '220ms' } as React.CSSProperties}>
              {words.pair.map((n) => (
                <span key={n.word}>
                  <BlockNumber value={n.value} suffix="" tone={toneOn(brand.tone, look.dark)} still={still} />
                  <b>{n.word}</b>
                </span>
              ))}
            </div>
          )}
          {words.number && (
            <span key={`${id}-number`} className="lb-in" style={{ '--lb-wait': '220ms' } as React.CSSProperties}>
              <BlockNumber value={words.number.value} suffix={words.number.suffix} tone={toneOn(brand.tone, look.dark)} still={still} />
            </span>
          )}
          <div key={`${id}-text`} className="lb-text">
            <h1 className="lb-in" style={{ '--lb-wait': '320ms' } as React.CSSProperties}>
              {words.title}
            </h1>
            {words.text && (
              <p className="lb-in" style={{ '--lb-wait': '460ms' } as React.CSSProperties}>
                {words.text}
                {board?.nameable ? ` ${namesLine(names)}` : ''}
              </p>
            )}
            {id === 'whose' && (
              <div className="lb-tools lb-in" style={{ '--lb-wait': '600ms' } as React.CSSProperties}>
                <button type="button" className="lb-button" data-main="" onClick={onPickLogin}>
                  Choose your login
                </button>
              </div>
            )}
            {id === 'picture' && (
              <div className="lb-tools lb-in" style={{ '--lb-wait': '600ms' } as React.CSSProperties}>
                <button type="button" className="lb-button" data-main="" disabled={saving} onClick={() => void save('tall')}>
                  Save tall picture
                </button>
                <button type="button" className="lb-button" data-main="" disabled={saving} onClick={() => void save('wide')}>
                  Save wide picture
                </button>
                {board?.nameable && (
                  <label>
                    <Checkbox checked={names} onChange={(e) => {
                        setNames(e.target.checked)
                        setSaved(null)
                      }} />
                    Show agent names
                  </label>
                )}
                <p role="status" data-saved={saved ? saved.ok : undefined}>
                  {saved?.text}
                </p>
              </div>
            )}
          </div>
        </section>
      </main>
      <footer className="lb-foot">
        <p>
          {words.since ? `Since ${dayWords(words.since)}${words.without ? `, without ${words.without}` : ''}. ` : ''}
          {words.how ? `${words.how} ` : ''}
          {at === 0 || last ? LOOK_BACK_PROMISE : ''}
        </p>
        <div>
          {deck.length > 1 && (
            <button type="button" className="lb-button" aria-disabled={at === 0 || undefined} onClick={() => go(at - 1)}>
              Back
            </button>
          )}
          {deck.length === 1 ? (
            <button type="button" className="lb-button" data-dialog-action="cancel" onClick={onClose}>
              Close
            </button>
          ) : (
            <button type="button" className="lb-button" data-main="" onClick={() => go(last ? 0 : at + 1)}>
              {last ? 'Start again' : 'Next'}
            </button>
          )}
        </div>
      </footer>
    </div>
  )
}
