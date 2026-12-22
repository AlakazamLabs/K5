import { useCallback, useEffect, useMemo, useState } from 'react'
import { floatMaterial } from '@/components/ui/float-material'
import { useConnectHostStore } from '@/stores/connect-host'
import { useKeepAwakeStore, type KeepAwakeTarget } from '@/stores/keep-awake'
import {
  KEEP_AWAKE_MODES,
  keepAwakeTone,
  type KeepAwakeMode,
  type KeepAwakeStatus,
  type KeepAwakeTone,
} from '@/lib/keep-awake'
import { Button, Checkbox, Radio, Spinner } from '@/components/ui'
import {
  keepAwakeMayChange,
  roomServerState,
  usePoolHostStatus,
  useTopBarScope,
} from '@/components/TopBar/top-bar-scope'
import { useAnchoredMenu } from '@/hooks/useAnchoredMenu'
import {
  CheckIcon,
  MugIcon,
  TOP_BAR_ICON_ACTIVE_CLASS,
  TOP_BAR_ICON_REST_CLASS,
  type MugFill,
} from '@/components/icons/K2Icons'
import { PRODUCT_NAME } from '@/lib/brand'
import { useNavServerName } from '@/components/TopBar/nav-server-name'
import { useTip } from '@/lib/tip'
import { usePageViewStore } from '@/stores/page-view'
import { scopeForHost } from '@/kessel/server-scope'
import { LOCAL_HOME_HOST } from '@/lib/host-key'
import { isWebClient } from '@/lib/is-web'
import { isMacPlatform } from '@/lib/desktop-chrome'
import type { TopBarTarget } from '@/components/TopBar/top-bar-scope'

/** While Keep awake is on, re-read the daemon's truth this often (agents
 *  start and stop, the power source changes). Off: no polling. */
const POLL_MS = 15_000

/** Off rests in the top-bar icon colour; on (any mode but Off, armed or
 *  holding) is the brighter active colour, like the active page tab
 *. A problem stays in the error colour. */
export const TONE_CLASS: Record<KeepAwakeTone, string> = {
  off: TOP_BAR_ICON_REST_CLASS,
  armed: TOP_BAR_ICON_ACTIVE_CLASS,
  held: TOP_BAR_ICON_ACTIVE_CLASS,
  warn: 'text-[var(--color-status-error-soft)] hover:bg-[var(--color-bg-elevated)] hover:text-[var(--color-status-error-bright)]',
}

/** Fill shows the mode: Off is empty, While agents are working is half
 *  full, Always is full to the rim. */
const MUG_FILL: Record<KeepAwakeMode, MugFill> = {
  off: 'none',
  working: 'half',
  always: 'full',
}

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const noDrag = { WebkitAppRegion: 'no-drag' } as any

/** The line under "Also with the lid closed": plainly what holds and what
 *  does not. Needing setup, it says only what Set up does (the status above
 *  already says the lid will still sleep); who else can set it up comes from
 *  the daemon. */
function lidClosedNote(s: KeepAwakeStatus, needsSetup: boolean): string {
  if (!s.lidClosed) return 'Off: Keep awake holds with the lid open only. Lid closed will still sleep.'
  if (needsSetup && s.canSetUp) return 'Not set up yet. Set up installs a small helper. macOS asks once for your password.'
  if (needsSetup) return `Not set up yet. ${s.lidSetupDetail}`.trim()
  if (s.lidSetup === 'unavailable') return `Lid closed will still sleep: ${s.lidSetupDetail}`
  return 'Works while Keep awake is on.'
}

/**
 * Heartbeat S6 — Keep awake, next to the timer. The daemon owns the mode
 * (Off / While agents are working / Always) and reports what it really
 * holds; this button shows the daemon's label and sends the gesture.
 * Hidden until the server answers, so an older server shows nothing.
 *
 * 0.43.2 Z17: with a remote Home room focused, it shows and changes THAT
 * server's Keep awake (the machine running the room's agent), through the
 * room's scope. From a room only an Admin or Owner there may change it
 * (Q3); a view-only room is read-only. An offline room, one that needs a
 * sign-in, or a server before 0.43.0 shows "unknown" or "not available",
 * never the window server's mode (Z19, Z35).
 */
export default function KeepAwakeButton(): React.JSX.Element | null {
  const tip = useTip()
  const followed = useTopBarScope()
  const page = usePageViewStore((s) => s.page)
  const remote = useConnectHostStore((s) => s.activeHost !== 'local')
  // On Home, Keep awake is the computer in front of you, even while the
  // window is on another server; a focused remote Home room still shows
  // its own server. This computer's daemon is reached on its own scope.
  const thisComputer =
    page === 'home' && remote && !isWebClient() && !(followed.room !== null && followed.scope.isRemote)
  const target = useMemo<TopBarTarget>(
    () =>
      thisComputer
        ? { room: null, scope: scopeForHost(LOCAL_HOME_HOST), key: LOCAL_HOME_HOST, label: null, isWindowServer: false }
        : followed,
    [thisComputer, followed],
  )
  const here = isMacPlatform() ? 'this Mac' : 'this computer'
  const roomLabel = target.label
  // The Home | Server bar (switch off by default) always names the server.
  const navServerName = useNavServerName(roomLabel)
  const serverName = thisComputer ? here : navServerName
  const roomStatus = usePoolHostStatus(target.room ? target.key : null)
  const serverState = target.room ? roomServerState(roomStatus) : 'ok'
  const entry = useKeepAwakeStore((s) => s.entries[target.key])
  const hasEntry = entry !== undefined
  const status = entry?.status ?? null
  // Q3: the daemon's route floor is Admin, and its status says whether
  // THIS login may change it (`canChange`). A room also needs an Admin or
  // Owner role in the pool, and a usable (not view-only) room.
  const daemonAllows = status === null || status.canChange
  const mayChange = keepAwakeMayChange(target, roomStatus?.role ?? null) && daemonAllows
  const kaTarget = useMemo<KeepAwakeTarget>(
    () => ({ key: target.key, scope: target.scope, mayChange }),
    [target.key, target.scope, mayChange],
  )
  const busy = entry?.busy ?? false
  const error = entry?.error ?? null
  const settingUp = entry?.settingUp ?? false
  const setupResult = entry?.setupResult ?? null
  const unavailable = entry?.unavailable ?? false
  const loadEntry = useKeepAwakeStore((s) => s.load)
  const setModeOf = useKeepAwakeStore((s) => s.setMode)
  const setLidClosedOf = useKeepAwakeStore((s) => s.setLidClosed)
  const setUpOf = useKeepAwakeStore((s) => s.setUp)
  const setOnBatteryOf = useKeepAwakeStore((s) => s.setOnBattery)
  const clearSetupResult = useKeepAwakeStore((s) => s.clearSetupResult)
  const [open, setOpen] = useState(false)
  const close = useCallback(() => setOpen(false), [])
  // A Set up's outcome is for the menu it happened in: closing forgets it.
  useEffect(() => {
    if (!open) clearSetupResult(target.key)
  }, [open, clearSetupResult, target.key])
  // The menu floats on the app's popover layer (portalled to <body>), so the
  // top bar's frosted capsule can't trap it under the tiles. The hook closes
  // it on an outside click or Escape and claims its box over a Browser page.
  // Only while the button shows (an older server, or one whose entry was
  // dropped, shows nothing).
  // No daemon on this computer (Home): the menu still opens, to say so.
  const notRunning = thisComputer && status === null && error !== null
  const shown = (roomLabel !== null && (serverState !== 'ok' || unavailable)) || status !== null || notRunning
  const menu = useAnchoredMenu<HTMLDivElement>({
    open: open && shown,
    onClose: close,
    width: 'min',
    minWidth: 280,
    align: 'end',
    gap: 4,
    tabOrder: true,
  })
  const rootRef = menu.anchorRef
  const popover = (children: React.ReactNode): React.ReactNode =>
    menu.portal(
      <div
        ref={menu.menuRef}
        role="dialog"
        aria-label="Keep awake"
        data-testid="keep-awake-menu"
        {...floatMaterial('popover')} className="w-[280px] border border-[var(--color-border)] bg-[var(--color-bg)] px-3 py-2 shadow-lg"
        style={{ ...menu.style, ...noDrag }}
      >
        {children}
      </div>,
    )

  // Only the shown server is read and polled (Z17). An offline room, one
  // that needs a sign-in, or a server without power routes (Z35) is never
  // asked.
  const load = useCallback(() => loadEntry(kaTarget), [loadEntry, kaTarget])

  // Load the shown server's entry when it has none: on mount, when the
  // focused room changes, after a top-switcher change dropped the window's
  // entry (Z11), and when a room's server comes back.
  useEffect(() => {
    if (hasEntry || serverState !== 'ok') return
    void load()
  }, [hasEntry, serverState, load])

  const polling = serverState === 'ok' && !unavailable && (open || (status !== null && status.mode !== 'off'))
  useEffect(() => {
    if (!polling) return
    const id = setInterval(() => void load(), POLL_MS)
    return () => clearInterval(id)
  }, [polling, load])

  if (roomLabel !== null && (serverState !== 'ok' || unavailable)) {
    const title = unavailable ? `Keep awake: not available on ${roomLabel}` : `Keep awake on ${roomLabel}: unknown`
    const body = unavailable
      ? `Not available on ${roomLabel}. It runs a ${PRODUCT_NAME} from before Keep awake (0.43.0).`
      : serverState === 'offline'
        ? `${roomLabel} is offline, so its Keep awake is unknown.`
        : `Sign in to ${roomLabel} to see its Keep awake.`
    return (
      <div className="relative ml-0.5 flex items-center no-drag" ref={rootRef}>
        <button
          type="button"
          aria-label={title}
          title={tip(title)}
          aria-expanded={open}
          aria-haspopup="dialog"
          data-testid="keep-awake"
          data-tour="topbar-keep-awake"
          data-state={unavailable ? 'unavailable' : 'unknown'}
          data-tone="off"
          className={`flex h-6 w-5 items-center justify-center transition-colors ${TONE_CLASS.off}`}
          style={noDrag}
          onClick={() => setOpen((was) => !was)}
        >
          <MugIcon fill="none" className="flex-shrink-0" />
        </button>
        {open &&
          popover(
            <>
              <header className="text-[12px] font-semibold text-[var(--color-text-primary)]">Keep awake</header>
              <p data-testid="keep-awake-unknown" className="mt-1 text-[11px] text-[var(--color-text-muted)]">
                {body}
              </p>
            </>,
          )}
      </div>
    )
  }

  // This computer runs no daemon (or it does not answer): say so, no controls.
  if (notRunning) {
    const title = `Keep awake: ${PRODUCT_NAME} isn't running on ${here}`
    return (
      <div className="relative ml-0.5 flex items-center no-drag" ref={rootRef}>
        <button
          type="button"
          aria-label={title}
          title={tip(title)}
          aria-expanded={open}
          aria-haspopup="dialog"
          data-testid="keep-awake"
          data-tour="topbar-keep-awake"
          data-state="not-running"
          data-tone="off"
          className={`flex h-6 w-5 items-center justify-center transition-colors ${TONE_CLASS.off}`}
          style={noDrag}
          onClick={() => {
            setOpen((was) => {
              if (!was) void load()
              return !was
            })
          }}
        >
          <MugIcon fill="none" className="flex-shrink-0" />
        </button>
        {open &&
          popover(
            <>
              <header className="text-[12px] font-semibold text-[var(--color-text-primary)]">Keep awake</header>
              <p data-testid="keep-awake-not-running" className="mt-1 text-[11px] text-[var(--color-text-muted)]">
                {PRODUCT_NAME} isn't running on {here} itself, so it can't be kept awake from here.
              </p>
            </>,
          )}
      </div>
    )
  }

  if (!status) return null

  // A read-only caller never sends, even if a disabled control still fires
  // (jsdom does; the daemon would answer 403 anyway).
  const setMode = (mode: KeepAwakeMode): Promise<void> =>
    mayChange ? setModeOf(kaTarget, mode) : Promise.resolve()
  const setLidClosed = (on: boolean): Promise<void> =>
    mayChange ? setLidClosedOf(kaTarget, on) : Promise.resolve()
  const setUp = (): Promise<void> => (mayChange ? setUpOf(kaTarget) : Promise.resolve())
  const setOnBattery = (on: boolean): Promise<void> =>
    mayChange ? setOnBatteryOf(kaTarget, on) : Promise.resolve()
  const controlsDisabled = busy || !mayChange
  const readOnlyNote = mayChange
    ? null
    : target.room === null
      ? 'Only an Admin or Owner of this server can change Keep awake.'
      : target.room.readOnly
        ? `View only: ${roomLabel} runs an older ${PRODUCT_NAME}.`
        : `Only an Admin or Owner of ${roomLabel} can change this from here.`

  const tone = keepAwakeTone(status)
  const title = serverName ? `Keep awake on ${serverName}: ${status.label}` : `Keep awake: ${status.label}`
  const fill = MUG_FILL[status.mode]
  const lidNeedsSetup = status.lidClosed && status.lidSetup === 'needs_setup'
  const lidNote = lidClosedNote(status, lidNeedsSetup)

  return (
    <div className="relative ml-0.5 flex items-center no-drag" ref={rootRef}>
      <button
        type="button"
        aria-label={title}
        title={tip(title)}
        aria-expanded={open}
        aria-haspopup="dialog"
        data-testid="keep-awake"
        data-tour="topbar-keep-awake"
        data-state={status.state}
        data-tone={tone}
        className={`flex h-6 w-5 items-center justify-center transition-colors ${TONE_CLASS[tone]}`}
        style={noDrag}
        onClick={() => {
          setOpen((was) => {
            if (!was) void load()
            return !was
          })
        }}
      >
        {/* Icon style A3: Lucide `coffee`, squared. The liquid, in the
            accent colour, fills the mug to the mode's level. */}
        <MugIcon fill={fill} className="flex-shrink-0" />
      </button>
      {open &&
        popover(
          <>
            <header className="text-[12px] font-semibold text-[var(--color-text-primary)]">Keep awake</header>
            {target.room !== null ? (
              target.scope.isRemote ? (
                <p data-testid="keep-awake-whose" className="mt-1 text-[11px] text-[var(--color-text-muted)]">
                  This keeps {roomLabel} awake, not this computer.
                </p>
              ) : null
            ) : thisComputer ? (
              <p data-testid="keep-awake-whose" className="mt-1 text-[11px] text-[var(--color-text-muted)]">
                This keeps {here} awake.
              </p>
            ) : remote ? (
              <p className="mt-1 text-[11px] text-[var(--color-text-muted)]">
                This keeps the host awake, not this laptop.
              </p>
            ) : null}
            {readOnlyNote !== null ? (
              <p data-testid="keep-awake-read-only" className="mt-1 text-[11px] text-[var(--color-text-secondary)]">
                {readOnlyNote}
              </p>
            ) : null}
            <div role="radiogroup" aria-label="Keep awake mode" className="mt-2 flex flex-col">
              {KEEP_AWAKE_MODES.map((m) => (
                <label
                  key={m.mode}
                  className="flex cursor-pointer items-center gap-2 py-0.5 text-[12px] text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)]"
                >
                  <Radio
                    name="keep-awake-mode"
                    value={m.mode}
                    data-testid={`keep-awake-mode-${m.mode}`}
                    checked={status.mode === m.mode}
                    disabled={controlsDisabled}
                    onChange={() => void setMode(m.mode)}
                  />
                  {m.label}
                </label>
              ))}
            </div>
            <div className="mt-2 border-t border-[var(--color-border)] -mx-3 px-3 pt-2">
              <p data-testid="keep-awake-label" className="text-[12px] text-[var(--color-text-primary)]">
                {status.label}
              </p>
              <p data-testid="keep-awake-detail" className="mt-0.5 text-[11px] text-[var(--color-text-muted)]">
                {status.detail}
              </p>
              {status.message && status.message !== status.detail ? (
                <p data-testid="keep-awake-message" className="mt-1 text-[11px] text-[var(--color-text-secondary)]">
                  {status.message}
                </p>
              ) : null}
              {error ? (
                <p data-testid="keep-awake-error" className="mt-1 text-[11px] text-[var(--color-status-error-soft)]">
                  {error}
                </p>
              ) : null}
            </div>
            {status.lidSwitch ? (
              <div className="mt-2">
                <label className="flex items-start gap-2 text-[11px] text-[var(--color-text-secondary)]">
                  {/* Centred on the label's first line, however many it takes. */}
                  <span className="flex h-[1lh] items-center">
                    <Checkbox
                      data-testid="keep-awake-lid"
                      checked={status.lidClosed}
                      disabled={controlsDisabled}
                      onChange={(e) => void setLidClosed(e.currentTarget.checked)}
                    />
                  </span>
                  Also with the lid closed
                </label>
                <p data-testid="keep-awake-lid-note" className="mt-0.5 pl-[22px] text-[11px] text-[var(--color-text-muted)]">
                  {lidNote}
                </p>
                {/* Set up is an Admin at the host itself, so never from a room
                    (power/helper is not a room write). */}
                {/* Set up, and the outcome of the last one right under it. While
                    macOS shows its password prompt the button keeps its place,
                    its focus and its label's colour, and ignores presses. */}
                {lidNeedsSetup && status.canSetUp && target.room === null ? (
                  <Button
                    variant="quiet"
                    size="sm"
                    data-testid="keep-awake-setup"
                    disabled={busy && !settingUp}
                    aria-disabled={settingUp || undefined}
                    aria-busy={settingUp || undefined}
                    className={`mt-1.5 ml-[22px] inline-flex items-center gap-1.5${settingUp ? ' pointer-events-none' : ''}`}
                    onClick={() => {
                      if (!settingUp) void setUp()
                    }}
                  >
                    {settingUp ? (
                      <>
                        <Spinner />
                        Waiting for password…
                      </>
                    ) : (
                      'Set up'
                    )}
                  </Button>
                ) : null}
                {settingUp ? (
                  <p data-testid="keep-awake-setup-hint" className="mt-1 pl-[22px] text-[11px] text-[var(--color-text-muted)]">
                    macOS shows it in a separate window.
                  </p>
                ) : setupResult?.kind === 'declined' ? (
                  <p data-testid="keep-awake-setup-result" data-result="declined" role="status" className="mt-1 pl-[22px] text-[11px] text-[var(--color-text-secondary)]">
                    You cancelled the password prompt. Press Set up to try again.
                  </p>
                ) : setupResult?.kind === 'failed' ? (
                  <div data-testid="keep-awake-setup-result" data-result="failed" role="status" className="mt-1 pl-[22px] text-[11px]">
                    <p className="text-[var(--color-status-error-text)]">
                      Set up didn't finish. Press Set up to try again.
                    </p>
                    {setupResult.reason ? (
                      <p data-testid="keep-awake-setup-reason" className="mt-0.5 text-[var(--color-text-muted)]">
                        {setupResult.reason}
                      </p>
                    ) : null}
                  </div>
                ) : setupResult?.kind === 'done' ? (
                  <p data-testid="keep-awake-setup-result" data-result="done" role="status" className="mt-1 flex items-center gap-1.5 pl-[22px] text-[11px] text-[var(--color-text-secondary)]">
                    <span className="text-[var(--color-status-ok-soft)]">
                      <CheckIcon size={12} />
                    </span>
                    Lid closed is set up.
                  </p>
                ) : null}
              </div>
            ) : null}
            {status.platform === 'macos' ? (
              <label className="mt-2 flex items-start gap-2 text-[11px] text-[var(--color-text-secondary)]">
                <span className="flex h-[1lh] items-center">
                  <Checkbox
                    data-testid="keep-awake-battery"
                    checked={status.alsoOnBattery}
                    disabled={controlsDisabled}
                    onChange={(e) => void setOnBattery(e.currentTarget.checked)}
                  />
                </span>
                <span>Also on battery (lid closed, down to {status.batteryFloorPercent}%)</span>
              </label>
            ) : null}
          </>,
        )}
    </div>
  )
}
