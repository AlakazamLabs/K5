import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { floatMaterial } from '@/components/ui/float-material'
import { createPortal } from 'react-dom'
import { installingCliLabel, useCliInstallStore } from '@/lib/ensure-cli'
import { STAYS, useToastStore } from '@/stores/toast'
import { useSettingsStore } from '@/stores/settings'
import { usePageViewStore, type AppPage } from '@/stores/page-view'
import { isEffectivelyHidden } from '@/lib/workspace-switch-focus'
import { useBrowserOverlay } from '@/lib/browser-overlay'
import { boxScale } from '@/lib/app-zoom'
import type { Toast as ToastData } from '@/stores/toast'

const ACCENT_COLORS: Record<ToastData['type'], string> = {
  success: 'var(--color-status-ok)',
  error: 'var(--color-status-error)',
  info: 'var(--color-accent)',
  warning: 'var(--color-status-warn)'
}

/** The app's own words, wrapped, whatever the host draws (a terminal pane's
 *  monospace, no-wrap text must not reach a toast); in a pane, as wide as
 *  the pane allows at most. */
export const TOAST_TEXT = '[font-family:var(--font-ui)] whitespace-normal [overflow-wrap:anywhere] [[data-toast-pane]_&]:min-w-0 [[data-toast-pane]_&]:max-w-[min(360px,100%)]'

function ToastItem({ toast }: { toast: ToastData }): React.JSX.Element {
  const removeToast = useToastStore((s) => s.removeToast)
  const progressRef = useRef<HTMLDivElement>(null)
  const color = ACCENT_COLORS[toast.type]

  useEffect(() => {
    const el = progressRef.current
    if (!el || toast.duration === STAYS) return
    el.style.width = '100%'
    el.style.transition = `width ${toast.duration}ms linear`
    requestAnimationFrame(() => {
      el.style.width = '0%'
    })
  }, [toast.duration])

  // A cut box in Terminal like K2's other floating surfaces (its wrapper
  // carries the drop shadow: a box-shadow can't follow a cut); the kind
  // shows as a dot before the words and in the time bar along the bottom.
  return (
    <div data-k2-chamfer-float="menu" data-toast-item={toast.type} className="pointer-events-auto">
      <div
        {...floatMaterial('toast')}
        data-k2-chamfer="surface"
        className={`relative bg-[var(--color-bg-elevated)] text-[var(--color-text-primary)] type-control border border-[var(--color-border)] [box-shadow:var(--shadow-3)] min-w-[240px] max-w-[360px] ${TOAST_TEXT}`}
      >
      {/* The clip lives inside, so the cut's edge (drawn just outside the
          padding box) isn't clipped with it. */}
      <div className="rounded-[inherit] overflow-hidden">
      <div className="px-3 py-2.5 flex flex-col gap-1.5">
        <div className="flex items-start gap-2">
          <span aria-hidden="true" className="mt-[0.4em] w-2 h-2 flex-shrink-0 rounded-[var(--radius-status)]" style={{ backgroundColor: color }} />
          <span className="flex-1 leading-relaxed">{toast.message}</span>
          <button
            type="button"
            aria-label="Dismiss"
            className="k2-focus flex-shrink-0 w-4 h-4 flex items-center justify-center text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] transition-colors"
            onClick={() => removeToast(toast.id)}
          >
            <svg width="8" height="8" viewBox="0 0 8 8" fill="none" stroke="currentColor" strokeWidth="1.5">
              <line x1="1" y1="1" x2="7" y2="7" />
              <line x1="7" y1="1" x2="1" y2="7" />
            </svg>
          </button>
        </div>
        {toast.action && (
          <button
            className="self-start text-[10px] text-[var(--color-accent)] hover:text-[var(--color-accent)]/80 font-mono cursor-pointer transition-colors"
            onClick={() => {
              toast.action!.onClick()
              removeToast(toast.id)
            }}
          >
            {toast.action.label}
          </button>
        )}
      </div>
      {/* Progress bar along the bottom */}
      <div className="flex justify-end">
        <div
          ref={progressRef}
          className="h-[2px]"
          style={{ backgroundColor: color, opacity: 0.4 }}
        />
      </div>
      </div>
      </div>
    </div>
  )
}

type ToastAnchor = HTMLElement | 'settings'

// Home is the Agents room shell (same panes + workspace host), so it is
// not listed: its toasts land where Agents' do.
// The Org Chart lies over the (inert) room: toasts wait for it to close
// rather than sit unclickable under it.
const PAGE_HOST: Partial<Record<AppPage, string>> = {
  projects: 'projects',
  feedback: 'feedback',
  wiki: 'wiki',
  mail: 'mail',
  orgChart: 'org-chart',
}

/** A host's own number, so a claim keyed on it re-measures when the stack
 *  moves to another host. */
const HOST_IDS = new WeakMap<HTMLElement, number>()
let nextHostId = 1
function hostId(el: HTMLElement): number {
  let id = HOST_IDS.get(el)
  if (id === undefined) {
    id = nextHostId++
    HOST_IDS.set(el, id)
  }
  return id
}

/** Drawn and reachable: not hidden, and not inside an inert part. */
function shown(el: HTMLElement): boolean {
  return !isEffectivelyHidden(el) && el.closest('[inert]') === null
}

function firstVisible(root: ParentNode, selector: string): HTMLElement | null {
  const nodes = root.querySelectorAll(selector)
  for (const el of nodes) {
    if (el instanceof HTMLElement && shown(el)) return el
  }
  return null
}

/** Most specific visible anchor inside `root`. A display:none grid is skipped. */
function bestHostWithin(root: ParentNode): HTMLElement | null {
  if (root instanceof HTMLElement && root.matches('[data-terminal-container]') && shown(root)) {
    return root
  }
  const terminal = firstVisible(root, '[data-terminal-container]')
  if (terminal) return terminal

  if (
    root instanceof HTMLElement &&
    root.getAttribute('data-testid') === 'agent-session-terminal' &&
    shown(root)
  ) {
    return root
  }
  const session = firstVisible(root, '[data-testid="agent-session-terminal"]')
  if (session) return session

  if (
    root instanceof HTMLElement &&
    root.getAttribute('data-toast-host') === 'pane' &&
    shown(root)
  ) {
    return root
  }
  // A kept chat lies over its tab's own (empty) pane.
  const pane = firstVisible(root, '[data-retained-chat][data-toast-host="pane"]') ?? firstVisible(root, '[data-toast-host="pane"]')
  if (pane) return pane

  if (
    root instanceof HTMLElement &&
    root.getAttribute('data-toast-host') === 'workspace' &&
    shown(root)
  ) {
    return root
  }
  return firstVisible(root, '[data-toast-host="workspace"]')
}

function focusedScope(focus: Element): HTMLElement | null {
  const selectors = [
    '[data-pane-item-id]',
    '[data-terminal-container]',
    '[data-testid="agent-session-terminal"]',
    '[data-toast-host="pane"]',
    '[data-toast-host="workspace"]',
  ]
  for (const selector of selectors) {
    const el = focus.closest(selector)
    if (el instanceof HTMLElement && shown(el)) return el
  }
  return null
}

/** One visible surface. Prefer the focused pane, else the on-screen grid. */
function findWorkspaceToastHost(): HTMLElement | null {
  const focus = document.activeElement
  if (focus instanceof Element && focus !== document.body && focus !== document.documentElement) {
    const scope = focusedScope(focus)
    if (scope) {
      const host = bestHostWithin(scope)
      if (host) return host
      if (scope.hasAttribute('data-pane-item-id')) {
        const pane = scope.closest('[data-toast-host="pane"]')
        if (pane instanceof HTMLElement && shown(pane)) {
          const within = bestHostWithin(pane)
          if (within) return within
        }
      }
    }
  }
  return bestHostWithin(document)
}

/** Desktop mode's work area (the canvas the windows sit on), when it shows.
 *  A remote desktop's own drawing canvas carries the same attribute, so the
 *  region is matched by its role. */
function visibleDesktopCanvas(): HTMLElement | null {
  return firstVisible(document, '[data-desktop-canvas][role="region"]')
}

function isDesktopCanvas(el: ToastAnchor): boolean {
  return el !== 'settings' && el.matches('[data-desktop-canvas][role="region"]')
}

function resolveToastAnchor(settingsOpen: boolean, page: AppPage): ToastAnchor | null {
  if (settingsOpen) return 'settings'
  // A modal sheet over the page (a project's settings) hosts the toasts
  // its own changes make: under its scrim they would be hidden.
  const sheet = firstVisible(document, '[data-toast-host="sheet"]')
  if (sheet) return sheet
  // The Projects page: its dashboard's canvas when one is open (toasts sit
  // at its bottom right, clear of the tiles' bars and the project bar).
  if (page === 'projects') {
    const canvas = firstVisible(document, '[data-toast-host="projects-canvas"]')
    if (canvas) return canvas
  }
  const pageHost = PAGE_HOST[page]
  if (!pageHost) {
    // Desktop mode: one place, the work area's bottom right (never inside
    // a window's pane), wide or narrow (windows as tabs).
    const desktop = visibleDesktopCanvas()
    if (desktop) return desktop
  }
  if (pageHost) {
    const el = document.querySelector(`[data-toast-host="${pageHost}"]`)
    if (el instanceof HTMLElement && shown(el)) return el
    // Page is the front surface. Do not fall through into a pane buried
    // under isolation:isolate.
    return null
  }
  return findWorkspaceToastHost()
}

/** What decides the front surface: Settings, the page, and what lies over
 *  the room (a sheet, the Projects dashboard's canvas, the desktop). */
interface ToastFront {
  settingsOpen: boolean
  page: AppPage
  over: HTMLElement | null
}

function toastFront(settingsOpen: boolean, page: AppPage): ToastFront {
  const over =
    firstVisible(document, '[data-toast-host="sheet"]') ??
    (page === 'projects' ? firstVisible(document, '[data-toast-host="projects-canvas"]') : null) ??
    (PAGE_HOST[page] ? null : visibleDesktopCanvas())
  return { settingsOpen, page, over }
}

/** Where the stack goes now. Its place is chosen once, when the stack goes
 *  from empty to filled, and kept while that host is still there and
 *  showing and the front surface hasn't changed: it never follows focus or
 *  a click into another pane, so a click there lands there. A new place
 *  only when the host is gone, hidden or covered by another page. */
export function placeToastStack(
  prev: { at: ToastAnchor; front: ToastFront } | null,
  settingsOpen: boolean,
  page: AppPage,
): { at: ToastAnchor; front: ToastFront } | null {
  const front = toastFront(settingsOpen, page)
  if (prev && prev.front.settingsOpen === front.settingsOpen && prev.front.page === front.page && prev.front.over === front.over) {
    if (prev.at === 'settings' || (prev.at.isConnected && shown(prev.at))) return prev
  }
  const at = resolveToastAnchor(settingsOpen, page)
  return at === null ? null : { at, front }
}

/** How far the dock, shown over the work area, reaches up into it (CSS
 *  px), so the stack sits above it. Where it rests, not where a slide has
 *  it now (its layout box: a slide only moves it with `translate`). A dock
 *  hiding or hidden counts as none. Boxes are window px: `scale` is the
 *  app zoom's `boxScale`. */
export function dockOverlap(canvas: HTMLElement, scale: number): number {
  const dock = firstVisible(document, '[data-desktop-dock]')
  if (!dock || dock.getAttribute('data-dock-state') === 'hidden') return 0
  const d = dock.getBoundingClientRect()
  const c = canvas.getBoundingClientRect()
  if (d.height === 0 || d.right < c.left || d.left > c.right) return 0
  const parent = dock.offsetParent
  const restTop = parent instanceof HTMLElement ? parent.getBoundingClientRect().top + dock.offsetTop * scale : d.top
  return Math.max(0, Math.round((c.bottom - restTop) / scale))
}

/** The work area's height left for the column (CSS px): the area less the
 *  margins and the dock. Unmeasured (no height yet) is null; never under a
 *  toast's height. */
export function workRoom(canvas: HTMLElement, lift: number, scale: number): number | null {
  const h = canvas.getBoundingClientRect().height / scale
  if (!(h > 0)) return null
  return Math.max(48, Math.round(h - 32 - lift))
}

/** Whether a toast added now has a visible place to show. */
export function toastHasPlace(): boolean {
  return resolveToastAnchor(useSettingsStore.getState().settingsOpen, usePageViewStore.getState().page) !== null
}

/** In a pane: its top right, and never wider than the pane (a narrow
 *  terminal beside a Thread), so a toast wraps inside it instead of
 *  running off both edges. */
const PANE_STACK_STYLE: React.CSSProperties = {
  position: 'absolute',
  top: 12,
  right: 12,
  left: 12,
  zIndex: 30,
}

/** In a modal sheet: bottom centre, as over Settings, clear of the
 *  sheet's × at the top. */
const BOTTOM_HOSTS = new Set(['sheet'])
const SHEET_STACK_STYLE: React.CSSProperties = {
  position: 'absolute',
  bottom: 16,
  left: '50%',
  transform: 'translateX(-50%)',
  zIndex: 30,
}

/** The Projects page: bottom right of its dashboard's canvas (or of the
 *  page, with no dashboard open). The other pages put toasts at the top
 *  right of their content, and Settings and sheets at the bottom centre;
 *  here the top right is the project bar's Layout and Chat and every
 *  tile's bar, so the stack keeps the right edge and goes to the bottom. */
const CORNER_HOSTS = new Set(['projects', 'projects-canvas'])
const CORNER_STACK_STYLE: React.CSSProperties = {
  position: 'absolute',
  bottom: 16,
  right: 16,
  zIndex: 30,
}

/** Desktop mode: the work area's bottom right, as on the Projects page,
 *  above the dock when it shows over the area. Over every window (their
 *  z-index counts up from 1 in the canvas) and under the Overview (1000)
 *  and what is drawn outside the canvas (menus, dialogs). The newest at the
 *  bottom, older ones above; past the area's height the column scrolls,
 *  the newest kept in view (none is cut off: an older one's Undo still
 *  matters). */
const DESKTOP_STACK_Z = 900
function desktopStackStyle(lift: number): React.CSSProperties {
  return {
    position: 'absolute',
    bottom: 16 + lift,
    right: 16,
    zIndex: DESKTOP_STACK_Z,
    // A narrow work area: never wider than it, less the margins.
    maxWidth: 'calc(100% - 32px)',
  }
}

export default function Toast(): React.JSX.Element | null {
  const toasts = useToastStore((s) => s.toasts)
  const installing = useCliInstallStore((s) => s.installing)
  const settingsOpen = useSettingsStore((s) => s.settingsOpen)
  const page = usePageViewStore((s) => s.page)
  const [anchor, setAnchor] = useState<ToastAnchor | null>(null)
  const [lift, setLift] = useState(0)
  // Desktop mode: the work area's height left for the column (px), or null.
  const [room, setRoom] = useState<number | null>(null)
  // The column's place in the window: the Browser claim follows it when it
  // moves without changing size (the dock, a divider, the sidebar).
  const [spot, setSpot] = useState('')
  const [overflowing, setOverflowing] = useState(false)
  const installNotice = installing ? installingCliLabel(installing) : null
  const stackRef = useRef<HTMLDivElement>(null)
  const placed = useRef<{ at: ToastAnchor; front: ToastFront } | null>(null)
  const active = toasts.length > 0 || installNotice !== null

  useLayoutEffect(() => {
    // An empty stack keeps nothing: the next toast picks its place afresh.
    if (!active) {
      placed.current = null
      setAnchor(null)
      setLift(0)
      setRoom(null)
      setSpot('')
      setOverflowing(false)
      return
    }
    const publish = (): void => {
      placed.current = placeToastStack(placed.current, settingsOpen, page)
      const next = placed.current?.at ?? null
      setAnchor((prev) => (prev === next ? prev : next))
      const desk = next !== null && isDesktopCanvas(next) ? (next as HTMLElement) : null
      const scale = boxScale() || 1
      const over = desk ? dockOverlap(desk, scale) : 0
      setLift((prev) => (prev === over ? prev : over))
      const left = desk ? workRoom(desk, over, scale) : null
      setRoom((prev) => (prev === left ? prev : left))
      const col = stackRef.current
      if (col) {
        const r = col.getBoundingClientRect()
        const at = `${Math.round(r.left)},${Math.round(r.top)}`
        setSpot((prev) => (prev === at ? prev : at))
        const over2 = col.scrollHeight > col.clientHeight + 1
        setOverflowing((prev) => (prev === over2 ? prev : over2))
      }
    }
    publish()
    const id = window.setInterval(publish, 200)
    // View-menu clicks commit the grid's display:none before the event
    // reaches document, so the stack leaves a hidden grid in the same turn.
    document.addEventListener('click', publish)
    // The dock comes to rest.
    document.addEventListener('transitionend', publish, true)
    return () => {
      window.clearInterval(id)
      document.removeEventListener('click', publish)
      document.removeEventListener('transitionend', publish, true)
    }
  }, [active, settingsOpen, page])

  // A new toast in a scrolled column: keep the newest (the bottom) in view.
  useLayoutEffect(() => {
    const col = stackRef.current
    if (!col) return
    const over = col.scrollHeight > col.clientHeight + 1
    setOverflowing((prev) => (prev === over ? prev : over))
    if (over) col.scrollTop = col.scrollHeight
  }, [toasts.length, room])

  const stackLive = settingsOpen ? 'settings' : anchor
  // The stack docks in the visible pane; over a Browser page it claims the
  // toasts' own box (after the placement above, and only while that host
  // is in the page), so the page freezes under them instead of hiding them.
  useBrowserOverlay({
    active: active && stackLive != null && (stackLive === 'settings' || stackLive.isConnected),
    ref: stackRef,
    kind: 'toast',
    watch: `${stackLive === 'settings' ? 'settings' : stackLive ? hostId(stackLive) : ''}|${lift}|${room ?? ''}|${spot}`,
  })

  if (toasts.length === 0 && !installNotice) return null

  const live = settingsOpen ? 'settings' : anchor
  if (live == null) return null

  const desktop = isDesktopCanvas(live)
  const paneStack =
    live !== 'settings' &&
    !desktop &&
    !BOTTOM_HOSTS.has(live.getAttribute('data-toast-host') ?? '') &&
    !CORNER_HOSTS.has(live.getAttribute('data-toast-host') ?? '')
  // The stack only places; its empty room passes clicks through to what is
  // under it, and only the toasts take them. A Browser page under the
  // toasts gives up just their box (the inner column, as wide as the
  // widest toast), not the stack's whole width.
  const stack = (
    <div
      data-toast-stack=""
      data-toast-pane={paneStack ? '' : undefined}
      data-toast-desktop={desktop ? '' : undefined}
      className={
        live === 'settings'
          ? 'fixed bottom-4 z-[9999] flex flex-col items-end gap-2 pointer-events-none'
          : 'flex flex-col items-end gap-2 pointer-events-none'
      }
      style={
        live === 'settings'
          ? { left: '50%', transform: 'translateX(-50%)' }
          : desktop
            ? desktopStackStyle(lift)
            : BOTTOM_HOSTS.has(live.getAttribute('data-toast-host') ?? '')
              ? SHEET_STACK_STYLE
              : CORNER_HOSTS.has(live.getAttribute('data-toast-host') ?? '')
                ? CORNER_STACK_STYLE
                : PANE_STACK_STYLE
      }
    >
      <div
        ref={stackRef}
        data-toast-column=""
        // In a pane: as wide as a message, not as its words on one line. The
        // rest would push it left and take the pane's clicks.
        // Desktop mode: scrolls past the area's height, and only then takes
        // the wheel (its only empty room is the gap between toasts).
        className={`flex min-w-0 ${paneStack ? 'max-w-[min(360px,100%)]' : 'max-w-full'} flex-col items-end gap-2 ${desktop && room !== null && overflowing ? 'pointer-events-auto' : 'pointer-events-none'}`}
        style={desktop && room !== null ? { maxHeight: room, overflowY: 'auto' } : undefined}
      >
        {installNotice && (
          <div
            {...floatMaterial('toast')} className="pointer-events-auto relative bg-[var(--color-bg-elevated)] text-[var(--color-text-primary)] text-xs shadow-lg min-w-[240px] max-w-[360px] px-3 py-2.5"
            data-cli-install-notice=""
          >
            {installNotice}
          </div>
        )}
        {toasts.map((toast) => (
          <ToastItem key={toast.id} toast={toast} />
        ))}
      </div>
    </div>
  )

  if (live === 'settings') return stack
  if (live instanceof HTMLElement) return createPortal(stack, live)
  return null
}
