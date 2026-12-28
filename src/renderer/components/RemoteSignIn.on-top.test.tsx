// @vitest-environment jsdom
// The sign-in screen on top of the window: keys, menu commands and the logo's menu do nothing under it; the question
// about quitting stands on it.

// As index.tsx has it: before anything that listens for keys.
import '@/lib/key-door'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

const zen = vi.hoisted(() => ({ toggle: vi.fn(), sheet: vi.fn() }))
const feedback = vi.hoisted(() => vi.fn())
const emitted = vi.hoisted(() => vi.fn(async () => undefined))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async (c: string) => (c === 'connect_hosts_read' ? '[]' : null)) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: emitted, listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main', minimize: vi.fn(async () => undefined) }) }))
vi.mock('./TopBar/GateChrome', () => ({ default: () => null }))
vi.mock('@/lib/desktop-chrome', async (orig) => ({ ...(await orig<typeof import('@/lib/desktop-chrome')>()), desktopOsFromNavigator: () => 'linux' }))
vi.mock('@tauri-apps/plugin-opener', () => ({ openUrl: vi.fn(async () => undefined) }))
vi.mock('@/stores/send-feedback', async (orig) => ({ ...(await orig<typeof import('@/stores/send-feedback')>()), openSendFeedback: feedback }))
vi.mock('@/lib/zen/zen-shortcut', async (orig) => ({ ...(await orig<typeof import('@/lib/zen/zen-shortcut')>()), dispatchZenMenuToggle: zen.toggle, dispatchZenShortcutsMenu: zen.sheet }))

import { act, cleanup, fireEvent, render, screen as page, waitFor, within } from '@testing-library/react'
import { RemoteSignIn } from './RemoteSignIn'
import ConfirmDialog from './ConfirmDialog/ConfirmDialog'
import ContextMenu from './ContextMenu/ContextMenu'
import K2MarkButton from './TopBar/K2MarkButton'
import { useDialogCancel } from './ui'
import { useServerSwitcherStore } from '@/stores/server-switcher'
import { KeybindingsSection } from './Settings/sections/KeybindingsSection'
import { PROFILE_PANEL_FLAG } from './Settings/ProfilePanel/profile-panel-flag'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { useContextMenuStore } from '@/stores/context-menu'
import { useSettingsStore } from '@/stores/settings'
import type { ConnectHost } from '@/stores/connect-host'
import { listenOwnWindow } from '@/lib/own-window-listen'
import { handleAppMenuAction, APP_MENU_ACTION_IDS } from '@/lib/app-menu-actions'
import { stillAsked } from '@/lib/still-asked'

const host = { id: 'a', label: 'Garden', hostname: 'garden.test', username: 'anna', port: 443, secure: true, token: '', remember: false, lastConnectedAt: null } as ConnectHost

/** The app, and the screen over it once `up`. */
function Window({ up, children }: { up: boolean; children: React.ReactNode }): React.JSX.Element {
  return <>{children}{up ? <RemoteSignIn host={host} /> : null}</>
}
function window_(children: React.ReactNode): { signIn: () => Promise<HTMLInputElement>; back: () => void } {
  const view = render(<Window up={false}>{children}</Window>)
  return {
    signIn: async () => {
      view.rerender(<Window up>{children}</Window>)
      const password = page.getByPlaceholderText('Server password') as HTMLInputElement
      await waitFor(() => expect(document.activeElement).toBe(password))
      return password
    },
    back: () => view.rerender(<Window up={false}>{children}</Window>),
  }
}
/** A key as the browser gives it: true when the field gets it. */
const press = (at: Element, key: string, init: KeyboardEventInit = {}): boolean => fireEvent.keyDown(at, { key, code: key, ...init })

beforeEach(() => {
  localStorage.clear()
  localStorage.setItem(PROFILE_PANEL_FLAG, '0')
  useSettingsStore.setState({ keybindings: {} })
  for (const f of [zen.toggle, zen.sheet, feedback, emitted]) f.mockClear()
})
afterEach(() => {
  act(() => {
    useContextMenuStore.getState().close()
    useConfirmDialogStore.getState().close()
  })
  cleanup()
})

it('Enter in the password field picks nothing in a menu that is open under it', async () => {
  const w = window_(<ContextMenu />)
  const picked = vi.fn()
  act(() => void useContextMenuStore.getState().show(40, 40, [{ id: 'delete', label: 'Delete' }]).then(picked))
  const field = await w.signIn()
  expect(press(field, 'ArrowDown')).toBe(true)
  expect(press(field, 'Enter')).toBe(true)
  expect(useContextMenuStore.getState().isOpen).toBe(true)
  expect(picked).not.toHaveBeenCalled()
  w.back()
  press(document.body, 'ArrowDown')
  press(document.body, 'Enter')
  await waitFor(() => expect(picked).toHaveBeenCalledWith('delete'))
})

it('Enter on the page confirms nothing under it', async () => {
  const w = window_(<ConfirmDialog />)
  const said = vi.fn()
  act(() => void useConfirmDialogStore.getState().confirm({ title: 'Delete it?', message: '', destructive: true, asked: true }).then(said))
  const field = await w.signIn()
  press(document.body, 'Enter')
  press(field, 'Escape')
  await act(async () => { await new Promise((r) => setTimeout(r, 20)) })
  expect(said).not.toHaveBeenCalled()
  w.back()
  press(document.body, 'Enter')
  await waitFor(() => expect(said).toHaveBeenCalledWith(true))
})

it('a shortcut being recorded ends: what is typed is the password’s', async () => {
  const w = window_(<KeybindingsSection />)
  const row = document.querySelector<HTMLElement>('[data-testid^="keybinding-"]')!
  fireEvent.click(within(row).getByRole('button', { name: /\. Change$/ }))
  const before = useSettingsStore.getState().keybindings
  const field = await w.signIn()
  expect(press(field, 'x', { ctrlKey: true, shiftKey: true })).toBe(true)
  expect(press(field, 'p')).toBe(true)
  w.back()
  press(document.body, 'y', { ctrlKey: true, shiftKey: true })
  expect(useSettingsStore.getState().keybindings).toEqual(before)
})

it('a popup that looks after its own keys stays as it is: Escape and a press on the screen are the screen’s', async () => {
  const closed = vi.fn()
  function Own(): React.JSX.Element {
    return <div {...useDialogCancel(closed, false, { keys: 'own' })}>Own</div>
  }
  const w = window_(<Own />)
  const field = await w.signIn()
  expect(press(field, 'Escape')).toBe(true)
  fireEvent.pointerDown(field, { button: 0 })
  expect(closed).not.toHaveBeenCalled()
  // One that opens under the question about quitting takes nothing from it.
  cleanup()
  const v = window_(<ConfirmDialog />)
  await v.signIn()
  let said!: Promise<boolean>
  act(() => { said = useConfirmDialogStore.getState().confirm({ title: 'Quit?', message: '', asked: true, overSignIn: true }) })
  render(<Own />)
  press(document.activeElement ?? document.body, 'Escape')
  expect(await said).toBe(false)
  expect(closed).not.toHaveBeenCalled()
})

it('the logo’s menu open in the bar under it stays open, and takes no Escape and no press from the screen', async () => {
  const w = window_(<K2MarkButton />)
  const button = page.getByRole('button', { name: 'Menu' })
  fireEvent.click(button)
  expect(button.getAttribute('aria-expanded')).toBe('true')
  const field = await w.signIn()
  const heard = vi.fn()
  field.addEventListener('keydown', heard)
  press(field, 'Escape')
  fireEvent.mouseDown(field)
  expect(heard).toHaveBeenCalledTimes(1)
  expect(button.getAttribute('aria-expanded')).toBe('true')
  w.back()
  press(document.body, 'Escape')
  expect(button.getAttribute('aria-expanded')).toBe('false')
})

it('the server menu that was open closes as the screen comes up', async () => {
  const w = window_(null)
  act(() => useServerSwitcherStore.getState().setOpen(true))
  await w.signIn()
  expect([useServerSwitcherStore.getState().open, useServerSwitcherStore.getState().returnFocus]).toEqual([false, null])
})

it('Tab goes round in the screen, both ways', async () => {
  const w = window_(<button>Behind</button>)
  const field = await w.signIn()
  const box = field.closest('[role="dialog"]')!
  const stops = [...box.querySelectorAll<HTMLElement>('input, button')].filter((e) => !(e as HTMLInputElement).disabled)
  stops.at(-1)!.focus()
  press(document.activeElement!, 'Tab')
  expect(document.activeElement).toBe(stops[0])
  press(document.activeElement!, 'Tab', { shiftKey: true })
  expect(document.activeElement).toBe(stops.at(-1))
  // What can't have the cursor is no end to turn at.
  for (const hide of [(e: HTMLElement) => e.setAttribute('inert', ''), (e: HTMLElement) => (e.hidden = true), (e: HTMLElement) => (e.style.display = 'none')]) {
    const last = box.appendChild(document.createElement('div'))
    last.appendChild(document.createElement('button'))
    hide(last)
    stops.at(-1)!.focus()
    press(document.activeElement!, 'Tab')
    expect(document.activeElement).toBe(stops[0])
    last.remove()
  }
  ;(document.activeElement as HTMLElement).blur()
  press(document.body, 'Tab')
  expect(box.contains(document.activeElement)).toBe(true)
})

it('menu commands of every kind do nothing under it', async () => {
  const w = window_(null)
  const heard: Array<() => void> = []
  const ran = vi.fn()
  for (const event of ['menu:projects', 'menu:close-tab', 'app:zoom-in', 'terminal:zoom-in']) await listenOwnWindow((async (_: string, fn: (e: unknown) => void) => { heard.push(() => fn({})); return () => {} }) as never, event, () => ran(event))
  await w.signIn()
  heard.forEach((fn) => fn())
  expect(ran).not.toHaveBeenCalled()
  w.back()
  heard.forEach((fn) => fn())
  expect(ran).toHaveBeenCalledTimes(4)
})

it('the logo’s menu on it: only what acts on the window itself', async () => {
  const w = window_(null)
  await w.signIn()
  const own = new Set(['new-window', 'minimize', 'maximize', 'close-window', 'quit'])
  for (const id of APP_MENU_ACTION_IDS) if (!own.has(id)) await handleAppMenuAction(id)
  expect([zen.toggle, zen.sheet, feedback, emitted].map((f) => f.mock.calls.length)).toEqual([0, 0, 0, 0])
  w.back()
  for (const id of ['zen-toggle', 'zen-shortcuts', 'send-feedback', 'settings'] as const) await handleAppMenuAction(id)
  expect([zen.toggle, zen.sheet, feedback, emitted].map((f) => f.mock.calls.length)).toEqual([1, 1, 1, 1])
})

it('the question about quitting stands on it: seen, reached by Tab, answered by Enter or Escape', async () => {
  const w = window_(<ConfirmDialog />)
  const field = await w.signIn()
  const ask = (): Promise<boolean> => useConfirmDialogStore.getState().confirm({ title: '1 edit isn’t saved', message: '', confirmLabel: 'Quit without saving', destructive: true, asked: true, overSignIn: true })
  let said: Promise<boolean>
  act(() => { said = ask() })
  const box = (): HTMLElement => page.getByRole('alertdialog')
  expect(box().closest('[inert]')).toBeNull()
  expect(field.closest('[role="dialog"]')!.contains(box())).toBe(true)
  await waitFor(() => expect(box().parentElement!.contains(document.activeElement)).toBe(true))
  for (let i = 0; i < 6; i++) {
    press(document.activeElement!, 'Tab')
    expect(box().parentElement!.contains(document.activeElement)).toBe(true)
  }
  press(document.activeElement!, 'Escape')
  expect(await said!).toBe(false)
  act(() => { said = ask() })
  act(() => (document.activeElement as HTMLElement).blur())
  press(document.body, 'Enter')
  expect(await said!).toBe(true)
  // The screen gone and back meanwhile: the question stays, on top, the cursor on the same button.
  act(() => { said = ask() })
  const yes = (): HTMLElement => page.getByRole('button', { name: 'Quit without saving' })
  const frames = (): Promise<void> => act(async () => { await new Promise((r) => setTimeout(r, 60)) })
  await frames()
  act(() => yes().focus())
  w.back()
  await frames()
  expect(document.activeElement).toBe(yes())
  await w.signIn().catch(() => undefined)
  await frames()
  expect(yes().closest('[inert]')).toBeNull()
  press(document.body, 'Tab')
  expect(box().parentElement!.contains(document.activeElement)).toBe(true)
  act(() => useConfirmDialogStore.getState().close())
})

it('fields for a secret are emptied, one that shows it too; what the app made inert meanwhile stays so', async () => {
  const w = window_(<div data-testid="root"><input data-testid="shown" type="text" data-secret-field="" /><textarea data-testid="lines" data-secret-field="" /><input data-testid="name" /></div>)
  for (const id of ['shown', 'lines', 'name']) fireEvent.change(page.getByTestId(id), { target: { value: 'v' } })
  await w.signIn()
  expect(['shown', 'lines', 'name'].map((id) => (page.getByTestId(id) as HTMLInputElement).value)).toEqual(['', '', 'v'])
  const root = page.getByTestId('root')
  const settle = (): Promise<void> => act(async () => { await new Promise((r) => setTimeout(r, 5)) })
  root.removeAttribute('inert')
  await settle()
  expect(root.hasAttribute('inert')).toBe(true)
  root.setAttribute('inert', '')
  await settle()
  w.back()
  expect(root.hasAttribute('inert')).toBe(true)
})

it('guard: signing in is something done since: a box that was waiting to take the cursor leaves it alone', async () => {
  const w = window_(<textarea aria-label="message" />)
  const box = page.getByLabelText('message')
  box.focus()
  const untouched = stillAsked()
  const typed = stillAsked()
  await w.signIn()
  w.back()
  // The cursor is back where it was: only the screen came and went.
  expect(document.activeElement).toBe(box)
  expect(untouched()).toBe(true)
  const password = await w.signIn()
  press(password, 'x')
  w.back()
  expect(document.activeElement).toBe(box)
  expect(typed()).toBe(false)
})
