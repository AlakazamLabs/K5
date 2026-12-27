// Settings → Cores → Multiplayer (Beta), prd-multiplayer-cores-settings-v1 §1.
//
// The apps and their switches come from the server's `GET /cli/docs/cores`
// (multiplayer-apps.ts groups them, MultiplayerApps.tsx draws them), so this
// page and `k5 doc cores` always say the same thing. The page reads again
// after its own write and on every `doc_cores_changed`. A Member sees every
// switch, disabled. Under them: saving (the owner's), and what is set for this
// computer only.

import React, { useCallback, useEffect, useId, useRef, useState, useSyncExternalStore } from 'react'
import type { SettingEntry } from '../searchManifest'
import { primaryScope, type ServerScope } from '@/kessel/server-scope'
import { useSettingsStore } from '@/stores/settings'
import { useCogPart } from '../settings-cog-part'
import { OWNER_ONLY_LINE, multiplayerCoresAvailable, setSaveImmediately, shownCores, type DocSaves } from './multiplayer-cores-api'
import { appGroups } from './multiplayer-apps'
import { MultiplayerApps } from './MultiplayerApps'
import { useDocCoreSwitches, useFlipNote, type FlipResult } from './useDocCoreSwitches'
import { ChevronDownIcon, ChevronRightIcon } from '@/components/icons/K2Icons'
import { BetaTag, Button, Callout, Spinner, Toggle } from '@/components/ui'
import { SETTING_ROW_HINT, SettingsGroup, SettingsLoadState, SettingSwitchRow } from '../controls/SettingControls'
import { ActionNote, readFailure } from './ActionNote'
import { LivePreviewSwitches } from '@/components/LiveView/LivePreviewSwitches'
import { EditorPreviewSwitch } from '@/components/Editor/EditorPreviewSwitch'
import { PRODUCT_NAME } from '@/lib/brand'
import { useTip } from '@/lib/tip'
import { onSignInMark, signInMark } from '@/lib/press'
import { useServerFeatures } from '@/lib/reread-features'
import { typesGate } from '@/lib/live-doc-core'

export const MULTIPLAYER_INTRO = 'Choose which files open in multiplayer on this server. It applies to everyone here.'
/** What a switch does: off is off for everybody. */
export const MULTIPLAYER_OFF_FOR_ALL = 'Off is for people and agents: these files open the usual way.'

export const MULTIPLAYER_MEMBER_LINE = "Only the server's owner or an Admin can change these."

export const MULTIPLAYER_BETA_LINE = 'Keep your work in git while multiplayer is new.'

/** "Save every change immediately" (kit v0.23.0): the owner's, off by default. */
export const SAVE_IMMEDIATELY_NAME = 'Save every change immediately'
/** What saving every change costs, by the server's OS (K2 Cores' measurements per saved
 *  change: a Mac's internal SSD 5.9 ms vs 0.6 ms; Linux on a typical NVMe 3.0 vs 0.6 ms;
 *  Linux server drives with power-loss protection about the same). */
export function saveImmediatelyCost(os: string | null): string {
  switch (os) {
    case 'macos':
      return 'Save every change: safest, but about 10× slower to save on this kind of drive (measured).'
    case 'linux':
      return 'Save every change: safest, but up to 5× slower to save on this kind of drive, about the same on server drives with power-loss protection (measured).'
    default:
      return 'Save every change: safest, but slower to save (measured up to 10× on a Mac, up to 5× on Linux).'
  }
}

/** The row's words: what off and on mean, and when. */
export const SAVE_IMMEDIATELY_OFF_LINE = `Off: ${PRODUCT_NAME} saves a few times a second. If the disk fails, the last moment of typing can be lost.`
export const SAVE_IMMEDIATELY_ON_LINE = 'On: every change is saved at once, but typing can lag with many agents.'
export const SAVE_IMMEDIATELY_WHEN_LINE = `Takes effect after ${PRODUCT_NAME} restarts.`
/** The numbers behind the "On" line, for a server on `os`: its tip. */
export const saveImmediatelyNumbers = (os: string | null): string =>
  `${saveImmediatelyCost(os)} With many agents writing, a person's longest wait for a keystroke went from about 0.03–0.25 s to 0.7–0.9 s.`

export const SAVE_IMMEDIATELY_OWNER_LINE = OWNER_ONLY_LINE
export const SAVE_IMMEDIATELY_RESTART_LINE = `Restart ${PRODUCT_NAME} for this to take effect.`

export const MULTIPLAYER_MANIFEST: SettingEntry[] = [
  {
    id: 'multiplayer.cores',
    section: 'multiplayer',
    label: 'Multiplayer',
    description: 'Choose which files open in multiplayer on this server: documents, text and code, boards, slides, video timelines, CAD and 3D, and all other files.',
    keywords: ['live docs', 'live editing', 'multiplayer', 'cores', 'co-editing', 'file types', 'Markdown', 'text', 'code', 'tables', 'csv', 'web pages', 'Board', 'k5board', 'whiteboard', 'slides', 'pptx', 'presentation', 'timeline', 'otio', 'CAD', 'drawing', 'dxf', 'dwg', '3D', 'blend', 'images', 'psd', 'pdf', 'office', 'spreadsheet', 'sound', 'video', 'any other file', 'file lock', 'versions'],
  },
]

/** The page's "Save every change immediately" row, for Settings search (beside the cores). */
export const SAVE_IMMEDIATELY_MANIFEST: SettingEntry[] = [
  {
    id: 'multiplayer.save-immediately',
    section: 'multiplayer',
    label: SAVE_IMMEDIATELY_NAME,
    description: `Save every live document change to disk before going on, instead of in small groups. The owner's; takes effect after ${PRODUCT_NAME} restarts.`,
    keywords: ['save', 'saves', 'saving', 'disk', 'durability', 'fsync', 'grouped', 'immediately'],
  },
]

/** The page on a server without multiplayer cores: only this computer's switches, and no error. */
export const MULTIPLAYER_EDITORS_ONLY_INTRO = 'Preview switches for this computer.'

const CONTENT_WIDTH = 'max-w-[52rem]'

/** What was wrong with an answer K2 couldn't read, in words: the known
 *  case says so; a field-level one says only that a part was unreadable. */
function shapeLine(shape: string): string {
  if (/^the server's answer/.test(shape)) return `${shape.charAt(0).toUpperCase()}${shape.slice(1)}.`
  return `Part of the server’s answer wasn’t in a form ${PRODUCT_NAME} can read.`
}

/** Settings → Multiplayer, always reachable: the cores (and the owner's live
 *  preview switches) on a server with `docs-cores-v1`; on any server, the new
 *  editors' per-computer switches. */
export function MultiplayerSection({ scope = primaryScope() }: { scope?: ServerScope }): React.JSX.Element {
  // Another server, another login, or its features arriving late: drawn again, so
  // which page and which switches show are always this server's.
  useServerFeatures()
  useSyncExternalStore(onSignInMark, () => `${signInMark(scope)}|${multiplayerCoresAvailable(scope)}|${typesGate(scope)}`)
  if (multiplayerCoresAvailable(scope)) return <MultiplayerCoresPage scope={scope} />
  return (
    <div className={`w-full ${CONTENT_WIDTH} space-y-6 pb-6`} data-testid="multiplayer-section" data-cores="none">
      <header className="min-w-0">
        <h2 className="type-title text-[var(--color-text-primary)]">Multiplayer</h2>
        <p className={SETTING_ROW_HINT}>{MULTIPLAYER_EDITORS_ONLY_INTRO}</p>
      </header>
      <EditorPreviewSwitch />
    </div>
  )
}

function MultiplayerCoresPage({ scope }: { scope: ServerScope }): React.JSX.Element {
  const switches = useDocCoreSwitches(scope)
  const { data, loadError, busy, retrying, load, retry, write } = switches
  // The Settings split hides the owner's switch below its role (settings-cog-part).
  const savesShown = useCogPart('multiplayer', 'save-immediately')

  // The board preview is a setting: another window's change comes as the
  // settings refetch every window gets.
  const settingsPreview = useSettingsStore((s) => s.boardFilePreview)
  const seenPreview = useRef(settingsPreview)
  useEffect(() => {
    if (seenPreview.current === settingsPreview) return
    seenPreview.current = settingsPreview
    void load()
  }, [settingsPreview, load])

  const flipSaves = useCallback(async (): Promise<FlipResult> => {
    if (!data?.saves?.canChange || busy) return { ok: false, cancelled: true }
    const saves = data.saves
    return write('save-immediately', () => setSaveImmediately(!saves.saveEveryChangeImmediately, scope))
  }, [busy, data, scope, write])

  const shown = data ? shownCores(data, scope) : null
  const groups = shown ? appGroups(shown) : []
  const later = data?.later ?? []
  const fail = loadError ? readFailure(loadError) : null

  const coresState = data ? (
    data.cores.length === 0 ? (
      <SettingsLoadState kind="empty" title="No kinds of files to choose yet" testId="multiplayer-empty">
        This server doesn&apos;t offer multiplayer for any kind of file yet.
      </SettingsLoadState>
    ) : undefined
  ) : fail ? (
    <SettingsLoadState
      kind="error"
      title="Couldn’t load the multiplayer settings"
      detail={fail.detail}
      testId="multiplayer-error"
      action={
        <Button disabled={retrying} onClick={retry}>
          {retrying ? 'Trying…' : 'Try again'}
        </Button>
      }
    >
      {PRODUCT_NAME} couldn&apos;t read which kinds of files open in multiplayer on this server.
      {fail.shape ? <span className="block mt-1 text-[var(--color-text-muted)]">{shapeLine(fail.shape)}</span> : null}
    </SettingsLoadState>
  ) : (
    <SettingsLoadState kind="loading" title="Loading the multiplayer settings…" testId="multiplayer-loading" />
  )

  return (
    <div className={`w-full ${CONTENT_WIDTH} space-y-6 pb-6`} data-settings-id="multiplayer.cores" data-testid="multiplayer-section">
      <header className="min-w-0">
        <h2 className="type-title text-[var(--color-text-primary)] flex items-center gap-2">
          <span>Multiplayer</span>
          <BetaTag />
        </h2>
        <p className={SETTING_ROW_HINT}>
          {MULTIPLAYER_INTRO} {data && data.cores.length > 0 ? `${MULTIPLAYER_OFF_FOR_ALL} ` : ''}
          {MULTIPLAYER_BETA_LINE}
        </p>
        {data && !data.canChange ? (
          <p className={`${SETTING_ROW_HINT} mt-2`} data-testid="multiplayer-member-line">
            {MULTIPLAYER_MEMBER_LINE}
          </p>
        ) : null}
      </header>
      {data && fail ? (
        <Callout tone="warn" role="alert" className="type-hint flex items-center justify-between gap-4" data-testid="multiplayer-refresh-error">
          <span>Couldn&apos;t refresh these switches, so they may be out of date.</span>
          <Button disabled={retrying} onClick={retry}>
            {retrying ? 'Trying…' : 'Try again'}
          </Button>
        </Callout>
      ) : null}
      {coresState ? <SettingsGroup title="Kinds of files" card testId="multiplayer-cores" state={coresState} /> : data ? <MultiplayerApps groups={groups} data={shown ?? data} switches={switches} /> : null}
      {data?.saves && savesShown ? (
        <SettingsGroup title="Saving" card testId="multiplayer-saves">
          <SaveImmediatelyRow saves={data.saves} busy={busy === 'save-immediately'} onFlip={flipSaves} />
        </SettingsGroup>
      ) : null}
      <EditorPreviewSwitch />
      {data?.canChange ? <Samples /> : null}
      {data && later.length > 0 ? (
        <p className={SETTING_ROW_HINT} data-testid="multiplayer-later">
          Coming later: {later.join(', ')}.
        </p>
      ) : null}
    </div>
  )
}

/** Beside a switch while its write is in flight. */
function SavingNote(): React.JSX.Element {
  return (
    <span role="status" data-testid="multiplayer-saving" className="inline-flex items-center gap-1.5 type-hint text-[var(--color-text-secondary)] whitespace-nowrap">
      <Spinner />
      Saving…
    </span>
  )
}

/** The live views' switches that show sample data on this computer: folded away. */
function Samples(): React.JSX.Element {
  const [open, setOpen] = useState(false)
  const id = useId()
  return (
    <section data-testid="multiplayer-samples">
      <Button variant="quiet" aria-expanded={open} aria-controls={id} onClick={() => setOpen(!open)} className="inline-flex items-center gap-1.5">
        Try it with samples
        {open ? <ChevronDownIcon size={12} /> : <ChevronRightIcon size={12} />}
      </Button>
      <div id={id} hidden={!open} className="mt-2">
        {open ? <LivePreviewSwitches /> : null}
      </div>
    </section>
  )
}

function SaveImmediatelyRow({
  saves,
  busy,
  onFlip,
}: {
  saves: DocSaves
  busy: boolean
  onFlip: () => Promise<FlipResult>
}): React.JSX.Element {
  const { note, run } = useFlipNote()
  const tip = useTip()
  const on = saves.saveEveryChangeImmediately
  return (
    <SettingSwitchRow
      settingId="multiplayer.save-immediately"
      control={
        <>
          {busy ? <SavingNote /> : null}
          <Toggle
            checked={on}
            onChange={() =>
              void run(
                onFlip,
                on ? `Off. ${PRODUCT_NAME} saves in small groups after it restarts.` : `On. ${PRODUCT_NAME} saves every change at once after it restarts.`,
                on ? 'Couldn’t turn this off. It’s still on.' : 'Couldn’t turn this on. It’s still off.',
              )
            }
            aria-label={SAVE_IMMEDIATELY_NAME}
            aria-busy={busy || undefined}
            disabled={!saves.canChange || busy}
          />
        </>
      }
    >
      <div className="type-row text-[var(--color-text-primary)]">{SAVE_IMMEDIATELY_NAME}</div>
      <div className={SETTING_ROW_HINT}>{SAVE_IMMEDIATELY_OFF_LINE}</div>
      <div className={SETTING_ROW_HINT} title={tip(saveImmediatelyNumbers(saves.os))}>{SAVE_IMMEDIATELY_ON_LINE}</div>
      {saves.restartNeeded ? null : <div className={SETTING_ROW_HINT}>{SAVE_IMMEDIATELY_WHEN_LINE}</div>}
      {!saves.canChange ? (
        <div className={SETTING_ROW_HINT} data-testid="multiplayer-saves-owner-line">
          {SAVE_IMMEDIATELY_OWNER_LINE}
        </div>
      ) : null}
      {saves.restartNeeded ? (
        <div className="type-hint text-[var(--color-text-primary)] mt-1" data-testid="multiplayer-saves-restart">
          {SAVE_IMMEDIATELY_RESTART_LINE}
        </div>
      ) : null}
      {note ? (
        <div className="mt-2">
          <ActionNote note={note} testId="multiplayer-note-save-immediately" />
        </div>
      ) : null}
    </SettingSwitchRow>
  )
}
