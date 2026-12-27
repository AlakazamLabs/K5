// Open Settings → Permission Cards with one of the admin agent's groups in
// view: what it did, its rules or its limits, or its second switch. On a server without them the
// page still opens.

import { useSettingsStore } from '@/stores/settings'
import { revealSetting } from './settings-reveal'

export const ADMIN_AGENT_HISTORY_ROW = 'permission-cards.admin-agent-history'
export const ADMIN_AGENT_RULES_ROW = 'permission-cards.admin-agent-rules'
export const ADMIN_AGENT_LIMITS_ROW = 'permission-cards.admin-agent-limits'
/** The second switch's row (`QUESTIONS_SETTING_ID`; a test keeps them the same). */
export const ADMIN_AGENT_QUESTIONS_ROW = 'permission-cards.admin-agent-questions'

const ROWS = { history: ADMIN_AGENT_HISTORY_ROW, rules: ADMIN_AGENT_RULES_ROW, limits: ADMIN_AGENT_LIMITS_ROW, questions: ADMIN_AGENT_QUESTIONS_ROW } as const

/** The groups wait for the server's answers, so look for about five seconds
 *  rather than the half second a plain row takes. */
const REVEAL_FRAMES = 300

export function openAdminAgentSettings(group: keyof typeof ROWS = 'history'): void {
  useSettingsStore.getState().openSettings('permission-cards')
  revealSetting(ROWS[group], REVEAL_FRAMES)
}
