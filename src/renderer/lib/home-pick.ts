// A pick in Home: a row or a tile (or a key, ⌘1–9, ⌘K) that opens what it
// names: an agent here, another server's agent (its room, or a window
// switch), a person or a channel, a Grok Bot, or the one already open. What
// answers to a pick (the collapsed sidebar slid out: it goes, unless the
// pointer is over it) listens with `useHomePick`.
//
//   - Said by the opening itself (`announceHomePick`): lib/home-open's
//     `openHomeRow`, a chat row's or a Grok Bot's open, a click on an agent
//     row of this server. A row or tile that can't open (gone, no access,
//     another server's Grok Bot on the web page) says nothing.
//   - And whatever Home has open changing by any other path (⌘K, a link):
//     `homeOpenTargetKey` is the window's open agent, the room on screen, the
//     open chat and the open Grok Bot, in one string.

import { useEffect, useRef } from 'react'
import { useProjectsStore } from '@/stores/projects'
import { useHomeRoomsStore } from '@/stores/home-rooms'
import { useHomeChatStore } from '@/stores/home-chat'
import { useGrokBotsStore } from '@/stores/grokbots'

const listeners = new Set<() => void>()

/** Something in Home was picked and opens now. */
export function announceHomePick(): void {
  for (const fn of [...listeners]) fn()
}

/** Called on every announced pick. Returns the unsubscribe. */
export function onHomePick(fn: () => void): () => void {
  listeners.add(fn)
  return () => {
    listeners.delete(fn)
  }
}

/** Open a Home Grok Bot row's chat (its row or tile): a pick. */
export function openHomeGrokBot(hostKey: string, agentId: string): void {
  useGrokBotsStore.getState().openChat({ hostKey, agentId })
  announceHomePick()
}

/** What Home has open, as one string: the window's agent, the room on
 *  screen (null: the window's own), the open chat and the open Grok Bot. */
export function homeOpenTargetKey(s: {
  activeWorkspaceId: string | null
  shown: string | null
  chat: string | null
  grok: { hostKey: string; agentId: string } | null
}): string {
  return JSON.stringify([s.activeWorkspaceId, s.shown, s.chat, s.grok ? `${s.grok.hostKey}|${s.grok.agentId.toLowerCase()}` : null])
}

/** React: `fn` runs on every pick in Home, and whenever what Home has open
 *  changes (not on mount). */
export function useHomePick(fn: () => void): void {
  const ref = useRef(fn)
  ref.current = fn
  useEffect(() => onHomePick(() => ref.current()), [])
  const activeWorkspaceId = useProjectsStore((s) => s.activeWorkspaceId)
  const shown = useHomeRoomsStore((s) => s.shown)
  const chat = useHomeChatStore((s) => s.open?.address ?? null)
  const grok = useGrokBotsStore((s) => s.open)
  const key = homeOpenTargetKey({ activeWorkspaceId, shown, chat, grok })
  const last = useRef(key)
  useEffect(() => {
    if (last.current === key) return
    last.current = key
    ref.current()
  }, [key])
}
