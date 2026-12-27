// What the edge-line page (edge-line.checks.ts) bundles in place of
// '@/lib/workspace-switch-focus': the real module brings the settings and page
// stores along, and those don't load on a bare page. The last line holds this
// file to the real module's exports and types, so tsc names any export it
// lacks; the page's code can't import a name from it that isn't here.
//
// On this page nothing is hidden, no dialog is open and there is no box to
// put the cursor in.

import type * as WorkspaceSwitchFocus from '@/lib/workspace-switch-focus'
import type * as ThisStub from './edge-line.focus-stub'

export const COMPOSE_WATCH_MS = 10_000
export const isEffectivelyHidden = (): boolean => false
export const findVisibleComposeTextarea = (): null => null
export const focusThreadComposeSlotTextarea = (): boolean => false
export const focusVisibleTerminal = (): boolean => false
export const isModalOpen = (): boolean => false
export const roomIsCovered = (): boolean => false
export const isTypingElsewhere = (): boolean => false
export const preferredWorkspaceSwitchFocus = (): 'off' => 'off'
export const composeBarMayTakeFocus = (): boolean => false
export const focusComposeAfterAttach = (): boolean => false
export const tryFocusPreferredInputInDashboardPane = (): boolean => false
export const tryFocusPreferredWorkspaceInput = (): boolean => false
export const switchedChatShown = (): void => {}
export const applyWorkspaceSwitchFocus = (): void => {}
export const noteCursorGivenBack = (): void => {}
export const installRoomPageSwitchFocus = (): (() => void) => () => {}
export const __resetWorkspaceSwitchFocusForTests = (): void => {}

/** Every export of the real module is here, with a type that fits its own
 *  (tsc names the one that's missing or wrong). */
type Covers<Stub extends typeof WorkspaceSwitchFocus> = Stub
export type CoversWorkspaceSwitchFocus = Covers<typeof ThisStub>
