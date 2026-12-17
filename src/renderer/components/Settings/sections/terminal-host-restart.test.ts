import { describe, expect, it } from 'vitest'
import { PRODUCT_NAME } from '@/lib/brand'
import { DAEMON_ACCESSIBILITY_LINE, DAEMON_HELPER_NAME, daemonAccessibilityLine, HOST_RESTART_NOTICE, HOST_RESTART_WHAT, hostRestartConfirmMessage, hostRestartOutcome, hostRestartView } from './terminal-host-restart'

describe('terminal host restart row', () => {
  it('shows nothing unless the server says a restart is needed', () => {
    expect(hostRestartView(null, false)).toBe('hidden')
    expect(hostRestartView({ restartNeeded: false, origin: 'same_app' }, false)).toBe('hidden')
    expect(hostRestartView({ restartNeeded: false, origin: 'no_host', run: { state: 'done' } }, false)).toBe('hidden')
    expect(hostRestartView({ restartNeeded: true, origin: 'before_switch' }, false)).toBe('needed')
  })

  it('follows a run, and keeps its outcome only in the window that started it', () => {
    expect(hostRestartView({ restartNeeded: true, running: true }, false)).toBe('running')
    expect(hostRestartView({ restartNeeded: false, running: false, run: { state: 'done' } }, true)).toBe('done')
    expect(hostRestartView({ restartNeeded: true, running: false, run: { state: 'failed', error: 'x' } }, true)).toBe('failed')
    expect(hostRestartView({ restartNeeded: true, running: false, run: { state: 'failed', error: 'x' } }, false)).toBe('needed')
  })

  it('says what the run did', () => {
    expect(hostRestartOutcome({ state: 'done', resumed: ['a'], cutMidTurn: 0 })).toBe('The terminal host restarted. 1 main agent resumed its conversation.')
    expect(hostRestartOutcome({ state: 'done', resumed: ['a', 'b'], cutMidTurn: 2, resumeFailed: [['c', 'gone']] })).toBe(
      'The terminal host restarted. 2 main agents resumed their conversations. 2 turns were cut. 1 agent didn’t come back; open its tab to start it.',
    )
    expect(hostRestartOutcome({ state: 'failed', error: 'the old host is still running' })).toBe('The terminal host didn’t restart: the old host is still running.')
    expect(hostRestartOutcome(null)).toBe('')
  })

  it('names the product and its daemon helper', () => {
    expect(HOST_RESTART_NOTICE).toContain(`switch to ${PRODUCT_NAME}`)
    expect(DAEMON_ACCESSIBILITY_LINE).toContain(`${PRODUCT_NAME} Daemon`)
    expect(DAEMON_ACCESSIBILITY_LINE).toContain('Privacy & Security → Accessibility')
  })

  it('names another server in the confirm, never this computer', () => {
    expect(hostRestartConfirmMessage(null)).toBe(HOST_RESTART_WHAT)
    expect(hostRestartConfirmMessage('dharma')).toBe(`On dharma: ${HOST_RESTART_WHAT}`)
  })

  it('names the Show button only where it is shown', () => {
    expect(daemonAccessibilityLine(true)).toContain(`Show ${DAEMON_HELPER_NAME}`)
    expect(daemonAccessibilityLine(false)).not.toContain('Show ')
    expect(daemonAccessibilityLine(false)).toContain(`choose ${DAEMON_HELPER_NAME}, or drag it`)
  })

  it('says what worked only in part', () => {
    expect(hostRestartOutcome({ state: 'done', resumed: [], warnings: ['the old host held no main listener'] })).toBe(
      'The terminal host restarted. 0 main agents resumed their conversations. Note: the old host held no main listener.',
    )
  })
})
