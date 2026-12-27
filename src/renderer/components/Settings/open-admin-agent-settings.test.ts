// @vitest-environment jsdom
//
// The link to the admin agent's groups: Settings opens on Permission Cards
// and the group comes into view once the server's answers have drawn it.
import { afterEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))

import { useSettingsStore } from '@/stores/settings'
import { ADMIN_AGENT_QUESTIONS_ROW, openAdminAgentSettings } from './open-admin-agent-settings'
import { QUESTIONS_SETTING_ID } from './sections/AdminAgentQuestionsRow'
import { PERMISSION_CARDS_MANIFEST } from './sections/PermissionCardsSection'

afterEach(() => {
  vi.useRealTimers()
  document.body.innerHTML = ''
})

describe('openAdminAgentSettings', () => {
  it('knows the second switch by its own id', () => {
    expect(ADMIN_AGENT_QUESTIONS_ROW).toBe(QUESTIONS_SETTING_ID)
  })

  it.each(['history', 'rules', 'limits'] as const)('opens the page with %s in view, also when it is drawn a while later', (group) => {
    vi.useFakeTimers()
    const seen = vi.fn()
    Element.prototype.scrollIntoView = seen
    openAdminAgentSettings(group)
    expect(useSettingsStore.getState().settingsOpen).toBe(true)
    expect(useSettingsStore.getState().activeSection).toBe('permission-cards')
    vi.advanceTimersByTime(2000)
    expect(seen).not.toHaveBeenCalled()
    const id = `permission-cards.admin-agent-${group}`
    expect(PERMISSION_CARDS_MANIFEST.map((e) => e.id)).toContain(id)
    document.body.innerHTML = `<section data-settings-id="${id}"></section>`
    vi.advanceTimersByTime(100)
    expect(seen).toHaveBeenCalledTimes(1)
  })
})
