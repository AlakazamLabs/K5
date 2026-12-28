// The "Needs you" window: opened from the top bar's triangle. On the left the
// agents whose terminal waits for this person (needs-you-rows.ts keeps the
// order and "Answered"); on the right the one picked, in the Projects page's
// own agent view (AgentTileFrame), flush, opening on its Terminal. A sidecar
// or a heartbeat that asks: that session's terminal, and the bar says
// "website · reviewer". Thread, Chatter and Heartbeats are there for reading:
// no message box anywhere in the window, none of the Thread's own sends.
//
//   - The whole window belongs to the login it was opened for (the store
//     takes it as it opens); another one, another server, or the app
//     mounting anew closes it, and nothing of the first stays mounted.
//   - This window's own server's agents are shown here. Another server's say
//     so and, where Home has its row, offer "Open agent".
//   - The gate (`useGate`, the one place that decides): a key pressed for
//     something else must never reach a terminal with an open question,
//     where Enter means "yes, run it". Shut, the terminal is a picture
//     (TerminalPane `pictureWhenShut`: inert under a clear layer); open, it
//     takes input (`takesInput`). It opens only for the exact thing the
//     person chose (this login, agent, asking session, the Terminal view,
//     this question), by a click on its row, the triangle clicked (the first
//     agent), Terminal clicked in the view picker, a plain click on the
//     picture, or Enter on its row let go after a pause with no Enter. Never
//     by itself: opened from the keyboard, the next agent moving up, the
//     asking session changing. Anything of the choice changing shuts it;
//     the app losing focus or being hidden shuts it until it comes back to
//     the same question. Every opening waits a moment first, and every Enter
//     in that moment makes it wait again; then the picture goes, then the
//     cursor goes into the terminal.
//   - Esc in an open terminal is the agent's (questions often want it); Esc
//     anywhere else, the × and a press outside close the window. Focus goes
//     back to where it was.
//   - Narrow: the list, then the agent with a way back.
//
// Nothing here is saved.

import { useCallback, useEffect, useLayoutEffect, useMemo, useReducer, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { Button, DialogCloseButton, DialogFrame, DialogScrim } from '@/components/ui'
import { CountTag } from '@/components/ui/CountTag'
import { ScrollEdgeFrame } from '@/components/ui/ScrollEdgeFade'
import { StatusGlyph } from '@/components/AgentStatus/StatusGlyphs'
import { AgentRowButton, NavRowDivider } from '@/components/Sidebar/Sidebar'
import ProjectAvatar from '@/components/Sidebar/ProjectAvatar'
import { MachineChip } from '@/components/Home/MachineChip'
import { BackButton } from '@/components/Settings/settings-drill'
import { PrimaryRoom } from '@/components/Room/PrimaryRoom'
import { FrontWindowContext, PageLiveContext, TabVisibilityContext } from '@/contexts/TabVisibilityContext'
import { AgentTileFrame } from '@/components/Projects/AgentTileFrame'
import { PHASE_CHECKING } from '@/components/Projects/DashboardAgentTile'
import { TileState } from '@/components/Projects/TileState'
import type { TileView } from '@/components/Projects/tile-view'
import type { ProjectGroupMemberInfo } from '@/components/Projects/projects-api'
import { openRowOnHome } from '@/components/Projects/open-agent-on-home'
import { useStalledAgents, type StalledAgent } from '@/lib/needs-you/stalled-agents'
import { useConnectHostStore } from '@/stores/connect-host'
import { useProjectsStore } from '@/stores/projects'
import { useSettingsStore } from '@/stores/settings'
import { activeHomeHostKey } from '@/lib/home-address'
import { connectedLogin, connectedLoginHeld } from '@/lib/connected-login'
import { LOCAL_SCOPE_LABEL } from '@/kessel/server-scope'
import { openOnAgentsPage } from '@/lib/page-selection'
import { cssViewport } from '@/lib/app-zoom'
import { terminalStandsDown } from '@/kessel-term/terminal-focus'
import { daemonCliGet } from '@/lib/daemon-cli'
import { useActivity } from '@/stores/activity'
import { useRoom } from '@/components/Room/RoomContext'
import { attachSessionRoster, useSessionRoster, type RosterRow } from '@/stores/session-roster'
import { afterPick, firstRows, nextRows, waitedShort, waitedWords, waitWords, type NeedsYouRow } from './needs-you-rows'
import {
  clearNotOpenedFor,
  closeNeedsYou,
  markNotOpened,
  notOpenedKey,
  useNeedsYouHost,
  useNeedsYouWindowStore,
} from './needs-you-window-store'
import './needs-you.css'

/** Narrower than this (CSS px), the list and the agent take turns. */
export const NEEDS_YOU_NARROW_PX = 960

/** How long the gate waits after it opens before the terminal takes input,
 *  by what opened it (and every Enter meanwhile starts the wait again):
 *    - a click (a row, the triangle, Terminal in the picker, the picture):
 *      long enough that an Enter already on its way is dropped, short
 *      enough that a click and then "1" isn't;
 *    - an Enter let go in the list, a new question in the same session, the
 *      app coming back into focus: long enough that a second Enter (a double
 *      press, a key held) never answers what the person hasn't seen. */
export const MOUSE_PAUSE_MS = 180
export const KEY_PAUSE_MS = 500
/** "Not opened for you" counts only when the server says so twice, this
 *  far apart (a restart or a session just starting says it once). */
export const NOT_OPENED_RECHECK_MS = 3000
/** A press on the picture that moved further than this is a drag, not a click. */
const CLICK_SLOP_PX = 4

/** The window, while it is open, for the login it was opened for. */
export function NeedsYouWindow(): React.JSX.Element | null {
  useNeedsYouHost()
  const open = useNeedsYouWindowStore((s) => s.open)
  const openedFor = useNeedsYouWindowStore((s) => s.openedFor)
  const who = useConnectHostStore((s) => {
    const login = connectedLogin(s)
    return login ? `${login}\n${s.sessionEpoch}` : null
  })
  const mine = open && who !== null && openedFor === who
  useEffect(() => {
    if (open && !mine) closeNeedsYou()
  }, [open, mine])
  return mine && who ? <NeedsYouDialog key={who} login={who} /> : null
}

/** This window's server: its key and its name. */
function useWindowServer(): { hostKey: string; label: string } {
  const hostKey = useConnectHostStore((s) => activeHomeHostKey(s.activeHost))
  const label = useConnectHostStore((s) => (s.activeHost === 'local' ? LOCAL_SCOPE_LABEL : s.activeHost.label || s.activeHost.hostname))
  return { hostKey, label }
}

/** Does its server still list the agent for this login? This window's
 *  server: its project list, with a login held. Another server: not known
 *  here, so it goes rather than claim "Answered". */
function useListed(windowKey: string): (agent: StalledAgent) => boolean {
  const projects = useProjectsStore((s) => s.projects)
  const held = useConnectHostStore(connectedLoginHeld)
  return useCallback(
    (agent: StalledAgent) => held && agent.hostKey === windowKey && projects.some((p) => p.id === agent.projectId),
    [held, windowKey, projects],
  )
}

function useNarrow(): boolean {
  const [narrow, setNarrow] = useState(() => cssViewport().width < NEEDS_YOU_NARROW_PX)
  useEffect(() => {
    const on = (): void => setNarrow(cssViewport().width < NEEDS_YOU_NARROW_PX)
    window.addEventListener('resize', on)
    return () => window.removeEventListener('resize', on)
  }, [])
  return narrow
}

const esc = (key: string): string => key.replace(/["\\]/g, '\\$&')

/** What the gate opens for: the login, the agent, the asking session and
 *  the view. */
function choiceOf(login: string, agent: StalledAgent, view: TileView): string {
  return `${login}\n${agent.key}\n${agent.session?.agentName ?? ''}\n${view}`
}


function NeedsYouDialog({ login }: { login: string }): React.JSX.Element {
  const live = useStalledAgents()
  const server = useWindowServer()
  const listed = useListed(server.hostKey)
  const notOpened = useNeedsYouWindowStore((s) => s.notOpened)
  const cantOpen = useCallback((a: StalledAgent) => notOpened.has(notOpenedKey(login, a.key, a.since)), [notOpened, login])
  const [rows, setRows] = useState<NeedsYouRow[]>(() => firstRows(live))
  const [selected, setSelected] = useState<string | null>(() => live[0]?.key ?? null)
  const [side, setSide] = useState<'list' | 'agent'>('list')
  const [viewOf, setViewOf] = useState<{ key: string | null; view: TileView }>({ key: null, view: 'terminal' })
  const narrow = useNarrow()
  const openedBy = useNeedsYouWindowStore((s) => s.by)
  const listRef = useRef<HTMLDivElement>(null)

  // The list changed: answered rows stay while selected, new ones join at the end.
  useLayoutEffect(() => {
    setRows((prev) => nextRows(prev, live, selected, listed))
  }, [live, selected, listed])

  const current = rows.find((r) => r.agent.key === selected) ?? null
  const view: TileView = viewOf.key === selected ? viewOf.view : 'terminal'
  const showList = !narrow || side === 'list'
  const showAgent = !narrow || side === 'agent'
  const waiting = rows.reduce((n, r) => n + (r.answered || cantOpen(r.agent) ? 0 : 1), 0)
  const ownShown = current !== null && current.agent.hostKey === server.hostKey && current.agent.path !== null && showAgent
  const choice = ownShown && current ? choiceOf(login, current.agent, view) : null
  const question = current ? questionOf(current) : ''
  const gate = useGate(choice, question)

  const rowButton = useCallback(
    (key: string): HTMLElement | null => listRef.current?.querySelector<HTMLElement>(`[data-ny-row="${esc(key)}"] button`) ?? null,
    [],
  )
  /** A move the person didn't make: the cursor to that row (if it was in
   *  the agent's side or nowhere), never into a terminal. */
  const toRow = useCallback(
    (key: string): void => {
      const go = (): void => {
        const a = document.activeElement
        const loose = !a || a === document.body || a.matches('[data-dialog-box]') || a.closest('[data-ny-agent]') !== null
        if (loose) (rowButton(key) ?? windowBox())?.focus({ preventScroll: true })
      }
      go()
      requestAnimationFrame(go)
    },
    [rowButton],
  )

  // The row picked went (access or login gone): the next one in its place.
  const prevRows = useRef(rows)
  useLayoutEffect(() => {
    const before = prevRows.current
    prevRows.current = rows
    if (selected && rows.some((r) => r.agent.key === selected)) return
    const at = selected ? before.findIndex((r) => r.agent.key === selected) : 0
    const next = rows[Math.min(Math.max(at, 0), rows.length - 1)]
    const key = next?.agent.key ?? null
    if (key === selected) return
    setSelected(key)
    if (key) toRow(key)
  }, [rows, selected, toRow])

  // The session that asks changed under the same agent: its terminal is
  // swapped (the gate shut with it), the cursor goes to the row.
  const asking = current?.agent.session?.agentName ?? null
  const lastAsking = useRef<{ key: string | null; asking: string | null }>({ key: selected, asking })
  useLayoutEffect(() => {
    const prev = lastAsking.current
    lastAsking.current = { key: selected, asking }
    if (selected && prev.key === selected && prev.asking !== asking) toRow(selected)
  }, [selected, asking, toRow])

  // Narrow, the agent shown went and nobody is left: back to the list.
  useEffect(() => {
    if (narrow && side === 'agent' && !current) setSide('list')
  }, [narrow, side, current])

  /** The person chose `row`'s terminal: the gate opens for it after its
   *  pause, and the cursor goes into the terminal then. */
  const chooseTerminal = (row: NeedsYouRow, pause: number): void => {
    if (row.agent.hostKey !== server.hostKey || !row.agent.path) return
    gate.open(choiceOf(login, row.agent, 'terminal'), questionOf(row), pause)
  }

  /** A row picked: by a click or a let-go Enter the gate opens for it; by
   *  Space it is only selected. */
  const pick = (key: string, how: 'click' | 'enter' | 'space'): void => {
    const row = rows.find((r) => r.agent.key === key)
    if (!row) return
    setSelected(key)
    setRows((prev) => afterPick(prev, key))
    setViewOf({ key, view: 'terminal' })
    setSide('agent')
    if (how !== 'space') chooseTerminal(row, how === 'click' ? MOUSE_PAUSE_MS : KEY_PAUSE_MS)
  }

  // Opened with the pointer, wide: the first agent, as chosen.
  const firstChoice = useRef(openedBy === 'pointer' && !narrow ? (rows[0] ?? null) : null)
  useEffect(() => {
    const first = firstChoice.current
    firstChoice.current = null
    if (first) chooseTerminal(first, MOUSE_PAUSE_MS)
    // Once, on opening.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])
  // Opened from the keyboard: the cursor on the first row, held there
  // against the window's own first focus.
  useEffect(() => {
    if (openedBy !== 'keyboard' || !rows[0]) return
    const key = rows[0].agent.key
    const hold = (e: FocusEvent): void => {
      const t = e.target
      if (t === document.body || (t instanceof Element && t.matches('[data-dialog-box]'))) rowButton(key)?.focus({ preventScroll: true })
    }
    rowButton(key)?.focus({ preventScroll: true })
    const f = requestAnimationFrame(() => rowButton(key)?.focus({ preventScroll: true }))
    document.addEventListener('focusin', hold, true)
    const done = window.setTimeout(() => document.removeEventListener('focusin', hold, true), 600)
    return () => {
      cancelAnimationFrame(f)
      window.clearTimeout(done)
      document.removeEventListener('focusin', hold, true)
    }
    // Once, on opening.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  // The picture (a shut terminal) clicked: a plain left click, pressed and
  // let go on it, not moved, a single one, with nothing of the choice or
  // the question changed between press and release, opens the gate.
  // Terminal in the view picker: only by its own click (one with a press).
  const latest = useRef({ choice, question, gate, selected })
  latest.current = { choice, question, gate, selected }
  useEffect(() => {
    let press: { layer: Element; x: number; y: number; choice: string | null; question: string } | null = null
    const plain = (e: MouseEvent): boolean => e.button === 0 && !e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey
    const layerOf = (t: EventTarget | null): Element | null =>
      t instanceof Element ? t.closest('[data-ny-agent] [data-terminal-shut-layer]') : null
    const onDown = (e: PointerEvent): void => {
      const layer = layerOf(e.target)
      press = layer && plain(e) ? { layer, x: e.clientX, y: e.clientY, choice: latest.current.choice, question: latest.current.question } : null
    }
    const onClick = (e: MouseEvent): void => {
      const was = press
      press = null
      if (!was || layerOf(e.target) !== was.layer || e.detail !== 1 || !plain(e)) return
      if (Math.hypot(e.clientX - was.x, e.clientY - was.y) > CLICK_SLOP_PX) return
      const l = latest.current
      if (!l.choice || !l.choice.endsWith('\nterminal') || l.choice !== was.choice || l.question !== was.question) return
      l.gate.open(l.choice, l.question, MOUSE_PAUSE_MS)
    }
    // A terminal behind the window (the page's own) never holds the cursor
    // while it is open (the pane's own rule stops it; this is the second
    // net): back to the selected row, once the focus that brought it there
    // has finished.
    const onFocusIn = (e: FocusEvent): void => {
      const t = e.target
      if (!(t instanceof Element) || !t.closest('[data-terminal-container]') || t.closest('[data-ny-window]')) return
      queueMicrotask(() => {
        const a = document.activeElement
        if (!a?.closest('[data-terminal-container]') || a.closest('[data-ny-window]')) return
        const sel = latest.current.selected
        ;((sel ? rowButton(sel) : null) ?? windowBox())?.focus({ preventScroll: true })
      })
    }
    // The picture has no menu (not the terminal's, not the page's).
    const onMenu = (e: MouseEvent): void => {
      if (layerOf(e.target)) e.preventDefault()
    }
    document.addEventListener('contextmenu', onMenu, true)
    document.addEventListener('pointerdown', onDown, true)
    document.addEventListener('click', onClick)
    document.addEventListener('focusin', onFocusIn, true)
    return () => {
      document.removeEventListener('contextmenu', onMenu, true)
      document.removeEventListener('pointerdown', onDown, true)
      document.removeEventListener('click', onClick)
      document.removeEventListener('focusin', onFocusIn, true)
    }
  }, [rowButton])

  // The picker says itself how it was used (its capsule or its folded menu):
  // only Terminal clicked opens the gate.
  const onView = (next: TileView, how?: 'pointer' | 'keyboard'): void => {
    if (!current) return
    setViewOf({ key: current.agent.key, view: next })
    if (next === 'terminal' && how === 'pointer') chooseTerminal(current, MOUSE_PAUSE_MS)
  }

  // Enter on a row: chosen when it is let go, on the row it went down on,
  // if nothing of the choice changed meanwhile, never a held one, never with
  // a modifier or mid-composition, and only after a pause with no Enter at
  // all: Enter pressed again and again (meant for the question before, the
  // cursor moved to a row under it) chooses nothing.
  const enterOn = useRef<{ key: string; choice: string; question: string } | null>(null)
  // Opened from the keyboard: that Enter counts (a second one right after
  // it is Enter again and again, and chooses nothing).
  const lastEnter = useRef(openedBy === 'keyboard' ? performance.now() : Number.NEGATIVE_INFINITY)
  const enterBefore = useRef(Number.NEGATIVE_INFINITY)
  useEffect(() => {
    const note = (e: KeyboardEvent): void => {
      if (e.key !== 'Enter') return
      enterBefore.current = lastEnter.current
      lastEnter.current = performance.now()
    }
    const drop = (): void => {
      enterOn.current = null
    }
    window.addEventListener('keydown', note, true)
    window.addEventListener('blur', drop)
    return () => {
      window.removeEventListener('keydown', note, true)
      window.removeEventListener('blur', drop)
    }
  }, [])
  const rowKeyOf = (t: EventTarget | null): string | null =>
    t instanceof Element ? (t.closest<HTMLElement>('[data-ny-row]')?.dataset.nyRow ?? null) : null
  const onListKey = (e: React.KeyboardEvent): void => {
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp' && e.key !== 'Enter') return
    if (e.metaKey || e.ctrlKey || e.altKey || e.shiftKey || e.nativeEvent.isComposing) return
    e.preventDefault()
    if (e.key === 'Enter') {
      // The capture listener above has noted this one already: the pause
      // is the time since the one before it.
      const quiet = performance.now() - enterBefore.current >= KEY_PAUSE_MS
      const key = rowKeyOf(e.target)
      const row = key ? rows.find((r) => r.agent.key === key) : null
      enterOn.current =
        !e.repeat && quiet && row ? { key: row.agent.key, choice: choiceOf(login, row.agent, 'terminal'), question: questionOf(row) } : null
      return
    }
    // From the row the cursor is on (Tab may have moved it off the selected one).
    const from = rowKeyOf(e.target) ?? selected
    const at = rows.findIndex((r) => r.agent.key === from)
    const next = rows[Math.min(Math.max(at + (e.key === 'ArrowDown' ? 1 : -1), 0), rows.length - 1)]
    if (!next) return
    setSelected(next.agent.key)
    setRows((prev) => afterPick(prev, next.agent.key))
    rowButton(next.agent.key)?.focus({ preventScroll: true })
    requestAnimationFrame(() => rowButton(next.agent.key)?.focus({ preventScroll: true }))
  }
  const onListKeyUp = (e: React.KeyboardEvent): void => {
    if (e.key !== 'Enter') return
    const down = enterOn.current
    enterOn.current = null
    if (!down || rowKeyOf(e.target) !== down.key) return
    const row = rows.find((r) => r.agent.key === down.key)
    if (!row || choiceOf(login, row.agent, 'terminal') !== down.choice || questionOf(row) !== down.question) return
    pick(down.key, 'enter')
  }

  // The window's own server's room: the rows and the agent view read from it.
  return createPortal(
    <PrimaryRoom>
      <DialogScrim data-drop-none="" />
      <DialogFrame
        role="dialog"
        aria-modal="true"
        aria-labelledby="ny-title"
        asked
        terminalEscape
        onCancel={closeNeedsYou}
        closeButton="inline"
        className="flex h-[min(47rem,calc(var(--k2-vh)-2.5rem))] w-[min(76rem,calc(var(--k2-vw)-2.5rem))] flex-col overflow-hidden"
        data-ny-window=""
        // A file dropped anywhere on the window goes nowhere: no question
        // about where to save it, nothing typed.
        data-drop-none=""
      >
        <div className="flex h-11 flex-none items-center gap-2 border-b border-[var(--color-border)] pl-[14px] pr-2" data-ny-header="">
          {narrow && side === 'agent' ? (
            <span className="-ml-2 flex">
              <BackButton label="Needs you" onBack={() => setSide('list')} data-ny-back="" />
            </span>
          ) : (
            <h2 id="ny-title" className="type-heading text-[var(--color-text-primary)]">
              Needs you
            </h2>
          )}
          {waiting > 0 && <CountTag count={waiting} label={`${waiting} waiting`} />}
          <span className="flex-1" />
          {current && showAgent && !cantOpen(current.agent) && <OpenAgent agent={current.agent} server={server} />}
          <DialogCloseButton onClick={closeNeedsYou} />
        </div>
        <div className="flex min-h-0 flex-1">
          {showList && (
            <div
              ref={listRef}
              data-ny-list=""
              data-ny-list-side={narrow ? undefined : ''}
              onKeyDown={onListKey}
              onKeyUp={onListKeyUp}
              className={`flex min-h-0 flex-col ${narrow ? 'min-w-0 flex-1' : 'w-[312px] flex-none border-r border-[var(--color-border)]'}`}
            >
              <ScrollEdgeFrame className="min-h-0 flex-1" scrollClassName="overflow-y-auto">
                {rows.map((r) => (
                  <div
                    data-nav-row=""
                    data-ny-row={r.agent.key}
                    data-ny-answered={r.answered ? '' : undefined}
                    data-ny-not-opened={!r.answered && cantOpen(r.agent) ? '' : undefined}
                    key={r.agent.key}
                  >
                    <Row
                      row={r}
                      cantOpen={cantOpen(r.agent)}
                      selected={!narrow && r.agent.key === selected}
                      server={server}
                      onPick={(how) => pick(r.agent.key, how)}
                    />
                    <NavRowDivider />
                  </div>
                ))}
                {waiting === 0 && (
                  <p role="status" className="px-4 py-3 type-hint text-[var(--color-text-secondary)]">
                    Nobody needs you now.
                  </p>
                )}
              </ScrollEdgeFrame>
            </div>
          )}
          {showAgent && current && (
            // Focusable, for the cursor to rest on while a choice waits out
            // its pause: keys there go nowhere (not a row's button, where
            // Enter or Space would be a new choice).
            <div className="flex min-w-0 flex-1 flex-col outline-none" data-ny-agent="" tabIndex={-1}>
              <AgentSide
                key={`${current.agent.key}|${current.agent.session?.agentName ?? ''}`}
                agent={current.agent}
                login={login}
                windowKey={server.hostKey}
                view={view}
                onView={onView}
                takesInput={gate.takesInput}
                held={gate.held}
                giving={gate.giving}
                standing={gate.standing}
                choices={gate.choices}
                hasAddress={current.agent.avatar.address !== null}
              />
            </div>
          )}
        </div>
      </DialogFrame>
    </PrimaryRoom>,
    document.body,
  )
}

/** The question a row stands for: the server's time, and how many times
 *  it came back to waiting (for servers that send no time). */
function questionOf(row: NeedsYouRow): string {
  return `${row.agent.since ?? ''}#${row.asked ?? 0}`
}

/** The agent's terminal's input, if it is there. */
function terminalField(): HTMLElement | null {
  const box = document.querySelector('[data-ny-agent] [data-terminal-container]')
  return box?.querySelector<HTMLElement>('textarea') ?? null
}

/** Where the cursor rests when no row can take it (narrow, the agent
 *  shown): the way back to the list, else the ×, else the window's own box. */
function windowBox(): HTMLElement | null {
  const win = document.querySelector<HTMLElement>('[data-ny-window]')
  return (
    win?.querySelector<HTMLElement>('[data-ny-back]') ??
    win?.querySelector<HTMLElement>('[data-ny-header] [data-k2-dialog-close-slot] button') ??
    win?.closest<HTMLElement>('[data-dialog-box]') ??
    null
  )
}

export interface Gate {
  /** The terminal shown takes input now (TerminalPane `takesInput`). */
  takesInput: boolean
  /** The person's choice still stands (it may be waiting out its pause or
   *  for the app's focus). */
  held: boolean
  /** The choice stands, whatever the question (TerminalPane `claimHeld`). */
  standing: boolean
  /** The cursor is on its way into the terminal after a choice. */
  giving: boolean
  /** The person's choices so far (TerminalPane `claimOn`). */
  choices: number
  /** The person chose `choice` at `question`: it opens after `pause`, and
   *  then the cursor goes into the terminal (once it is there), unless the
   *  person does something else first. */
  open: (choice: string, question: string, pause: number) => void
}

/** The one place that decides whether the terminal shown takes input, and
 *  the order of an opening: the pause, then the picture goes, then the
 *  cursor goes in. */
export function useGate(choice: string | null, question: string): Gate {
  const [leave, setLeave] = useState<{ choice: string; question: string } | null>(null)
  const leaveRef = useRef(leave)
  leaveRef.current = leave
  // The person's choices, counted: each one claims the session's size for
  // the window's terminal once it takes input (never a reopening by itself).
  const [choices, setChoices] = useState(0)
  const [until, setUntil] = useState(0)
  const untilRef = useRef(until)
  const [focused, setFocused] = useState(() => document.hasFocus() && document.visibilityState !== 'hidden')
  const focusedRef = useRef(focused)
  // Re-drawn when a pause should be over; a timer that fires early is
  // counted and set again.
  const [tick, wake] = useReducer((n: number) => n + 1, 0)
  const choiceRef = useRef(choice)
  choiceRef.current = choice
  // The wait now is one after a new question (any key restarts it), not one
  // after the person's own choice or the app coming back (Enter only).
  const anyKey = useRef(false)
  // Did the window's terminal hold the cursor when the gate last shut by
  // itself (a new question, the app away)? Shutting makes it a picture,
  // which drops the cursor; opening again by itself gives it back.
  const termHeld = useRef(false)
  useEffect(() => {
    const inTerminal = (t: EventTarget | null): boolean => t instanceof Element && t.closest('[data-ny-agent] [data-terminal-container]') !== null
    const onIn = (e: FocusEvent): void => {
      if (e.target === document.body) return
      termHeld.current = inTerminal(e.target)
    }
    // A press anywhere else (one that leaves the cursor on nothing, too) is
    // the person leaving the terminal.
    const onPress = (e: PointerEvent): void => {
      if (!inTerminal(e.target)) termHeld.current = false
    }
    document.addEventListener('focusin', onIn, true)
    document.addEventListener('pointerdown', onPress, true)
    return () => {
      document.removeEventListener('focusin', onIn, true)
      document.removeEventListener('pointerdown', onPress, true)
    }
  }, [])

  const pause = useCallback((ms: number): void => {
    const t = Math.max(untilRef.current, performance.now() + ms)
    untilRef.current = t
    setUntil(t)
  }, [])
  useEffect(() => {
    const ms = until - performance.now()
    if (ms <= 0) return
    const t = window.setTimeout(wake, ms + 1)
    return () => window.clearTimeout(t)
  }, [until, tick])
  // Anything of the choice changed: shut, for good.
  useLayoutEffect(() => {
    if (leave && leave.choice !== choice) setLeave(null)
  }, [leave, choice])
  // A new question in the same session: a pause, then open again if the
  // app has the focus; out of focus, shut for good.
  useLayoutEffect(() => {
    if (!leave || leave.choice !== choice || leave.question === question) return
    if (focusedRef.current) {
      setLeave({ choice: leave.choice, question })
      // Opening again by itself: every key restarts the wait (the rest of
      // a sentence typed for the last question must not land in this one).
      anyKey.current = true
      pause(KEY_PAUSE_MS)
      if (termHeld.current) wantCursorRef.current(leave.choice)
    } else setLeave(null)
  }, [leave, choice, question, pause])
  useEffect(() => {
    const away = (): void => {
      focusedRef.current = false
      setFocused(false)
    }
    const back = (): void => {
      if (!document.hasFocus() || document.visibilityState === 'hidden') return
      focusedRef.current = true
      setFocused(true)
      anyKey.current = false
      pause(KEY_PAUSE_MS)
      if (termHeld.current && choiceRef.current && leaveRef.current?.choice === choiceRef.current) wantCursorRef.current(choiceRef.current)
    }
    const onVisible = (): void => (document.visibilityState === 'hidden' ? away() : back())
    // An Enter while it waits makes it wait again: held or pressed again
    // and again, it never answers. After a new question, any key does.
    const onKey = (e: KeyboardEvent): void => {
      if (untilRef.current <= performance.now()) return
      const bare = e.key === 'Shift' || e.key === 'Control' || e.key === 'Alt' || e.key === 'Meta'
      if (e.key === 'Enter' || (anyKey.current && !bare)) pause(KEY_PAUSE_MS)
    }
    window.addEventListener('blur', away)
    window.addEventListener('focus', back)
    document.addEventListener('visibilitychange', onVisible)
    window.addEventListener('keydown', onKey, true)
    return () => {
      window.removeEventListener('blur', away)
      window.removeEventListener('focus', back)
      document.removeEventListener('visibilitychange', onVisible)
      window.removeEventListener('keydown', onKey, true)
    }
  }, [pause])

  const held = leave !== null && leave.choice === choice && leave.question === question
  // The choice stands (a new question in the same session doesn't end it,
  // only something else of the choice changing, or the window going).
  const standing = leave !== null && leave.choice === choice
  const takesInput = held && focused && performance.now() >= until

  // The cursor into the terminal, once it takes input (focusing it while it
  // is still a picture does nothing). Wanted from the choice on; given up
  // when the person presses the pointer or types, or puts the cursor anywhere
  // but the window's own boxes, or the choice changes. What they type goes
  // nowhere: had they typed an answer and then Enter, the Enter alone would
  // take the first one. Enter by itself only makes the wait longer.
  const want = useRef<{ choice: string; stop: () => void } | null>(null)
  // Drawn: the cursor is on its way into the terminal (the line under it
  // already says typing goes in, with no flicker through the pause).
  const [giving, setGiving] = useState(false)
  const wantCursorRef = useRef<(c: string) => void>(() => undefined)
  useEffect(() => () => want.current?.stop(), [])
  const wantCursor = useCallback((c: string): void => {
    want.current?.stop()
    const stop = (): void => {
      window.removeEventListener('pointerdown', stop, true)
      window.removeEventListener('keydown', typed, true)
      document.removeEventListener('focusin', moved, true)
      if (want.current?.stop === stop) {
        want.current = null
        setGiving(false)
      }
    }
    const moved = (e: FocusEvent): void => {
      const t = e.target
      if (t === document.body || (t instanceof Element && (t.matches('[data-dialog-box], [data-ny-agent]') || t.closest('[data-ny-agent] [data-terminal-container]')))) return
      stop()
    }
    const typed = (e: KeyboardEvent): void => {
      if (['Enter', 'Shift', 'Control', 'Alt', 'Meta', 'CapsLock', 'AltGraph'].includes(e.key)) return
      stop()
      // On nothing (a new question took it out of the terminal): to where it
      // rests, which a terminal that connects again leaves alone.
      if (document.activeElement === document.body) document.querySelector<HTMLElement>('[data-ny-agent]')?.focus({ preventScroll: true })
    }
    want.current = { choice: c, stop }
    setGiving(true)
    // After the choice has drawn (the click or key that made it is over).
    window.setTimeout(() => {
      if (want.current?.stop !== stop) return
      window.addEventListener('pointerdown', stop, true)
      window.addEventListener('keydown', typed, true)
      document.addEventListener('focusin', moved, true)
    }, 0)
  }, [])
  wantCursorRef.current = wantCursor
  useEffect(() => {
    const w = want.current
    if (!takesInput || !w || w.choice !== choice) {
      if (w && w.choice !== choice) w.stop()
      return
    }
    // The terminal may still be looked up and attached: tried until it is
    // there and really holds the cursor.
    const tryNow = (): boolean => {
      const field = terminalField()
      if (!field || field.closest('[inert]')) return false
      // Something opened over the window meanwhile: what is typed next is for
      // that. Given up for this choice, also once it has gone.
      if (terminalStandsDown(field)) {
        w.stop()
        return true
      }
      field.focus({ preventScroll: true })
      if (document.activeElement !== field) return false
      w.stop()
      return true
    }
    if (tryNow()) return
    const timer = window.setInterval(() => {
      if (want.current !== w || tryNow()) window.clearInterval(timer)
    }, 100)
    return () => window.clearInterval(timer)
  }, [takesInput, choice])

  const open = useCallback(
    (c: string, q: string, ms: number): void => {
      setLeave({ choice: c, question: q })
      setChoices((n) => n + 1)
      anyKey.current = false
      pause(ms)
      wantCursor(c)
      // While it waits the cursor rests on the agent's side (keys there go
      // nowhere), never on a row's button; now, and once more after the
      // choice has drawn (narrow, the side comes with it).
      const rest = (): void => {
        const a = document.activeElement
        if (a?.closest('[data-ny-agent] [data-terminal-container]')) return
        document.querySelector<HTMLElement>('[data-ny-agent]')?.focus({ preventScroll: true })
      }
      rest()
      window.setTimeout(rest, 0)
    },
    [pause, wantCursor],
  )
  return useMemo(() => ({ takesInput, held, standing, giving, choices, open }), [takesInput, held, standing, giving, choices, open])
}

function serverName(agent: StalledAgent, server: { hostKey: string; label: string }): string {
  return agent.serverLabel || (agent.hostKey === server.hostKey ? server.label : agent.hostKey)
}

/** The asking session's name as the Sessions menu writes it ("reviewer",
 *  "heartbeat"), never its attach name; null until its server says. */
export function sessionLabel(row: RosterRow | undefined): string | null {
  if (!row) return null
  if (row.handle) return row.handle.split('/').pop() || null
  return row.role === 'heartbeat' ? 'heartbeat' : null
}

/** The asking session's readable name, from its workspace's session list
 *  (read while this agent is the one shown). */
function useSessionName(agent: StalledAgent, on: boolean): string | null {
  const room = useRoom()
  const want = on && agent.session !== null && agent.path !== null
  useEffect(() => {
    if (!want || !agent.path) return
    return attachSessionRoster(room.scope, { projectId: agent.projectId, path: agent.path })
  }, [want, room.scope, agent.projectId, agent.path])
  const roster = useSessionRoster(room.scope, want ? agent.projectId : null)
  if (!want || !agent.session) return null
  return agent.session.name ?? sessionLabel(roster.rows.find((r) => r.agentName === agent.session?.agentName))
}

/** How long it has waited, by this computer's clock: `since` is the
 *  server's, so its offset is taken off; a time ahead of now is now. */
function waitedMs(since: number, skewMs: number, now: number): number {
  return Math.max(0, now + skewMs - since)
}


function Row({
  row,
  cantOpen,
  selected,
  server,
  onPick,
}: {
  row: NeedsYouRow
  cantOpen: boolean
  selected: boolean
  server: { hostKey: string; label: string }
  onPick: (how: 'click' | 'space') => void
}): React.JSX.Element {
  // A click with a pointer behind it (pressed and let go on the row) has a
  // count; Space on the row clicks without one. Enter is the list's own.
  const clicks = useRef<{ detail: number; mods: boolean }>({ detail: 0, mods: false })
  const { agent, answered } = row
  // The window's own server's clock offset (the rows sit in its room).
  const skew = useActivity(useRoom().scope, (s) => s.skewMs)
  const waited = agent.since === null ? null : waitedMs(agent.since, agent.hostKey === server.hostKey ? skew : 0, Date.now())
  const sessionName = useSessionName(agent, selected && agent.hostKey === server.hostKey)
  const color = agent.avatar.color ?? 'var(--color-accent)'
  const waits = !answered && !cantOpen
  return (
    <span
      className="contents"
      onClickCapture={(e) => (clicks.current = { detail: e.detail, mods: e.metaKey || e.ctrlKey || e.altKey || e.shiftKey })}
    >
      <AgentRowButton
        isActive={selected}
        color={color}
        needsYou={waits}
        onClick={() => {
          // A click with a modifier is meant for something else.
          if (clicks.current.mods) return
          onPick(clicks.current.detail > 0 ? 'click' : 'space')
        }}
        onContextMenu={() => {}}
        avatar={
          <ProjectAvatar
            projectPath={agent.path ?? `needs-you:${agent.key}`}
            projectName={agent.name}
            projectColor={color}
            iconUrl={agent.avatar.iconUrl}
            size={32}
            fetchIcon={false}
          />
        }
        name={agent.name}
        nameMark={sessionName ? <span className="flex-none text-[var(--color-text-secondary)]">· {sessionName}</span> : undefined}
        nameAside={
          !waits || waited === null ? null : (
            <span className="type-hint tabular-nums text-[var(--color-text-secondary)]" aria-label={waitedWords(waited)}>
              {waitedShort(waited)}
            </span>
          )
        }
        subline={
          <span className="flex min-w-0 flex-1 items-center gap-1.5">
            <span className="flex flex-none">
              <MachineChip place={serverName(agent, server)} />
            </span>
            {answered ? (
              <span className="flex min-w-0 items-center gap-1 text-[11px] leading-none text-[var(--color-text-secondary)]">
                <StatusGlyph status="done" size={12} />
                Answered
              </span>
            ) : cantOpen ? (
              <span className="truncate text-[11px] leading-[14px] text-[var(--color-text-secondary)]">Not opened for you</span>
            ) : (
              <span className="flex min-w-0 items-center gap-1 text-[11px] leading-[14px] text-[var(--color-text-secondary)]">
                <span className="flex flex-none text-[var(--ny-edge)]">
                  <StatusGlyph status="needs-you" size={12} />
                </span>
                <span className="truncate">{waitWords(agent.on)}</span>
              </span>
            )}
          </span>
        }
      />
    </span>
  )
}

/** "Open agent": its own page (Home if it is a row there, else its server's
 *  Agents page, by its id), and the window and Settings close. Home is
 *  found by the row's own address, never a handle made from its name; an
 *  agent of another server with no Home row isn't offered (its side says
 *  where it is). */
function OpenAgent({ agent, server }: { agent: StalledAgent; server: { hostKey: string; label: string } }): React.JSX.Element | null {
  const own = agent.hostKey === server.hostKey
  const address = agent.avatar.address
  const onPage = own && (!agent.homeGroup || !address)
  if (!onPage && !address) return null
  const where = onPage ? `on ${server.label}` : own ? 'in Home' : `on ${serverName(agent, server)}`
  const leave = (): void => {
    closeNeedsYou()
    if (useSettingsStore.getState().settingsOpen) useSettingsStore.getState().closeSettings()
  }
  return (
    <Button
      variant="quiet"
      title={`Open ${agent.name} ${where}`}
      onClick={() => {
        if (onPage) {
          leave()
          openOnAgentsPage(agent.projectId)
          return
        }
        if (!address) return
        // Refused (a toast says why) or not found: the window stays, so the
        // person keeps their place, and the page under it doesn't change.
        const r = openRowOnHome({ address, workspaceId: agent.projectId, label: agent.name }, agent.hostKey, serverName(agent, server))
        if (r === 'selected' || r === 'room') leave()
      }}
    >
      Open agent
    </Button>
  )
}

/** This window's server's name (the agent's own when the list gives none). */
function serverLabelOf(): string {
  const a = useConnectHostStore.getState().activeHost
  return a === 'local' ? LOCAL_SCOPE_LABEL : a.label || a.hostname
}

function memberOf(agent: StalledAgent): ProjectGroupMemberInfo {
  return { workspaceId: agent.projectId, name: agent.name, path: agent.path ?? '', agentName: agent.name, createdAt: 0 } as ProjectGroupMemberInfo
}

/** Is a terminal drawn inside `ref`, and is it shown small with its label? */
function useHasTerminal(ref: React.RefObject<HTMLElement | null>): { has: boolean; small: boolean } {
  const [has, setHas] = useState({ has: false, small: false })
  useEffect(() => {
    const el = ref.current
    if (!el) return
    const check = (): void => {
      const next = { has: el.querySelector('[data-terminal-container]') !== null, small: el.querySelector('[data-terminal-passive-pill][data-small]') !== null }
      setHas((prev) => (prev.has === next.has && prev.small === next.small ? prev : next))
    }
    check()
    const mo = new MutationObserver(check)
    mo.observe(el, { childList: true, subtree: true, attributes: true, attributeFilter: ['data-small'] })
    return () => mo.disconnect()
  }, [ref])
  return has
}

/** Is the cursor in the terminal drawn inside `ref`? */
function useCursorIn(ref: React.RefObject<HTMLElement | null>): boolean {
  const [inIt, setIn] = useState(false)
  useEffect(() => {
    const check = (): void => {
      const a = document.activeElement
      setIn(a !== null && a.closest('[data-terminal-container]') !== null && ref.current?.contains(a) === true)
    }
    const later = (): void => queueMicrotask(check)
    check()
    document.addEventListener('focusin', check, true)
    document.addEventListener('focusout', later, true)
    return () => {
      document.removeEventListener('focusin', check, true)
      document.removeEventListener('focusout', later, true)
    }
  }, [ref])
  return inIt
}

/** Waits, yet its session isn't running for this login. Counted as "not
 *  opened for you" only when the server says so again a few seconds later
 *  (a restart or a session just starting says it once); an error says
 *  nothing. Found running then: the tile looks again. */
function NotOpened({ agent, login, onRunning }: { agent: StalledAgent; login: string; onRunning: () => void }): React.JSX.Element {
  const room = useRoom()
  const key = notOpenedKey(login, agent.key, agent.since)
  const attach = agent.session?.agentName ?? agent.projectId
  useEffect(() => {
    let done = false
    const t = window.setTimeout(() => {
      daemonCliGet<{ sessionAlive: boolean; sessionId: string | null }>(room.scope, 'sessions/lookup-by-agent', { agent: attach })
        .then((r) => {
          if (done) return
          if (r.sessionAlive && r.sessionId) {
            clearNotOpenedFor(login, agent.key)
            onRunning()
          } else markNotOpened(key)
        })
        .catch(() => {})
    }, NOT_OPENED_RECHECK_MS)
    return () => {
      done = true
      window.clearTimeout(t)
    }
  }, [key, attach, room.scope, login, agent.key, onRunning])
  const server = agent.serverLabel || serverLabelOf()
  return (
    <TileState title={`You can’t answer ${agent.name} from here`}>
      {server} didn’t open this session for you. Someone on {server} who can use {agent.name} has to answer it.
    </TileState>
  )
}

/** The right side: the agent's own view on this window's server; another
 *  server's says where it is. A column, for lines under the view. */
function AgentSide({
  agent,
  login,
  windowKey,
  view,
  onView,
  takesInput,
  held,
  giving,
  standing,
  choices,
  hasAddress,
}: {
  agent: StalledAgent
  login: string
  windowKey: string
  view: TileView
  onView: (next: TileView, how?: 'pointer' | 'keyboard') => void
  takesInput: boolean
  held: boolean
  giving: boolean
  standing: boolean
  choices: number
  hasAddress: boolean
}): React.JSX.Element {
  const member = useMemo(() => memberOf(agent), [agent])
  const sessionName = useSessionName(agent, agent.hostKey === windowKey)
  const viewRef = useRef<HTMLDivElement>(null)
  const { has: hasTerminal, small: shownSmall } = useHasTerminal(viewRef)
  // The line under the terminal tells the truth: typing goes in only while
  // the cursor is in it (or on its way there after a choice).
  const cursorIn = useCursorIn(viewRef)
  const typingGoesIn = held && (cursorIn || giving)
  // Only looking doesn't size the session to this window (the terminal
  // behind keeps its size): from the first time the gate opens.
  const [sized, setSized] = useState(false)
  useEffect(() => {
    if (takesInput) setSized(true)
  }, [takesInput])
  // Its session found running: no "not opened" mark stands for it.
  useEffect(() => {
    if (hasTerminal) clearNotOpenedFor(login, agent.key)
  }, [hasTerminal, login, agent.key])
  // A look that found it running after all: the tile looks again.
  const [looks, setLooks] = useState(0)
  const lookAgain = useCallback(() => setLooks((n) => n + 1), [])
  if (agent.hostKey !== windowKey || !agent.path) {
    const where = agent.serverLabel || 'another server'
    return (
      <TileState title={`${agent.name} is on ${where}`}>
        {hasAddress ? 'Open it there to answer: Open agent, above.' : `Open it on ${where} to answer.`}
      </TileState>
    )
  }
  // On screen and in front, whatever page lies under the window.
  return (
    <PageLiveContext.Provider value>
      <TabVisibilityContext.Provider value>
        <FrontWindowContext.Provider value>
          <PrimaryRoom>
            <div ref={viewRef} className="flex min-h-0 flex-1 flex-col">
              <AgentTileFrame
                key={looks}
                workspaceId={agent.projectId}
                member={member}
                dashboardId="needs-you"
                initialPhase={PHASE_CHECKING}
                lookUp
                title={agent.name}
                view={view}
                onView={onView}
                readOnly
                focused={false}
                onClose={() => {}}
                session={agent.session ? { agentName: agent.session.agentName, name: sessionName } : null}
                // For reading here: no message box anywhere (a message's
                // return could answer the open question); shut, the terminal
                // is a picture, open, it takes input as the gate says.
                terminalComposeBar={false}
                composeBars={false}
                takesInput={takesInput}
                pictureWhenShut
                claimOn={choices}
                // The size is held while the person's choice stands (through
                // a pause or the app away), let go when it ends.
                claimHeld={standing}
                syncSizeOnShow={sized}
                onLeave={closeNeedsYou}
                notRunning={
                  // It waits, yet its session isn't running for this login:
                  // the server didn't open it to them. No Wake (for a
                  // sidecar it would wake the main chat).
                  <NotOpened agent={agent} login={login} onRunning={lookAgain} />
                }
              />
            </div>
            {view === 'terminal' && hasTerminal && (
              <p
                data-ny-gate-line={typingGoesIn ? 'open' : 'shut'}
                className="flex-none border-t border-[var(--color-border)] px-4 py-1.5 type-hint text-[var(--color-text-secondary)]"
              >
                {/* One instruction, not two: while the picture's own label says
                    to click, the band keeps its place without words. */}
                <span data-ny-gate-words="" style={shownSmall && !typingGoesIn ? { visibility: 'hidden' } : undefined}>
                  {typingGoesIn ? 'Typing goes to the terminal.' : 'Click into the terminal to answer.'}
                </span>
              </p>
            )}
          </PrimaryRoom>
        </FrontWindowContext.Provider>
      </TabVisibilityContext.Provider>
    </PageLiveContext.Provider>
  )
}
