// Desktop mode: who takes it. The room follows the workspace's switch alone;
// the shell only while the room is on screen (Home's empty state, another
// server's room or a chat keep today's top bar).

import { describe, expect, it } from 'vitest'
import { desktopModeFor } from './desktop-mode-context'

describe('desktopModeFor', () => {
  it('guard: Home empty state (room not shown) keeps the top bar; the room keeps its body', () => {
    expect(desktopModeFor({ hasRoom: true, switchOn: true, roomShown: false })).toEqual({ room: true, shell: false })
  })

  it('on with the room on screen: both', () => {
    expect(desktopModeFor({ hasRoom: true, switchOn: true, roomShown: true })).toEqual({ room: true, shell: true })
  })

  it('off, or no room: neither', () => {
    expect(desktopModeFor({ hasRoom: true, switchOn: false, roomShown: true })).toEqual({ room: false, shell: false })
    expect(desktopModeFor({ hasRoom: false, switchOn: true, roomShown: true })).toEqual({ room: false, shell: false })
  })
})
