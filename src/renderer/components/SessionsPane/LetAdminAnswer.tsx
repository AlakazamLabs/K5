// "Let <name> answer these": where a person sees that their agents need
// them, the way to the Admin Agent's second switch. Only for an Owner (the
// one who may turn it on), only on a server that has the switch, only for
// this window's own server (Settings opens for that one), and only while an
// Admin Agent is on and the switch is off. It opens Settings with the switch
// in view; nothing is turned on from here.
//
// The window's scope is one object for every server, so an offer belongs to
// the server and the sign-in it was read for: it is drawn, and pressed, only
// there, and nothing more is asked once the window has moved on. It is read
// again when a switch was turned on or off in this window's Settings.

import { useEffect, useState } from 'react'
import { fetchViewerRole } from '@/components/Presence/PresenceKickButton'
import { openAdminAgentSettings } from '@/components/Settings/open-admin-agent-settings'
import { ADMIN_AGENT_QUESTIONS_FEATURE } from '@/components/Settings/sections/AdminAgentQuestionsRow'
import { asPlainText } from '@/components/Settings/sections/AdminAgentRecordParts'
import type { ServerScope } from '@/kessel/server-scope'
import { daemonCliGet } from '@/lib/daemon-cli'
import { scopeHostNow, useScopeHost, useServerFeatures } from '@/lib/reread-features'

interface Choice {
  workspace?: unknown
  name?: unknown
  on?: unknown
  answersQuestions?: unknown
}

/** The Admin Agent to offer, by name: one that is on, while none answers
 *  questions yet. Not on its own sessions: it never answers itself. */
export function adminToOffer(choices: readonly Choice[], projectId: string | null): string | null {
  const on = choices.filter((c) => c.on === true)
  if (on.some((c) => c.answersQuestions !== false)) return null
  const first = on.find((c) => c.workspace !== projectId)
  return on.length > 0 && !on.some((c) => c.workspace === projectId) && typeof first?.name === 'string' ? first.name : null
}

export function LetAdminAnswer({
  scope,
  projectId,
  needsYou,
}: {
  scope: ServerScope
  projectId: string | null
  /** Somebody here waits on a person now. */
  needsYou: boolean
}): React.JSX.Element | null {
  // Goes up when a switch here changed what the server does.
  const reread = useServerFeatures()
  const host = useScopeHost(scope)
  const [offer, setOffer] = useState<{ host: string; name: string } | null>(null)
  // Another server's room: its Settings aren't this window's to open.
  const own = scope.isPrimary
  const ask = needsYou && own && scope.serverSupports(ADMIN_AGENT_QUESTIONS_FEATURE)
  useEffect(() => {
    setOffer(null)
    if (!ask) return
    let live = true
    const here = (): boolean => live && scopeHostNow(scope) === host
    void (async () => {
      if (!here()) return
      // An Admin sees the list but can't turn it on; a Member never asks.
      const role = await fetchViewerRole(scope)
      if (role !== 'owner' || !here()) return
      const list = await daemonCliGet<{ choices?: Choice[] }>(scope, 'admin-agent/list')
      if (!here()) return
      const name = adminToOffer(list.choices ?? [], projectId)
      setOffer(name ? { host, name } : null)
    })().catch((err: unknown) => {
      // The question itself is shown either way; only the offer is missing.
      console.warn('[sessions] who could answer is not known:', err)
    })
    return () => {
      live = false
    }
  }, [ask, scope, host, projectId, reread])
  if (!ask || !offer || offer.host !== host) return null
  return (
    <div data-sessions-foot="" data-sessions-let-admin="">
      <button
        type="button"
        onClick={() => {
          // The window may have moved to another server since.
          if (scope.isPrimary && scopeHostNow(scope) === offer.host) openAdminAgentSettings('questions')
        }}
      >
        Let <bdi>{asPlainText(offer.name)}</bdi> answer these
      </button>
    </div>
  )
}
