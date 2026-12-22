// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { keepAwakeEntryFor, resetKeepAwakeForTests } from '@/stores/keep-awake'
import { primaryScope } from '@/kessel/server-scope'
import { KEEP_AWAKE_MODES, keepAwakeTone, parseKeepAwakeBody, type KeepAwakeStatus } from '@/lib/keep-awake'
import { CHECKBOX_CLASS, RADIO_CLASS } from '@/components/ui'
import {
  K2_ICON_PX,
  K2_ICON_STROKE,
  MUG_LIQUID_BOTTOM,
  MUG_LIQUID_TOP,
  TOP_BAR_ICON_ACTIVE_CLASS,
  TOP_BAR_ICON_REST_CLASS,
} from '@/components/icons/K2Icons'

const h = vi.hoisted(() => ({
  remote: false,
  daemonCliGet: vi.fn(),
  daemonCliPost: vi.fn(),
}))

vi.mock('@/lib/daemon-cli', async () => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return {
    daemonCliGet: primaryOnly((...a: unknown[]) => h.daemonCliGet(...a)),
    daemonCliPost: primaryOnly((...a: unknown[]) => h.daemonCliPost(...a)),
  }
})

vi.mock('@/stores/connect-host', () => ({
  useConnectHostStore: (sel: (s: { activeHost: 'local' | { id: string } }) => unknown) =>
    sel({ activeHost: h.remote ? { id: 'remote-box' } : 'local' }),
  // The stores drop the window server's entry on a top-switcher change.
  onActiveHostChange: () => () => {},
}))

// The real TimerButton, idle, so its clock glyph can be compared to the mug.
vi.mock('@/stores/timer', () => {
  const idle = {
    status: 'idle',
    visible: true,
    pausedElapsed: 0,
    resumeTime: null,
    startTimer: () => {},
    pauseTimer: () => {},
    resumeTimer: () => {},
    stopTimer: () => {},
    showMemoDialog: false,
  }
  return {
    useTimerStore: (sel: (s: typeof idle) => unknown) => sel(idle),
    getElapsedMs: () => 0,
    formatElapsed: () => '0:00',
  }
})

import KeepAwakeButton from './KeepAwakeButton'
import { FrostCapsule, expectOnPopoverLayer } from '@/test-utils/popover-layer'
import {
  applyAppZoomForTest,
  onScreen,
  relayout,
  resetAppZoomForTest,
  setCssSize,
  setScreenRect,
  setWindowSize,
} from '@/test-utils/app-zoom'
import TimerButton from './TimerButton'

function status(over: Partial<KeepAwakeStatus>): KeepAwakeStatus {
  return {
    mode: 'always',
    state: 'lid_closed_ok',
    label: 'Awake, lid closed OK (on power)',
    detail: 'Stays awake with the lid closed while on power.',
    held: true,
    lidHeld: true,
    workingSessions: 0,
    powerSource: { onAc: true, batteryPercent: 90 },
    batteryFloorPercent: 20,
    alsoOnBattery: false,
    lidClosed: true,
    lidSwitch: true,
    lidSetup: 'ready',
    lidSetupDetail: '',
    canSetUp: false,
    canApproveLid: false,
    canChange: true,
    lidDialogDeclined: false,
    platform: 'macos',
    ...over,
  }
}

const NOT_SET_UP = 'Lid closed will still sleep: the power helper is not set up on this Mac'
const SET_UP_HINT = 'Set up installs a small helper. macOS asks once for an admin password.'
const ASK_AN_ADMIN = 'An admin sets up the power helper, in K2 on the host Mac.'
const SET_UP_NOTE = 'Not set up yet. Set up installs a small helper. macOS asks once for your password.'

/** One fixture per daemon state, with the daemon's own words. */
const STATES: { name: string; s: KeepAwakeStatus; tone: string }[] = [
  {
    name: 'off',
    s: status({ mode: 'off', state: 'off', label: 'Keep awake: off', detail: 'This computer sleeps as usual.', held: false, lidHeld: false }),
    tone: 'off',
  },
  {
    name: 'waiting',
    s: status({
      mode: 'working',
      state: 'waiting',
      label: 'Keep awake: waiting for agents',
      detail: 'Not holding. It holds while any agent is working, and for 1 minute after.',
      held: false,
      lidHeld: false,
    }),
    tone: 'armed',
  },
  { name: 'lid closed on power', s: status({}), tone: 'held' },
  {
    name: 'lid closed on battery',
    s: status({
      label: 'Awake, lid closed OK (on battery)',
      detail: 'Stays awake with the lid closed until the battery reaches 20%. Closed in a bag, a laptop can get hot.',
      powerSource: { onAc: false, batteryPercent: 64 },
      alsoOnBattery: true,
    }),
    tone: 'held',
  },
  {
    name: 'lid open only (not set up, local admin)',
    s: status({
      state: 'lid_open_only',
      label: 'Awake (lid open only)',
      detail: NOT_SET_UP,
      lidHeld: false,
      lidSetup: 'needs_setup',
      lidSetupDetail: SET_UP_HINT,
      canSetUp: true,
      canApproveLid: true,
    }),
    tone: 'held',
  },
  {
    name: 'lid open only (not set up, member or remote)',
    s: status({
      state: 'lid_open_only',
      label: 'Awake (lid open only)',
      detail: NOT_SET_UP,
      lidHeld: false,
      lidSetup: 'needs_setup',
      lidSetupDetail: ASK_AN_ADMIN,
    }),
    tone: 'held',
  },
  {
    name: 'lid open only (switch off)',
    s: status({
      state: 'lid_open_only',
      label: 'Awake (lid open only)',
      detail: 'Lid closed will still sleep: "Also with the lid closed" is off',
      lidHeld: false,
      lidClosed: false,
      lidSetup: 'needs_setup',
      lidSetupDetail: SET_UP_HINT,
      canSetUp: true,
      canApproveLid: true,
    }),
    tone: 'held',
  },
  {
    name: 'paused',
    s: status({
      state: 'paused',
      label: 'Paused: battery below 20%',
      detail: 'On battery below 20%, K2 lets this computer sleep.',
      held: false,
      lidHeld: false,
      powerSource: { onAc: false, batteryPercent: 12 },
    }),
    tone: 'warn',
  },
  {
    name: 'limited (Linux, no session)',
    s: status({
      state: 'limited',
      label: 'Keep awake: limited (no session)',
      detail: 'No login session on this machine, so the system refused the sleep lock.',
      held: false,
      lidHeld: false,
      platform: 'linux',
    }),
    tone: 'warn',
  },
  {
    name: 'Windows lid action',
    s: status({
      state: 'lid_open_only',
      label: 'Awake (lid open only)',
      detail:
        "Lid closed will still sleep: the power plan's lid action is Sleep. Control Panel → Hardware and Sound → Power Options → Choose what closing the lid does → When I close the lid → set \"Plugged in\" (and \"On battery\" if you want) to Do nothing → Save changes.",
      lidHeld: false,
      lidSwitch: false,
      lidClosed: false,
      platform: 'windows',
    }),
    tone: 'held',
  },
  {
    name: 'error',
    s: status({
      state: 'error',
      label: 'Keep awake: not held',
      detail: 'The system refused: IOPMAssertionCreateWithName returned 0xe00002c1',
      held: false,
      lidHeld: false,
    }),
    tone: 'warn',
  },
]

beforeEach(() => {
  cleanup()
  // The earlier top bar (no Home | Server bar): the label without a server.
  localStorage.setItem('k2.nav.homeServer', '0')
  h.remote = false
  h.daemonCliGet.mockReset()
  h.daemonCliPost.mockReset()
  resetKeepAwakeForTests()
})

async function renderWith(s: KeepAwakeStatus): Promise<HTMLElement> {
  h.daemonCliGet.mockResolvedValue({ keepAwake: s })
  render(<KeepAwakeButton />)
  const button = await screen.findByTestId('keep-awake')
  return button
}

describe('KeepAwakeButton', () => {
  it('opens on the popover layer, out of the frosted top-bar capsule; inside clicks keep it, outside or Esc close it', async () => {
    h.daemonCliGet.mockResolvedValue({ keepAwake: STATES[0].s })
    render(
      <FrostCapsule>
        <KeepAwakeButton />
      </FrostCapsule>,
    )
    const button = await screen.findByTestId('keep-awake')
    fireEvent.click(button)
    const menu = await screen.findByTestId('keep-awake-menu')
    expectOnPopoverLayer(menu)
    fireEvent.mouseDown(menu)
    expect(screen.queryByTestId('keep-awake-menu')).not.toBeNull()
    fireEvent.mouseDown(document.body)
    expect(screen.queryByTestId('keep-awake-menu')).toBeNull()
    fireEvent.click(button)
    await screen.findByTestId('keep-awake-menu')
    fireEvent.keyDown(document, { key: 'Escape' })
    expect(screen.queryByTestId('keep-awake-menu')).toBeNull()
  })

  it('asks the window server for power/status', async () => {
    await renderWith(STATES[0].s)
    expect(h.daemonCliGet).toHaveBeenCalledWith('power/status')
  })

  for (const { name, s, tone } of STATES) {
    it(`renders the daemon's honest state: ${name}`, async () => {
      const button = await renderWith(s)
      expect(button.getAttribute('aria-label')).toBe(`Keep awake: ${s.label}`)
      expect(button.getAttribute('data-state')).toBe(s.state)
      expect(button.getAttribute('data-tone')).toBe(tone)
      expect(keepAwakeTone(s)).toBe(tone)

      fireEvent.click(button)
      const menu = await screen.findByTestId('keep-awake-menu')
      expect(screen.getByTestId('keep-awake-label').textContent).toBe(s.label)
      expect(screen.getByTestId('keep-awake-detail').textContent).toBe(s.detail)
      const checked = Array.from(menu.querySelectorAll<HTMLInputElement>('input[type="radio"]')).filter((el) => el.checked)
      expect(checked.map((el) => el.getAttribute('data-testid'))).toEqual([`keep-awake-mode-${s.mode}`])
      const lid = screen.queryByTestId('keep-awake-lid') as HTMLInputElement | null
      expect(lid !== null).toBe(s.lidSwitch)
      if (lid) expect(lid.checked).toBe(s.lidClosed)
      const needsSetup = s.lidClosed && s.lidSetup === 'needs_setup'
      expect(screen.queryByTestId('keep-awake-setup') !== null).toBe(needsSetup && s.canSetUp)
      if (needsSetup) {
        // The status above already says the lid will still sleep: the note
        // says only what Set up does, or who can run it.
        const note = screen.getByTestId('keep-awake-lid-note').textContent ?? ''
        expect(note).not.toMatch(/lid closed will still sleep/i)
        expect(note).toBe(s.canSetUp ? SET_UP_NOTE : `Not set up yet. ${s.lidSetupDetail}`)
      }
      // The old dialog button and its words are gone from the menu.
      expect(screen.queryByTestId('keep-awake-approve')).toBeNull()
      expect(menu.textContent).not.toMatch(/admin dialog/i)
      expect(screen.queryByTestId('keep-awake-battery') !== null).toBe(s.platform === 'macos')
    })
  }

  it('uses the square radio and checkbox, not native rounded controls', async () => {
    const button = await renderWith(STATES[2].s)
    fireEvent.click(button)
    const menu = await screen.findByTestId('keep-awake-menu')
    expect(menu.getAttribute('role')).toBe('dialog')
    const group = screen.getByRole('radiogroup', { name: 'Keep awake mode' })
    const radios = screen.getAllByRole('radio')
    expect(radios.length).toBe(KEEP_AWAKE_MODES.length)
    for (const m of KEEP_AWAKE_MODES) {
      const radio = screen.getByTestId(`keep-awake-mode-${m.mode}`) as HTMLInputElement
      expect(group.contains(radio)).toBe(true)
      expect(radio.type).toBe('radio')
      expect(radio.name).toBe('keep-awake-mode')
      expect(radio.classList.contains(RADIO_CLASS)).toBe(true)
      expect(radio.classList.contains('k2-radio')).toBe(true)
      expect(screen.getByRole('radio', { name: m.label })).toBe(radio)
    }
    expect(screen.getByRole('radio', { checked: true })).toBe(screen.getByTestId('keep-awake-mode-always'))
    const battery = screen.getByTestId('keep-awake-battery') as HTMLInputElement
    expect(battery.type).toBe('checkbox')
    expect(battery.classList.contains(CHECKBOX_CLASS)).toBe(true)
    expect(battery.classList.contains('k2-checkbox')).toBe(true)
    expect(menu.querySelector('.rounded-full')).toBeNull()
  })

  describe('mug icon', () => {
    const FILLS: { mode: KeepAwakeStatus['mode']; s: KeepAwakeStatus; fill: string }[] = [
      { mode: 'off', s: STATES[0].s, fill: 'none' },
      { mode: 'working', s: STATES[1].s, fill: 'half' },
      { mode: 'always', s: STATES[2].s, fill: 'full' },
    ]

    for (const { mode, s, fill } of FILLS) {
      it(`${mode} draws the mug ${fill === 'none' ? 'empty' : fill}`, async () => {
        expect(s.mode).toBe(mode)
        await renderWith(s)
        const icon = screen.getByTestId('keep-awake-icon')
        expect(icon.getAttribute('data-fill')).toBe(fill)
        // Icon style A3: Lucide `coffee`, squared body.
        expect(icon.getAttribute('data-k2-icon')).toBe('mug')
        expect(icon.querySelector('[data-testid="keep-awake-body"]')?.getAttribute('d')).toBe('M3 8h14v13H3Z')
        const liquid = icon.querySelector('[data-testid="keep-awake-liquid"]')
        if (fill === 'none') {
          expect(liquid).toBeNull()
          return
        }
        expect(liquid).not.toBeNull()
        const surface = liquid as Element
        // Primary theme token, never a hex.
        expect(surface.getAttribute('fill')).toBe('var(--color-accent)')
        // Inside the body, from the bottom up to the mode's level: full is
        // the rim, half is halfway.
        const top = Number(surface.getAttribute('y'))
        const bottom = top + Number(surface.getAttribute('height'))
        expect(bottom).toBe(MUG_LIQUID_BOTTOM)
        expect(top).toBe(fill === 'full' ? MUG_LIQUID_TOP.full : MUG_LIQUID_TOP.half)
        expect(MUG_LIQUID_TOP.half).toBe((MUG_LIQUID_TOP.full + MUG_LIQUID_BOTTOM) / 2)
      })
    }

    it('uses the timer icon stroke, caps, joins and box (A3: 16px, 1.75, square caps, mitred joins)', async () => {
      render(<TimerButton />)
      const timer = screen.getByTestId('timer-icon')
      await renderWith(STATES[2].s)
      const mug = screen.getByTestId('keep-awake-icon')
      expect([
        timer.getAttribute('width'),
        timer.getAttribute('stroke-width'),
        timer.getAttribute('stroke-linecap'),
        timer.getAttribute('stroke-linejoin'),
      ]).toEqual([String(K2_ICON_PX), String(K2_ICON_STROKE), 'square', 'miter'])
      for (const attr of ['width', 'stroke-width', 'stroke-linecap', 'stroke-linejoin', 'viewBox', 'class']) {
        expect([attr, mug.getAttribute(attr)]).toEqual([attr, timer.getAttribute(attr)])
      }
    })
  })

  it('colour: Off rests like the other top-bar icons; any other mode is the brighter active colour', async () => {
    const seen = new Set<string>()
    for (const { s: st, tone } of STATES) {
      const button = await renderWith(st)
      const want =
        tone === 'off' ? TOP_BAR_ICON_REST_CLASS : tone === 'warn' ? null : TOP_BAR_ICON_ACTIVE_CLASS
      if (want !== null) {
        for (const cls of want.split(' ')) expect([tone, cls, button.classList.contains(cls)]).toEqual([tone, cls, true])
        expect(button.getAttribute('data-tone')).toBe(tone)
        seen.add(tone)
      }
      if (tone !== 'off') expect([tone, st.mode === 'off']).toEqual([tone, false])
      // Each state is a fresh server answer: without the reset the next
      // render shows this state's cached entry before its own fetch lands.
      cleanup()
      resetKeepAwakeForTests()
    }
    expect([...seen].sort()).toEqual(['armed', 'held', 'off'])
  })

  it('renders nothing until the server answers (an older server)', async () => {
    h.daemonCliGet.mockRejectedValue(new Error('404 Not Found'))
    const { container } = render(<KeepAwakeButton />)
    await waitFor(() => expect(h.daemonCliGet).toHaveBeenCalledTimes(1))
    expect(container.innerHTML).toBe('')
  })

  it('sends the chosen mode and shows the daemon answer, never Set up', async () => {
    const button = await renderWith(STATES[0].s)
    const after = status({
      state: 'lid_open_only',
      label: 'Awake (lid open only)',
      detail: NOT_SET_UP,
      lidHeld: false,
      lidSetup: 'needs_setup',
      lidSetupDetail: SET_UP_HINT,
      canSetUp: true,
      canApproveLid: true,
      message: NOT_SET_UP,
    })
    h.daemonCliPost.mockResolvedValue({ success: true, keepAwake: after })
    fireEvent.click(button)
    await act(async () => {
      fireEvent.click(await screen.findByTestId('keep-awake-mode-always'))
    })
    expect(h.daemonCliPost).toHaveBeenCalledTimes(1)
    expect(h.daemonCliPost).toHaveBeenCalledWith('power/keep-awake', { mode: 'always' })
    await waitFor(() => expect(screen.getByTestId('keep-awake-label').textContent).toBe('Awake (lid open only)'))
    expect(screen.getByTestId('keep-awake').getAttribute('aria-label')).toBe('Keep awake: Awake (lid open only)')
    // Not set up is offered, not run.
    expect(screen.getByTestId('keep-awake-setup')).not.toBeNull()
    expect(h.daemonCliPost).not.toHaveBeenCalledWith('power/helper', expect.anything())
  })

  it('a mode change in flight never says an admin dialog is open', async () => {
    const button = await renderWith(STATES[0].s)
    let resolve: (v: unknown) => void = () => {}
    h.daemonCliPost.mockReturnValue(new Promise((r) => (resolve = r)))
    fireEvent.click(button)
    await act(async () => {
      fireEvent.click(await screen.findByTestId('keep-awake-mode-working'))
    })
    expect(keepAwakeEntryFor(primaryScope().id).busy).toBe(true)
    const menu = screen.getByTestId('keep-awake-menu')
    expect(menu.textContent).not.toMatch(/admin|password/i)
    expect(screen.queryByTestId('keep-awake-setting-up')).toBeNull()
    await act(async () => resolve({ success: true, keepAwake: STATES[1].s }))
  })

  it('Also with the lid closed goes to the daemon as a setting, never Set up', async () => {
    const off = STATES.find((x) => x.name === 'lid open only (switch off)')
    if (!off) throw new Error('fixture missing')
    const button = await renderWith(off.s)
    h.daemonCliPost.mockResolvedValue({ success: true, keepAwake: STATES[2].s })
    fireEvent.click(button)
    const lid = (await screen.findByTestId('keep-awake-lid')) as HTMLInputElement
    expect(lid.type).toBe('checkbox')
    expect(lid.classList.contains(CHECKBOX_CLASS)).toBe(true)
    expect(lid.classList.contains('k2-checkbox')).toBe(true)
    expect(lid.checked).toBe(false)
    expect(screen.getByTestId('keep-awake-lid-note').textContent).toBe(
      'Off: Keep awake holds with the lid open only. Lid closed will still sleep.',
    )
    expect(screen.queryByTestId('keep-awake-setup')).toBeNull()
    await act(async () => {
      fireEvent.click(lid)
    })
    expect(h.daemonCliPost).toHaveBeenCalledTimes(1)
    expect(h.daemonCliPost).toHaveBeenCalledWith('power/keep-awake', { lidClosed: true })
    await waitFor(() => expect((screen.getByTestId('keep-awake-lid') as HTMLInputElement).checked).toBe(true))
  })

  it('Set up posts power/helper and shows the answer', async () => {
    const button = await renderWith(STATES[4].s)
    h.daemonCliPost.mockResolvedValue({ success: true, message: 'Power helper set up.', keepAwake: STATES[2].s })
    fireEvent.click(button)
    expect(screen.getByTestId('keep-awake-lid-note').textContent).toBe(SET_UP_NOTE)
    await act(async () => {
      fireEvent.click(await screen.findByTestId('keep-awake-setup'))
    })
    expect(h.daemonCliPost).toHaveBeenCalledWith('power/helper', { action: 'setup' })
    await waitFor(() =>
      expect(screen.getByTestId('keep-awake-label').textContent).toBe('Awake, lid closed OK (on power)'),
    )
    expect(keepAwakeEntryFor(primaryScope().id).settingUp).toBe(false)
  })

  it('a Member or a remote client sees who can set it up, and no Set up button', async () => {
    h.remote = true
    const button = await renderWith(STATES[5].s)
    fireEvent.click(button)
    expect(screen.queryByTestId('keep-awake-setup')).toBeNull()
    expect(screen.getByTestId('keep-awake-lid-note').textContent).toBe(`Not set up yet. ${ASK_AN_ADMIN}`)
  })

  it('Also on battery goes to the daemon (shared with wake)', async () => {
    const button = await renderWith(STATES[2].s)
    h.daemonCliPost.mockResolvedValue({ success: true, keepAwake: { ...STATES[2].s, alsoOnBattery: true } })
    fireEvent.click(button)
    await act(async () => {
      fireEvent.click(await screen.findByTestId('keep-awake-battery'))
    })
    expect(h.daemonCliPost).toHaveBeenCalledWith('power/keep-awake', { onBattery: true })
  })

  it('says a remote host is the one kept awake', async () => {
    h.remote = true
    const button = await renderWith(STATES[2].s)
    fireEvent.click(button)
    expect((await screen.findByTestId('keep-awake-menu')).textContent).toContain(
      'This keeps the host awake, not this laptop.',
    )
  })

  // A body that is not `{ keepAwake }` (another route's body on a desynced
  // socket, an error envelope) must leave the button hidden, not crash on
  // `status.mode`.
  for (const [name, body] of [
    ['{}', {}],
    ['null', null],
    ['a usage body', { harnesses: [] }],
    ['a list body', []],
    ['keepAwake without a mode', { keepAwake: { label: 'x', state: 'off' } }],
  ] as Array<[string, unknown]>) {
    it(`stays hidden for ${name}`, async () => {
      h.daemonCliGet.mockResolvedValue(body)
      render(<KeepAwakeButton />)
      await waitFor(() => {
        expect(h.daemonCliGet).toHaveBeenCalledWith('power/status')
        expect(keepAwakeEntryFor(primaryScope().id).error).toBe('Error: power/status: response has no keepAwake')
      })
      expect(keepAwakeEntryFor(primaryScope().id).status).toBeNull()
      expect(screen.queryByTestId('keep-awake')).toBeNull()
    })
  }
})

describe('a Member on the window’s server (0.43.2 Q3: route floor Admin)', () => {
  it('sees Keep awake read-only and sends nothing', async () => {
    const button = await renderWith({ ...STATES[2].s, canChange: false })
    fireEvent.click(button)
    expect((await screen.findByTestId('keep-awake-read-only')).textContent).toBe(
      'Only an Admin or Owner of this server can change Keep awake.',
    )
    for (const id of ['keep-awake-mode-off', 'keep-awake-mode-working', 'keep-awake-mode-always', 'keep-awake-lid', 'keep-awake-battery']) {
      expect([id, (screen.getByTestId(id) as HTMLInputElement).disabled]).toEqual([id, true])
    }
    await act(async () => {
      fireEvent.click(screen.getByTestId('keep-awake-mode-off'))
    })
    expect(h.daemonCliPost).not.toHaveBeenCalled()
  })

  it('an Admin (canChange) gets live controls and no read-only line', async () => {
    const button = await renderWith({ ...STATES[2].s, canChange: true })
    fireEvent.click(button)
    expect((await screen.findByTestId('keep-awake-mode-off') as HTMLInputElement).disabled).toBe(false)
    expect(screen.queryByTestId('keep-awake-read-only')).toBeNull()
  })
})

// With the app zoomed in (Cmd+=), the menu opened right of and below the
// mug and ran off the window: it was placed from the mug's on-screen rect
// (window px) and clamped to innerWidth (window px), then drawn in CSS px,
// which the zoom scales up again.
describe('KeepAwakeButton under the app zoom', () => {
  const WIN = { width: 1400, height: 900 }
  /** The menu's CSS size (its `w-[280px]` and a typical height). */
  const MENU = { width: 280, height: 320 }

  async function openAt(z: number, mug: { right: number }): Promise<{ menu: HTMLElement; anchor: DOMRect }> {
    setWindowSize(WIN.width, WIN.height)
    applyAppZoomForTest(z)
    h.daemonCliGet.mockResolvedValue({ keepAwake: STATES[2].s })
    render(
      <FrostCapsule>
        <KeepAwakeButton />
      </FrostCapsule>,
    )
    const button = await screen.findByTestId('keep-awake')
    const wrap = button.parentElement
    if (!wrap) throw new Error('no anchor around the mug')
    // The mug in the top bar: 24 CSS px square, 6 CSS px from the top.
    setScreenRect(wrap, { left: mug.right - 24 * z, top: 6 * z, width: 24 * z, height: 24 * z })
    fireEvent.click(button)
    const menu = await screen.findByTestId('keep-awake-menu')
    setCssSize(menu, MENU, z)
    relayout()
    return { menu, anchor: wrap.getBoundingClientRect() }
  }

  for (const z of [1, 1.25, 1.5]) {
    it(`at ${z * 100}%: opens just under the mug, right edges lined up, inside the window`, async () => {
      try {
        const { menu, anchor } = await openAt(z, { right: WIN.width - 60 })
        const box = onScreen(menu, MENU, z)
        // 4 CSS px gap under the mug.
        expect(box.top).toBeCloseTo(anchor.bottom + 4 * z, 5)
        expect(box.right).toBeCloseTo(anchor.right, 5)
        expect(box.left).toBeGreaterThanOrEqual(0)
        expect(box.right).toBeLessThanOrEqual(WIN.width)
        expect(box.bottom).toBeLessThanOrEqual(WIN.height)
      } finally {
        resetAppZoomForTest()
      }
    })
  }

  it('at 150%, a mug near the left edge: the menu is pushed right to stay inside the window (8 CSS px margin)', async () => {
    const z = 1.5
    try {
      const { menu, anchor } = await openAt(z, { right: 100 })
      const box = onScreen(menu, MENU, z)
      expect(box.left).toBeCloseTo(8 * z, 5)
      expect(box.top).toBeCloseTo(anchor.bottom + 4 * z, 5)
      expect(box.right).toBeLessThanOrEqual(WIN.width)
    } finally {
      resetAppZoomForTest()
    }
  })
})

describe('parseKeepAwakeBody', () => {
  it('keeps a full status as it is', () => {
    for (const { s } of STATES) {
      expect(parseKeepAwakeBody(JSON.parse(JSON.stringify({ success: true, keepAwake: s })))).toEqual(s)
    }
  })

  it('reads canChange; a daemon before 0.43.2 (no field, Member floor) reads true', () => {
    const { canChange: _drop, ...old } = STATES[0].s
    const parsedOld = parseKeepAwakeBody({ keepAwake: old })
    if (!parsedOld) throw new Error('old body did not parse')
    expect(parsedOld.canChange).toBe(true)
    const parsedMember = parseKeepAwakeBody({ keepAwake: { ...STATES[0].s, canChange: false } })
    if (!parsedMember) throw new Error('member body did not parse')
    expect(parsedMember.canChange).toBe(false)
  })
})

describe('Set up: the wait and its outcome, under the button', () => {
  const DECLINED = 'Lid closed will still sleep. The admin dialog was declined.'
  const FAILED = 'Lid closed will still sleep. Helper install failed: exit 1'

  async function openNeedingSetup(): Promise<HTMLElement> {
    const button = await renderWith(STATES[4].s)
    fireEvent.click(button)
    return screen.findByTestId('keep-awake-setup')
  }

  it('guard: while the password prompt is open the button stays, says so, and ignores presses', async () => {
    const setup = await openNeedingSetup()
    let resolve: (v: unknown) => void = () => {}
    h.daemonCliPost.mockReturnValue(new Promise((r) => (resolve = r)))
    await act(async () => {
      fireEvent.click(setup)
    })
    const busy = screen.getByTestId('keep-awake-setup')
    expect(busy.getAttribute('aria-disabled')).toBe('true')
    expect(busy.getAttribute('aria-busy')).toBe('true')
    // Not the shared disabled look: focus and the label's colour stay.
    expect((busy as HTMLButtonElement).disabled).toBe(false)
    expect(busy.textContent).toBe('Waiting for password…')
    expect(busy.querySelector('[data-k2-spinner]')).not.toBeNull()
    expect(screen.getByTestId('keep-awake-setup-hint').textContent).toBe('macOS shows it in a separate window.')
    expect(screen.queryByTestId('keep-awake-setting-up')).toBeNull()
    await act(async () => {
      fireEvent.click(busy)
    })
    expect(h.daemonCliPost).toHaveBeenCalledTimes(1)
    await act(async () => resolve({ success: false, message: DECLINED, keepAwake: { ...STATES[4].s, message: DECLINED } }))
    expect(screen.getByTestId('keep-awake-setup').getAttribute('aria-busy')).toBeNull()
    expect(screen.queryByTestId('keep-awake-setup-hint')).toBeNull()
  })

  it('guard: a cancelled prompt is the neutral line; a failure replaces it in the error colour, with its cause', async () => {
    const setup = await openNeedingSetup()
    h.daemonCliPost.mockResolvedValueOnce({ success: false, message: DECLINED, keepAwake: { ...STATES[4].s, message: DECLINED } })
    await act(async () => {
      fireEvent.click(setup)
    })
    const declined = await screen.findByTestId('keep-awake-setup-result')
    expect(declined.getAttribute('data-result')).toBe('declined')
    expect(declined.textContent).toBe('You cancelled the password prompt. Press Set up to try again.')
    expect(declined.className).toContain('--color-text-secondary')
    // The daemon's words stay out of the status block.
    expect(screen.queryByTestId('keep-awake-message')).toBeNull()

    h.daemonCliPost.mockResolvedValueOnce({ success: false, message: FAILED, keepAwake: { ...STATES[4].s, message: FAILED } })
    await act(async () => {
      fireEvent.click(screen.getByTestId('keep-awake-setup'))
    })
    await waitFor(() => expect(screen.getByTestId('keep-awake-setup-result').getAttribute('data-result')).toBe('failed'))
    expect(screen.getAllByTestId('keep-awake-setup-result')).toHaveLength(1)
    const failed = screen.getByTestId('keep-awake-setup-result')
    expect(failed.querySelector('p')?.textContent).toBe("Set up didn't finish. Press Set up to try again.")
    expect(failed.querySelector('p')?.className).toContain('--color-status-error-text')
    expect(screen.getByTestId('keep-awake-setup-reason').textContent).toBe('Helper install failed: exit 1')
    expect(screen.queryByTestId('keep-awake-error')).toBeNull()
  })

  it('guard: done shows the tick and "Lid closed is set up."; the button goes and the note says when it works', async () => {
    const setup = await openNeedingSetup()
    h.daemonCliPost.mockResolvedValueOnce({ success: true, message: 'Power helper set up.', keepAwake: STATES[2].s })
    await act(async () => {
      fireEvent.click(setup)
    })
    const done = await screen.findByTestId('keep-awake-setup-result')
    expect(done.getAttribute('data-result')).toBe('done')
    expect(done.textContent).toBe('Lid closed is set up.')
    expect(done.querySelector('svg')).not.toBeNull()
    expect(done.querySelector('span')?.className).toContain('--color-status-ok-soft')
    expect(screen.queryByTestId('keep-awake-setup')).toBeNull()
    expect(screen.getByTestId('keep-awake-lid-note').textContent).toBe('Works while Keep awake is on.')
  })

  it('guard: closing the menu forgets the outcome', async () => {
    const setup = await openNeedingSetup()
    h.daemonCliPost.mockResolvedValueOnce({ success: false, message: DECLINED, keepAwake: STATES[4].s })
    await act(async () => {
      fireEvent.click(setup)
    })
    await screen.findByTestId('keep-awake-setup-result')
    fireEvent.keyDown(document, { key: 'Escape' })
    expect(keepAwakeEntryFor(primaryScope().id).setupResult).toBe(null)
  })
})
