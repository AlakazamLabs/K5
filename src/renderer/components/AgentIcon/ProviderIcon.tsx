/**
 * Provider-id → icon bridge for chat-session rows.
 *
 * Discovery surfaces (`chat/list` → ChatHistory browser, AgentChatPane's
 * canonical-session dropdown) identify sessions by PROVIDER id ("claude",
 * "pi", "cursor", …) while `<AgentIcon>` matches on agent/preset NAMES
 * ("Claude", "Cursor Agent", …). This module owns the one provider→
 * agent-name mapping so every session list renders the same mark for the
 * same provider. Extracted from ChatHistory.tsx (agent-degeneralization
 * Slice 4) so the pinned-tab dropdown reuses it instead of duplicating.
 */

import AgentIcon from './AgentIcon'

/** Map chat-history provider ids to AgentIcon agent names. Unknown
 *  providers fall through to the raw id — AgentIcon substring-matches,
 *  so a future provider whose id matches its brand still gets a mark, and
 *  one with no mark (a model profile such as `qwen-code`, a local model)
 *  gets the generic model badge, not `>_`. */
export const PROVIDER_AGENT_NAME: Record<string, string> = {
  claude: 'Claude',
  cursor: 'Cursor Agent',
  gemini: 'Gemini',
  pi: 'Pi',
  codex: 'Codex',
  grok: 'Grok',
  hermes: 'Hermes',
  agy: 'Antigravity',
}

interface ProviderIconProps {
  provider: string
  size?: number
}

export function ProviderIcon({ provider, size = 14 }: ProviderIconProps): React.JSX.Element {
  // Own keys only: a provider id such as `constructor` is shown as spelled.
  const agentName = Object.hasOwn(PROVIDER_AGENT_NAME, provider) ? PROVIDER_AGENT_NAME[provider] : provider
  return <AgentIcon agent={agentName} size={size} unknown="model" />
}
