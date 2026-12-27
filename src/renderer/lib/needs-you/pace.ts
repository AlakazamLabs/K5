// How often the other servers are asked, for Home's rows and the agents
// that need you: Home's pace while Home is in front (and Settings closed),
// once a minute elsewhere. Their last answer stands about three asks.

import { HOME_POLL_MS } from '@/lib/home-status'
import { usePageViewStore } from '@/stores/page-view'
import { useSettingsStore } from '@/stores/settings'

/** The pace away from Home. */
export const AWAY_POLL_MS = 60_000

/** Home is in front, with Settings closed. */
export function homeInFront(page: string = usePageViewStore.getState().page, settingsOpen: boolean = useSettingsStore.getState().settingsOpen): boolean {
  return page === 'home' && !settingsOpen
}

/** The pace in force. */
export function pollPaceMs(front: boolean): number {
  return front ? HOME_POLL_MS : AWAY_POLL_MS
}

/** How long a server's last answer stands: about three asks at the pace
 *  in force (one missed answer changes nothing). */
export function answerStandsMs(front: boolean): number {
  return 3 * pollPaceMs(front)
}
