// Settings → Multiplayer: the apps and their switches (multiplayer-apps.ts
// says which there are, useDocCoreSwitches.ts writes). An app with several
// kinds of file folds open to them; its own switch is all of them, and while
// only some are on it asks which way.

import { useId, useState } from 'react'
import { CodeXmlIcon, DraftingCompassIcon, FileIcon, FileTextIcon, FilmIcon, type LucideIcon } from 'lucide-react'
import { BoardIcon, ChevronDownIcon, ChevronRightIcon, K2_ICON_STROKE } from '@/components/icons/K2Icons'
import { Spinner, Toggle } from '@/components/ui'
import { PRODUCT_NAME } from '@/lib/brand'
import { useTip } from '@/lib/tip'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { SETTING_ROW_HINT, SettingsGroup } from '../controls/SettingControls'
import { ActionNote } from './ActionNote'
import { appState, byType, countLine, extensionsLine, type AppGroup, type AppIcon, type AppPart, type MultiplayerApp } from './multiplayer-apps'
import { OWNER_ONLY_LINE, failedWriteBackLine, openNowLine, sumOpen, type DocCore, type DocCores } from './multiplayer-cores-api'
import { partKey, useFlipNote, type DocCoreSwitches } from './useDocCoreSwitches'

const ICONS: Record<Exclude<AppIcon, 'board' | 'slides'>, LucideIcon> = { document: FileTextIcon, code: CodeXmlIcon, timeline: FilmIcon, cad: DraftingCompassIcon, file: FileIcon }

/** Under an app with several kinds of file, on a server that has one switch for them. */
export const ONE_SWITCH_LINE = `This server switches all its kinds of file together. A newer version of ${PRODUCT_NAME} on the server lets you choose each kind.`

function AppGlyph({ icon }: { icon: AppIcon }): React.JSX.Element {
  if (icon === 'board') return <BoardIcon size={16} />
  if (icon === 'slides')
    // A slide on a stand with a chart on it: Board's is an empty one.
    return (
      <svg viewBox="0 0 16 16" width={16} height={16} fill="none" stroke="currentColor" strokeWidth={1.3} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
        <rect x="2" y="2.5" width="12" height="8.5" rx="1" />
        <path d="M8 11v2.5M5.5 13.5h5M5 8.5l2-2 1.5 1.25L11 5" />
      </svg>
    )
  const Icon = ICONS[icon]
  return <Icon size={16} strokeWidth={K2_ICON_STROKE} aria-hidden="true" focusable="false" />
}

/** Which apps are folded open, for as long as this window is. */
const FOLDS = 'k2.multiplayer.unfolded'
function readFolds(): string[] {
  try {
    const v = JSON.parse(sessionStorage.getItem(FOLDS) ?? '[]') as unknown
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : []
  } catch {
    return []
  }
}
function keepFold(id: string, open: boolean): void {
  try {
    const rest = readFolds().filter((x) => x !== id)
    sessionStorage.setItem(FOLDS, JSON.stringify(open ? [...rest, id] : rest))
  } catch {
    /* It folds all the same. */
  }
}

function words(name: string, on: boolean): { ok: string; fail: string } {
  return on
    ? { ok: `${name}: on. These files open in multiplayer, for everyone on this server.`, fail: `Couldn’t turn on ${name}. Nothing changed.` }
    : { ok: `${name}: off. These files open the usual way.`, fail: `Couldn’t turn off ${name}. Nothing changed.` }
}

function Saving(): React.JSX.Element {
  return (
    <span role="status" data-testid="multiplayer-saving" className="inline-flex items-center gap-1.5 type-hint text-[var(--color-text-secondary)] whitespace-nowrap">
      <Spinner />
      Saving…
    </span>
  )
}

/** The right side of a row: its extensions, then its switch. */
function End({ extensions, busy, children }: { extensions: readonly string[]; busy: boolean; children: React.ReactNode }): React.JSX.Element {
  const tip = useTip()
  const all = extensions.map((e) => `.${e}`).join(' ')
  return (
    <div className="flex flex-shrink-0 items-center gap-3">
      {busy ? <Saving /> : extensions.length > 0 ? <span className="type-hint text-[var(--color-text-secondary)] whitespace-nowrap" title={tip(all)}>{extensionsLine(extensions)}</span> : null}
      {children}
    </div>
  )
}

function PartRow({ app, part, switches, locked, ownerOnly }: { app: MultiplayerApp; part: AppPart; switches: DocCoreSwitches; locked: boolean; ownerOnly: boolean }): React.JSX.Element {
  const { note, run } = useFlipNote()
  const key = partKey(app.id, part)
  const { ok, fail } = words(part.name, !part.on)
  return (
    <div className="py-2.5 pr-4" data-settings-id={`multiplayer.${key}`}>
      <div className="flex flex-wrap items-center justify-between gap-x-6 gap-y-1">
        <div className="min-w-0 flex-1">
          <span className="type-row block text-[var(--color-text-primary)]">{part.name}</span>
          {part.line ? <div className={SETTING_ROW_HINT}>{part.line}</div> : null}
          {ownerOnly ? <div className={SETTING_ROW_HINT}>{OWNER_ONLY_LINE}</div> : null}
        </div>
        <End extensions={part.extensions} busy={switches.busy === key}>
          <Toggle checked={part.on} onChange={() => void run(() => switches.setParts(app, [part], !part.on, key), ok, fail)} aria-label={`${app.name}: ${part.name}`} aria-busy={switches.busy === key || undefined} disabled={locked || switches.busy !== null} />
        </End>
      </div>
      {note ? <div className="mt-2"><ActionNote note={note} testId={`multiplayer-note-${key}`} /></div> : null}
    </div>
  )
}

/** Some on, some off: which way? Null: neither. */
async function askWhich(app: MultiplayerApp): Promise<boolean | null> {
  const on = app.parts.filter((p) => p.on).map((p) => p.name)
  const off = app.parts.filter((p) => !p.on).map((p) => p.name)
  const answer = await useConfirmDialogStore.getState().choose({
    title: `${app.name}: ${on.length} of ${app.parts.length} on`,
    message: `On now: ${on.join(', ')}.\nOff now: ${off.join(', ')}.`,
    choices: [
      { id: 'off', label: 'Turn all off' },
      { id: 'on', label: 'Turn all on', primary: true },
    ],
  })
  return answer === null ? null : answer === 'on'
}

function AppRow({ app, switches, canChange, owner }: { app: MultiplayerApp; switches: DocCoreSwitches; canChange: boolean; owner: boolean }): React.JSX.Element {
  const { note, run } = useFlipNote()
  const listId = useId()
  const [unfolded, setUnfolded] = useState(() => readFolds().includes(app.id))
  const many = app.parts.length > 1
  const state = appState(app)
  const busy = switches.busy === partKey(app.id)
  const open = sumOpen(app.cores.filter((c) => c.on).map((c) => c.open))
  // Files the last turn-off couldn't write, a core's or a type's, until they are written.
  const failed = app.cores.flatMap((core) => [
    ...(!core.on && core.lastChange && !core.lastChange.on ? core.lastChange.failed.map((f) => ({ key: core.id, kind: core as Pick<DocCore, 'id' | 'name' | 'description'>, f })) : []),
    ...(byType(core)
      ? core.types!.flatMap((t) => (!(core.on && t.on) && t.lastChange && !t.lastChange.on ? t.lastChange.failed.map((f) => ({ key: `${core.id}-${t.id}`, kind: { id: t.id, name: t.name, description: '' }, f })) : []))
      : []),
  ])
  // The owner's own setting among them: nobody else can turn all of it.
  const ownerOnly = canChange && !owner && app.parts.some((p) => p.boardFiles)
  const locked = !canChange || ownerOnly

  const flip = async (): Promise<void> => {
    const on = state === 'mixed' ? await askWhich(app) : !state
    if (on === null) return
    // Turning Boards off leaves how their files open as it is.
    const parts = on ? app.parts : app.parts.filter((p) => !p.boardFiles)
    const { ok, fail } = words(app.name, on)
    await run(() => switches.setParts(app, parts, on, partKey(app.id)), ok, fail)
  }

  const name = <span className="type-row text-[var(--color-text-primary)]">{app.name}</span>
  return (
    <div data-settings-id={`multiplayer.${app.id}`} data-testid={`multiplayer-app-${app.id}`}>
      <div className="px-4 py-3">
        <div className="flex flex-wrap items-center justify-between gap-x-6 gap-y-1">
          <div className="flex min-w-0 flex-1 items-center gap-3">
            <span className="flex flex-shrink-0 text-[var(--color-text-secondary)]"><AppGlyph icon={app.icon} /></span>
            <div className="min-w-0">
              {many ? (
                <button
                  type="button"
                  data-k2-focus=""
                  className="no-drag -mx-1 inline-flex cursor-pointer items-center gap-1.5 rounded-[var(--radius-field)] px-1 text-left"
                  aria-expanded={unfolded}
                  aria-controls={listId}
                  onClick={() => {
                    keepFold(app.id, !unfolded)
                    setUnfolded(!unfolded)
                  }}
                >
                  {name}
                  <span className="flex text-[var(--color-text-secondary)]">{unfolded ? <ChevronDownIcon size={12} /> : <ChevronRightIcon size={12} />}</span>
                </button>
              ) : (
                name
              )}
              <div className={SETTING_ROW_HINT}>{many ? countLine(app) : app.line}</div>
              {app.oneSwitch ? <div className={SETTING_ROW_HINT}>{ONE_SWITCH_LINE}</div> : null}
              {ownerOnly ? <div className={SETTING_ROW_HINT}>{OWNER_ONLY_LINE}</div> : null}
            </div>
          </div>
          <End extensions={many ? [] : app.parts[0].extensions} busy={busy}>
            <Toggle checked={state} onChange={() => void flip()} aria-label={app.name} aria-busy={busy || undefined} disabled={locked || switches.busy !== null} />
          </End>
        </div>
        {open.files > 0 ? <div className="type-hint mt-1 pl-7 text-[var(--color-text-primary)]" data-testid={`multiplayer-open-${app.id}`}>{openNowLine(open)}</div> : null}
        {failed.map(({ key, kind, f }) => (
          <div key={`${key} ${f.path}`} className="type-hint mt-1 max-w-[75ch] pl-7 leading-relaxed text-[var(--color-status-warn-text)]" data-testid={`multiplayer-failed-${key}`}>
            {failedWriteBackLine(kind, f)}
          </div>
        ))}
        {note ? <div className="mt-2 pl-7"><ActionNote note={note} testId={`multiplayer-note-${app.id}`} /></div> : null}
      </div>
      {many ? (
        <div id={listId} role="group" aria-label={app.name} hidden={!unfolded} className="pl-11">
          <div className="divide-y divide-[var(--color-border)] border-t border-[var(--color-border)]">
          {unfolded ? app.parts.map((p) => <PartRow key={partKey(app.id, p)} app={app} part={p} switches={switches} locked={!canChange || (!!p.boardFiles && !owner)} ownerOnly={canChange && !!p.boardFiles && !owner} />) : null}
          </div>
        </div>
      ) : null}
    </div>
  )
}

export function MultiplayerApps({ groups, data, switches }: { groups: readonly AppGroup[]; data: DocCores; switches: DocCoreSwitches }): React.JSX.Element {
  // Only a server that knows its owner's settings says who the owner is.
  const owner = data.saves ? data.saves.canChange : data.canChange
  return (
    <>
      {groups.map((g) => (
        <SettingsGroup key={g.id} title={g.title} hint={g.hint} card testId={`multiplayer-group-${g.id}`}>
          {g.apps.map((app) => (
            <AppRow key={app.id} app={app} switches={switches} canChange={data.canChange} owner={owner} />
          ))}
        </SettingsGroup>
      ))}
    </>
  )
}
