// "Use the agent pane" (Beta, §8, S8a): which providers run their agent in
// the agent pane on this server. The daemon owns the switch and says, per
// preset, which provider a preset starts and whether the pane supports it
// (`GET /cli/pane/support`); the page only draws that. A flip is `POST
// /cli/pane/provider`; the daemon refuses a provider it can't run yet.
//
// One read and one `sync:settings` listener for the whole page, however
// many preset rows draw from it (`ensureAgentPane`). The rows show only
// while at least one provider is supported, so a release where none is
// shows no dead switches). A read that fails shows a line saying so; a
// server from before the switch (404) shows nothing.
//
// A server switch empties the store and reads the new server; an answer
// from the server the window left never lands (`hostGen`).
//
// `sync:settings` is a Tauri event from this computer's daemon only: the
// daemon puts no settings event on the app events bus, so a window on a
// remote server sees someone else's flip at its next read.

import { create } from 'zustand'
import { listen } from '@tauri-apps/api/event'
import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { httpStatusOf } from '@/lib/daemon-http-error'
import { primaryScope } from '@/kessel/server-scope'
import { onActiveHostChange } from '@/stores/connect-host'
import { PRODUCT_NAME } from '@/lib/brand'

/** One provider's row in the daemon's answer. */
export interface PaneProvider {
  provider: string
  pane: boolean
  supported: boolean
  note: string | null
}

/** `GET /cli/pane/support`: the providers, and each preset's provider (or null). */
export interface PaneSupport {
  providers: PaneProvider[]
  presets: Record<string, string | null>
}

/** The switch's words; the row carries the Beta tag beside them. */
export const PANE_SWITCH_LABEL = `Use the ${PRODUCT_NAME} agent pane`

/** What a person reads beside a disabled switch. */
export function paneUnavailableLine(provider: string): string {
  return `The ${PRODUCT_NAME} agent pane isn't available for ${provider} yet.`
}

/** The line a failed read shows. */
export function paneReadFailedLine(message: string): string {
  return `Couldn’t read the ${PRODUCT_NAME} agent pane switches: ${message}`
}

function isRow(v: unknown): v is PaneProvider {
  const o = v as Record<string, unknown> | null
  return (
    !!o &&
    typeof o === 'object' &&
    typeof o.provider === 'string' &&
    typeof o.pane === 'boolean' &&
    typeof o.supported === 'boolean' &&
    (o.note === null || typeof o.note === 'string')
  )
}

/** One provider's row, read strictly: anything else is an error, never "off". */
export function readPaneProvider(v: unknown): PaneProvider {
  if (!isRow(v)) throw new Error("the server's answer has no on/off for the agent pane")
  return { provider: v.provider, pane: v.pane, supported: v.supported, note: v.note }
}

/** The support answer, read strictly. */
export function readPaneSupport(v: unknown): PaneSupport {
  const o = v as Record<string, unknown> | null
  if (!o || typeof o !== 'object' || !Array.isArray(o.providers) || !o.presets || typeof o.presets !== 'object' || Array.isArray(o.presets)) {
    throw new Error("the server's answer has no agent pane providers")
  }
  const providers = o.providers.map(readPaneProvider)
  const presets: Record<string, string | null> = {}
  for (const [id, p] of Object.entries(o.presets as Record<string, unknown>)) {
    if (p !== null && typeof p !== 'string') throw new Error("the server's answer has a preset with no provider")
    presets[id] = p
  }
  return { providers, presets }
}

/** Whether the page shows any agent pane row: only while a provider is supported. */
export function paneRowsShown(support: PaneSupport | null): boolean {
  return !!support && support.providers.some((p) => p.supported)
}

/** The provider row a preset's switch draws, or null when the preset starts
 *  none of the pane's providers (no switch then). */
export function presetPaneRow(support: PaneSupport | null, presetId: string): PaneProvider | null {
  const provider = support?.presets[presetId]
  if (!support || !provider) return null
  return support.providers.find((p) => p.provider === provider) ?? null
}

interface AgentPaneState {
  support: PaneSupport | null
  loaded: boolean
  /** Why the last read failed, in words; null when it worked or the server predates the switch. */
  readError: string | null
  /** Why the last flip failed, in words, and whose switch it was (cleared by the next one). */
  error: { provider: string; message: string } | null
  busy: string | null
  load: () => Promise<void>
  setProvider: (provider: string, on: boolean) => Promise<void>
}

let inflight: Promise<void> | null = null
/** Bumped on every server switch: an answer started before it is dropped. */
let hostGen = 0

const EMPTY = { support: null, loaded: false, readError: null, error: null, busy: null } as const

export const useAgentPaneStore = create<AgentPaneState>((set, get) => ({
  ...EMPTY,
  load: () => {
    if (inflight) return inflight
    const gen = hostGen
    const scope = primaryScope()
    const read = (async () => {
      try {
        const support = readPaneSupport(await daemonCliGet<unknown>(scope, 'pane/support'))
        if (gen !== hostGen) return
        set({ support, loaded: true, readError: null })
      } catch (err) {
        if (gen !== hostGen) return
        // A server from before the switch answers 404: no rows, no line.
        const old = httpStatusOf(err) === 404
        set({ support: null, loaded: true, readError: old ? null : err instanceof Error ? err.message : String(err) })
      } finally {
        // Only this read's own slot: a switch may have started another.
        if (gen === hostGen) inflight = null
      }
    })()
    inflight = read
    return read
  },
  setProvider: async (provider, on) => {
    if (get().busy) return
    const gen = hostGen
    const scope = primaryScope()
    set({ busy: provider, error: null })
    try {
      const row = readPaneProvider(await daemonCliPost<unknown>(scope, 'pane/provider', { provider, pane: on ? 'on' : 'off' }))
      if (gen !== hostGen) return
      const support = get().support
      if (support) {
        set({ support: { ...support, providers: support.providers.map((p) => (p.provider === row.provider ? row : p)) } })
      }
    } catch (err) {
      if (gen !== hostGen) return
      set({ error: { provider, message: err instanceof Error ? err.message : String(err) } })
    } finally {
      if (gen === hostGen) set({ busy: null })
    }
  },
}))

let listening = false
/** Set once the page has asked (the first ensureAgentPane): a server switch
 *  then reads the new server, even if the listener failed to start. */
let started = false

/** The page's one read and one `sync:settings` listener, started once. */
export function ensureAgentPane(): void {
  started = true
  const s = useAgentPaneStore.getState()
  if (!s.loaded) void s.load()
  if (listening) return
  listening = true
  void listen('sync:settings', () => void useAgentPaneStore.getState().load()).catch(() => {
    listening = false
  })
}

// A server switch (or a new sign-in on this one): the switches shown belong
// to the server the window left. Empty the store, drop any answer in
// flight, and read the new server if the page has asked before.
onActiveHostChange(() => {
  hostGen += 1
  inflight = null
  useAgentPaneStore.setState({ ...EMPTY })
  if (started) void useAgentPaneStore.getState().load()
})

/** Tests only: forget the listener and any read in flight. */
export function resetAgentPaneForTests(): void {
  listening = false
  started = false
  hostGen += 1
  inflight = null
  useAgentPaneStore.setState({ ...EMPTY })
}
