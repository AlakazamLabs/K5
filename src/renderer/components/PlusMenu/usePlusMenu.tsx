// Opening the + panel from a button: the tab bar's + and the Desktop dock's +
// both use this. A click takes the one press of this opening (where the
// window is: lib/press.ts) before anything is waited for, reads the facts
// as they are then (the presets, loaded first if nothing has loaded them;
// the default agent for the folder; the server's gates) and opens the
// panel, unless something changed while the presets loaded. A second click
// on the same + closes it, as does another room.

import { useCallback, useEffect, useId, useRef, useState, type ReactNode } from 'react'
import type { Room } from '@/stores/room'
import { usePresetsStore } from '@/stores/presets'
import { takePress } from '@/lib/press'
import { PlusMenuPanel, type PlusMenuPanelProps } from './PlusMenuPanel'
import { defaultPresetIdForCwd, plusChords, plusGates, type PlusTarget } from './plus-menu-actions'
import type { PlusMenuInput } from './plus-menu-model'
import { newPlusMenuOn, useOldPlusList } from './old-plus-list'

type Session = Omit<PlusMenuPanelProps, 'onClose' | 'prefer' | 'room' | 'id'>

export interface PlusMenuOpener {
  /** The +'s click: opens the panel, or closes it when it is open. */
  toggle(e: React.MouseEvent<HTMLElement>): Promise<void>
  isOpen: boolean
  /** The +'s `aria-controls`, while the panel is open. */
  controls: string | undefined
  /** Render this beside the + (it portals itself). */
  panel: ReactNode
}

export function usePlusMenu(opts: {
  room: Room
  /** Where picks open, read at the click. */
  target: () => PlusTarget
  prefer?: 'down' | 'up'
  extraApps?: PlusMenuInput['extraApps']
  /** Told when the panel opens and closes (the dock stays shown meanwhile). */
  onOpenChange?: (open: boolean) => void
}): PlusMenuOpener {
  const { room, prefer, extraApps } = opts
  const [session, setSession] = useState<Session | null>(null)
  const openRef = useRef(false)
  /** Each open counts up; a presets load that comes back after a close (or a
   *  later open) opens nothing. */
  const opening = useRef(0)
  const optsRef = useRef(opts)
  optsRef.current = opts
  const roomRef = useRef(room)

  const close = useCallback(() => {
    if (!openRef.current) return
    openRef.current = false
    opening.current++
    setSession(null)
    optsRef.current.onOpenChange?.(false)
  }, [])

  // Gone while open (or while the presets load): say it's closed.
  useEffect(
    () => () => {
      if (!openRef.current) return
      openRef.current = false
      opening.current++
      optsRef.current.onOpenChange?.(false)
    },
    [],
  )

  const oldList = useOldPlusList()
  // Another room for this +: what is open belongs to the one before, the
  // panel or the list as before.
  useEffect(() => {
    if (roomRef.current === room) return
    roomRef.current = room
    close()
    oldList.close()
  }, [room, close, oldList])

  const toggle = useCallback(
    async (e: React.MouseEvent<HTMLElement>) => {
      if (openRef.current) {
        close()
        return
      }
      if (!newPlusMenuOn()) return oldList.open(e, optsRef.current)
      oldList.close()
      const anchor = e.currentTarget
      const altAtOpen = e.altKey
      const target = optsRef.current.target()
      const press = takePress(room, { cwd: target.cwd, group: target.group })
      openRef.current = true
      const ticket = ++opening.current
      optsRef.current.onOpenChange?.(true)
      // The agent list is loaded by the launch bar; with the bar hidden (a
      // fresh install) nothing has loaded it yet. Load it here first. If it
      // can't load, the panel opens without agents, never not at all.
      if (!usePresetsStore.getState().presetsLoaded) {
        // Something changes meanwhile: it says closed at once, not after the load.
        const stopWaiting = press.onGone(() => {
          if (ticket === opening.current) close()
        })
        await usePresetsStore.getState().fetchPresets().catch(() => {})
        stopWaiting()
      }
      if (!openRef.current || ticket !== opening.current) return
      // Elsewhere by now: it opens nothing.
      if (press.gone()) return close()
      const presets = usePresetsStore.getState().presets
      setSession({
        anchor,
        target,
        press,
        presets,
        defaultPresetId: defaultPresetIdForCwd(room, target.cwd, presets),
        gates: plusGates(room),
        chords: plusChords(),
        altAtOpen,
      })
    },
    [close, room, oldList],
  )

  const id = useId()
  const panel = session ? <PlusMenuPanel {...session} id={id} room={room} prefer={prefer} extraApps={extraApps} onClose={close} /> : null
  return { toggle, isOpen: session !== null, controls: session ? id : undefined, panel }
}
