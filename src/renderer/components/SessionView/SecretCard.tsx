// The vault secret card (prd-k2-vault-v1 §10.1, KV9; §23.4 VS12/VS13).
//
// 0.46.3: the simple card. The agent makes the choices
// (where the secret is kept, which sites it may go to, how the agent gets
// it) with `thread secret`. The card says what it chose in one plain
// sentence ("Sales will get this as a file it can read, for this
// workspace"), and the person pastes the value and clicks Save once. If the
// choice is wrong they tell the agent in the chat, and the agent voids the
// card and asks again. "Advanced" (closed by default) holds the old
// controls for people who want to change things by hand; the sentence
// follows whatever is picked there.
//
// The sentence IS the readable-delivery disclosure: the card sends
// `disclosed` with every answer, and the daemon skips the readable-delivery
// second click for it (older cards and the CLI never send it and keep that
// click). The host-mismatch guard (a key that looks like another provider's
// but would go somewhere else; a tricked agent) stays a second step.
//
// The value: the field is an uncontrolled password input. Its text is read
// from the DOM once, on Save, and handed to `onSubmit` (which POSTs it); it
// is never put in React state, a store, a log or the Thread item, and the
// field is emptied after a successful save. A host-mismatch refusal keeps
// the field as it is so "Save anyway" resends the same value with `confirm`.
//
// `compact` (the Zen Conversation widget): the same simple card, with
// "More options" opening the full card in the Thread pane.
//
// 0.46.6 (prd-secret-card-injection-v1): the agent can say how the app sends
// the secret (`secret.inject`: a header, a Basic login or a query parameter).
// The sentence says it ("…as a Basic login (user:password)"), Save echoes it
// back as the approval (the daemon refuses an answer without it, so an
// older client can't save what it never showed), and Advanced lets the
// person change it. A sending this card can't show (from a newer server)
// turns Save off with "Update … to answer this card".
//
// 0.47.7: built on the shared card parts (cardControls), one family with
// the permission and choice cards. Not now looks like the shared Dismiss
// and still declines in one tap.

import { useRef, useState, type JSX, type ReactNode } from 'react'
import { ChevronRight, X } from 'lucide-react'
import { daemonErrorOf, daemonErrorText } from '@/lib/daemon-error'
import { Radio } from '@/components/ui'
import {
  cardExpiryLabel,
  type OverlaySecret,
  type SecretDelivery,
  type SecretInject,
  type SecretScope,
  type ThreadAnswerPayload,
} from './overlayThread'
import { PRODUCT_NAME } from '@/lib/brand'
import { CardDismiss } from './CardDismiss'
import { SecretCardClosed } from './SecretCardClosed'
import { savedButUnmarked, secretAsk } from './secretCardAsk'
import {
  CARD_CONTROL_RADIUS,
  CARD_DANGER,
  CARD_DANGER_TEXT,
  CARD_EDGE,
  CARD_LINK,
  CARD_MUTED,
  CARD_TEXT,
  CARD_TEXT2,
  CARD_WARN_TEXT,
  CardButton,
  CardField,
  CardFrame,
  CardKind,
  CardMuted as Muted,
  CardRevealButton,
  chipBox,
} from './cardControls'

/** The daemon refusals that turn the card red and want a second click.
 *  `card_readable_delivery` only comes from a server older than 0.46.3
 *  (it doesn't know `disclosed`); the card answers it itself. */
export const SECRET_CARD_WARNINGS = new Set(['card_host_mismatch'])

/** Prompt cap (VS13): plain text, at most 200 characters. */
export const SECRET_PROMPT_MAX = 200

/** Known API hosts → provider names (mirrors the daemon's key presets). */
const PROVIDER_HOSTS: Record<string, string> = {
  'api.anthropic.com': 'Anthropic',
  'api.stripe.com': 'Stripe',
  'api.openai.com': 'OpenAI',
  'api.x.ai': 'xAI',
  'generativelanguage.googleapis.com': 'Google Gemini',
  'api.github.com': 'GitHub',
  'slack.com': 'Slack',
}

/** A site as people read it: `https://api.stripe.com:443` → `api.stripe.com`. */
export function siteLabel(origin: string): string {
  const m = /^([a-z][a-z0-9+.-]*):\/\/([^/]+?)(?::(\d+))?\/?$/i.exec(origin.trim())
  if (!m) return origin.trim()
  const [, scheme, host, port] = m
  const s = scheme.toLowerCase()
  if (s === 'https') return port && port !== '443' ? `${host}:${port}` : host
  if (s === 'http') return port && port !== '80' ? `http://${host}:${port}` : `http://${host}`
  return origin.trim()
}

/** The provider a site list points at, if it's a known API. */
export function providerForSites(origins: readonly string[]): string | null {
  for (const o of origins) {
    const host = siteLabel(o).replace(/^https?:\/\//, '').replace(/:\d+$/, '').toLowerCase()
    const p = PROVIDER_HOSTS[host]
    if (p) return p
  }
  return null
}

function normalScope(s: string | null | undefined): SecretScope {
  return s === 'server' || s === 'session' ? s : 'workspace'
}

function normalDelivery(d: string | null | undefined): SecretDelivery {
  return d === 'file' || d === 'env' || d === 'agent' ? d : 'fetch'
}

/** `agent` (an ssh key the app signs with on $SSH_AUTH_SOCK) is never shown to
 *  the agent either, so only file and env are readable. */
export function isReadableDelivery(d: SecretDelivery): boolean {
  return d === 'file' || d === 'env'
}

/** Kinds where "use a restricted key" makes sense. */
function keyLike(kind: string | null | undefined): boolean {
  return !kind || kind === 'api_key' || kind === 'oauth_token' || kind === 'generic'
}

/** "a, b and c". */
function listWords(items: readonly string[]): string {
  if (items.length <= 1) return items.join('')
  return `${items.slice(0, -1).join(', ')} and ${items[items.length - 1]}`
}

/** The Basic login's user when the format fixes one (`ws123:{}`). */
export function basicUser(inj: SecretInject | null | undefined): string | null {
  if (!inj || inj.dst !== 'basic') return null
  const m = /^(.+):\{\}$/.exec(inj.fmt)
  return m && !m[1].includes('{}') ? m[1] : null
}

/** Can this card show the sending? (`basic`, `header:<Name>`, `query:<param>`.) */
export function injectKnown(inj: SecretInject | null | undefined): boolean {
  if (!inj) return true
  return inj.dst === 'basic' || /^header:./.test(inj.dst) || /^query:./.test(inj.dst)
}

/** How the app sends it, in words (the daemon's `Inject::words`). */
export function injectWords(inj: SecretInject): string {
  const shown = inj.fmt.split('{}').join('‹secret›')
  if (inj.dst === 'basic') {
    const user = basicUser(inj)
    if (user) return `as a Basic login for user ${user}`
    return inj.fmt === '{}' ? 'as a Basic login (user:password)' : `as a Basic login of ${shown}`
  }
  if (inj.dst.startsWith('header:')) {
    const h = inj.dst.slice('header:'.length)
    return inj.fmt === '{}' ? `in the ${h} header` : `as ${h}: ${shown}`
  }
  if (inj.dst.startsWith('query:')) return `in the URL as ?${inj.dst.slice('query:'.length)}=${shown}`
  return 'in a way this app can\'t show'
}

const HEADER_NAME = /^[A-Za-z0-9!#$%&'*+.^_`|~-]{1,64}$/
const QUERY_NAME = /^[A-Za-z0-9_.-]{1,64}$/

/** What is wrong with a sending the person typed, or null. */
export function injectProblem(inj: SecretInject | null): string | null {
  if (!inj) return null
  if (inj.fmt.split('{}').length !== 2) return 'The format needs exactly one {} where the secret goes.'
  if (inj.dst.startsWith('header:') && !HEADER_NAME.test(inj.dst.slice('header:'.length))) return 'Name the header.'
  if (inj.dst.startsWith('query:') && !QUERY_NAME.test(inj.dst.slice('query:'.length)))
    return 'Name the URL parameter (letters, digits, _ - .).'
  return null
}

type InjectMode = 'default' | 'bearer' | 'header' | 'basic' | 'query'

function injectMode(inj: SecretInject | null): InjectMode {
  if (!inj) return 'default'
  if (inj.dst === 'basic') return 'basic'
  if (inj.dst.startsWith('query:')) return 'query'
  if (inj.dst.toLowerCase() === 'header:authorization' && inj.fmt === 'Bearer {}') return 'bearer'
  return 'header'
}

function sameInject(a: SecretInject | null, b: SecretInject | null): boolean {
  return a === b || (!!a && !!b && a.dst === b.dst && a.fmt === b.fmt)
}

/** Where the secret is kept, in the plain sentence. */
export const SECRET_SCOPE_WORDS: Record<SecretScope, string> = {
  workspace: 'this workspace',
  server: 'this server (other agents get it when you share it)',
  session: 'this session only',
}

/** The plain sentence: what the agent chose, as the person reads it.
 *  Bold parts are `<strong>`; the text alone reads as one sentence. */
export function SecretPlan({
  agent,
  delivery,
  scope,
  sites,
  compact = false,
  advancedOpen = false,
  inject = null,
  envName = null,
}: {
  agent: string
  delivery: SecretDelivery
  scope: SecretScope
  sites: readonly string[]
  compact?: boolean
  /** Advanced is open: the site field is right below. */
  advancedOpen?: boolean
  /** How the app sends it (fetch only). */
  inject?: SecretInject | null
  /** The env variable an env delivery uses. */
  envName?: string | null
}): JSX.Element {
  const b = (t: string): ReactNode => <strong className="font-semibold">{t}</strong>
  const where = SECRET_SCOPE_WORDS[scope]
  let body: ReactNode
  if (delivery === 'file' || delivery === 'env') {
    body = (
      <>
        {b(agent)} will get this as {delivery === 'file' ? 'a ' : 'an '}
        {b(delivery === 'file' ? 'file it can read' : 'environment variable it can read')}
        {delivery === 'env' && envName ? (
          <>
            {' '}
            (<span className="font-mono">${envName}</span>)
          </>
        ) : null}
        , for {b(where)}.
      </>
    )
  } else if (delivery === 'agent') {
    body = (
      <>
        {PRODUCT_NAME} will sign with this {b('ssh key')} for {b(agent)} (ssh and git, from its next session), for {b(where)};{' '}
        {b(agent)} never sees it.
      </>
    )
  } else if (sites.length > 0) {
    body = (
      <>
        {PRODUCT_NAME} will add this to calls to {b(listWords(sites.map(siteLabel)))}
        {inject ? <> {b(injectWords(inject))}</> : null}, for {b(where)}; {b(agent)} never sees it.
        {inject?.dst.startsWith('query:') ? ' Sites can log URLs.' : null}
      </>
    )
  } else {
    body = (
      <>
        {agent} didn't say which site this is for, so {PRODUCT_NAME} can't use it yet.{' '}
        {compact ? 'Use More options to add one.' : advancedOpen ? 'Add one below.' : 'Open Advanced to add one.'}
      </>
    )
  }
  return (
    <div
      data-testid="thread-secret-plan"
      data-delivery={delivery}
      data-scope={scope}
      data-inject={inject ? `${inject.dst} ${inject.fmt}` : ''}
      className="break-words"
    >
      {body}
    </div>
  )
}

/** The host-mismatch warning in plain words. */
function mismatchText(hint: string, sites: readonly string[]): string {
  const provider = /looks like an? (.+?) key/i.exec(hint)?.[1]
  const to = sites.length > 0 ? listWords(sites.map(siteLabel)) : 'another site'
  if (provider) return `This looks like a ${provider} key, but it would be sent to ${to}. Save it only if that's right.`
  const h = hint.trim() || 'Check this before saving.'
  return h.charAt(0).toUpperCase() + h.slice(1)
}

interface SiteChip {
  /** What is sent: the agent's normalised origin, or what the person typed. */
  value: string
  byAgent: boolean
}

export interface SecretCardProps {
  secret: OverlaySecret
  /** Who asked (the Thread item's `from`, stamped by the daemon). */
  agent: string
  /** `cardAnswererLabel` of the card's `answeredBy` ("You", a login). */
  answeredBy?: string | null
  /** When it was answered or closed (unix seconds). */
  answeredAt?: number | null
  /** The asking agent's workspace (its Thread address before any `/`). */
  workspace?: string
  /** The server's label (the room's). */
  server?: string
  compact?: boolean
  /** POSTs the answer. Throws the daemon's refusal. */
  onSubmit: (answer: ThreadAnswerPayload & { secret: string }) => Promise<void>
  /** "Not now" (one tap). Return a promise to have it shown at once and
   *  rolled back (with the daemon's words) when it rejects. */
  onDismiss: () => unknown
  /** Compact only: open the full card in the Thread pane. */
  onMoreOptions?: () => void
}

/** A line in the danger text colour. */
function Danger({ testId, children, alert = false }: { testId: string; children: ReactNode; alert?: boolean }): JSX.Element {
  return (
    <div className="text-[10px] leading-relaxed" style={{ color: CARD_DANGER_TEXT }} role={alert ? 'alert' : undefined} data-testid={testId}>
      {children}
    </div>
  )
}

export function SecretCard({
  secret,
  answeredBy,
  answeredAt,
  agent: agentIn,
  workspace: workspaceIn,
  server,
  compact = false,
  onSubmit,
  onDismiss,
  onMoreOptions,
}: SecretCardProps): JSX.Element {
  const agent = agentIn.trim() || workspaceIn?.trim() || 'the agent'
  const workspace = workspaceIn?.trim() || agent
  const pending = secret.status === 'pending'
  // The vault request's 7 days; the daemon closes the card (`expired`).
  const expiry = pending ? cardExpiryLabel(secret.expiresAt, Math.floor(Date.now() / 1000)) : null

  const proposedScope = normalScope(secret.scope)
  const proposedSites = (secret.hosts ?? []).filter((h) => h.trim() !== '')
  const proposedDelivery = normalDelivery(secret.delivery)
  const proposedInject: SecretInject | null = secret.inject ?? null
  // A card that asks the app to send it to a site but names none (an older
  // server's; an agent's card with no site now asks for a file). Not every
  // secret is for a website, so it never dead-ends: it starts as a file for
  // the agent, said in the sentence (the readable-delivery disclosure), and
  // Save sends that choice. Advanced still takes a site.
  const noSite = pending && proposedDelivery === 'fetch' && proposedSites.length === 0 && !proposedInject

  const fieldRef = useRef<HTMLInputElement>(null)
  const [hasValue, setHasValue] = useState(false)
  const [shown, setShown] = useState(false)
  // A Basic login with no fixed user: the user's own field (plain text).
  const userRef = useRef<HTMLInputElement>(null)
  const [hasUser, setHasUser] = useState(false)
  const [advanced, setAdvanced] = useState(false)
  const [scope, setScope] = useState<SecretScope>(proposedScope)
  const [sites, setSites] = useState<SiteChip[]>(() => proposedSites.map((value) => ({ value, byAgent: true })))
  const [delivery, setDelivery] = useState<SecretDelivery>(noSite ? 'file' : proposedDelivery)
  const [inject, setInject] = useState<SecretInject | null>(proposedInject)
  const [siteDraft, setSiteDraft] = useState('')
  const [warning, setWarning] = useState<{ code: string; hint: string } | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [savedNote, setSavedNote] = useState<string | null>(null)
  // 0.46.20: the person's pick, shown before the daemon's doc says so
  // (Saving…/Saved, Not now…/Not given). Rolled back on a refusal; the
  // field keeps what was pasted until the daemon took it.
  const [picked, setPicked] = useState<{ kind: 'save' | 'dismiss'; phase: 'sending' | 'sent' } | null>(null)
  const locked = busy || picked !== null

  const siteValues = sites.map((s) => s.value)
  const sitesChanged =
    siteValues.length !== proposedSites.length || siteValues.some((v, i) => v !== proposedSites[i])
  const needsSite = delivery === 'fetch' && sites.length === 0
  // A sending this app can't show (a newer server's): never save it unseen.
  const unknownInject = !injectKnown(proposedInject)
  const injectFix = injectProblem(inject)
  const basicLogin = delivery === 'fetch' && inject?.dst === 'basic'
  // No fixed user: two fields, User and Password, joined only when sent
  // (the login is never shown or copied whole).
  const splitLogin = basicLogin && inject?.fmt === '{}'
  // The headline follows the request; the placeholder what is picked now.
  const ask = secretAsk(secret.secretKind, proposedDelivery === 'fetch' && proposedInject?.dst === 'basic')
  const placeholder = basicLogin
    ? basicUser(inject)
      ? `Paste the password for ${basicUser(inject)}`
      : 'Password'
    : secretAsk(secret.secretKind, false).placeholder
  const filled = splitLogin ? hasValue && hasUser : hasValue
  const provider = providerForSites(siteValues)
  const prompt = (secret.prompt ?? '').slice(0, SECRET_PROMPT_MAX)

  /** Any change to what is saved drops a warning: it was about the old choice. */
  const changed = (): void => {
    setWarning(null)
    setError(null)
  }

  /** Empty both fields (after a save, or Not now). */
  const clearFields = (): void => {
    if (fieldRef.current) fieldRef.current.value = ''
    if (userRef.current) userRef.current.value = ''
    setHasValue(false)
    setHasUser(false)
    setShown(false)
  }

  const addSites = (): void => {
    const add = siteDraft
      .split(/[,\s]+/)
      .map((s) => s.trim())
      .filter((s) => s !== '' && !sites.some((c) => c.value === s))
    if (add.length === 0) return
    setSites((prev) => [...prev, ...add.map((value) => ({ value, byAgent: false }))])
    setSiteDraft('')
    changed()
  }

  const save = async (): Promise<void> => {
    const el = fieldRef.current
    if (!el || locked || needsSite || unknownInject || injectFix) return
    const confirm = warning !== null
    setBusy(true)
    setError(null)
    setPicked({ kind: 'save', phase: 'sending' })
    // Read once from the field(s); nothing keeps it past this call. A split
    // Basic login is sent as the daemon takes it: user:password.
    const value = splitLogin ? `${userRef.current?.value ?? ''}:${el.value}` : el.value
    const send = (withConfirm: boolean): Promise<void> =>
      onSubmit({
        secret: value,
        ...(scope !== proposedScope ? { scope } : {}),
        ...(sitesChanged ? { hosts: siteValues } : {}),
        ...(delivery !== proposedDelivery ? { delivery } : {}),
        // The sentence said how the app sends it: echo what was shown (or
        // the person's own choice). A card that names one needs this.
        ...(inject ? { inject: { dst: inject.dst, fmt: inject.fmt } } : {}),
        // The plain sentence above the field said what the agent can do with it.
        disclosed: true,
        ...(withConfirm ? { confirm: true } : {}),
      })
    const saved = (note: string | null): void => {
      clearFields()
      setWarning(null)
      setSavedNote(note)
      setPicked({ kind: 'save', phase: 'sent' })
    }
    try {
      try {
        await send(confirm)
      } catch (e) {
        // A server older than 0.46.3 doesn't know `disclosed` and asks for a
        // second click on a readable delivery. The person read the sentence,
        // and that server checks the host mismatch before this, so it passed:
        // resend once with `confirm`.
        if (confirm || daemonErrorOf(e)?.code !== 'card_readable_delivery') throw e
        await send(true)
      }
      saved(null)
    } catch (e) {
      // Saved, but the card is behind: shown as saved (Save stays off).
      const note = savedButUnmarked(e)
      if (note) return saved(note)
      setPicked(null)
      const info = daemonErrorOf(e)
      if (info && SECRET_CARD_WARNINGS.has(info.code) && !confirm) {
        setWarning(info)
      } else {
        setWarning(null)
        setError(daemonErrorText(e))
      }
    } finally {
      setBusy(false)
    }
  }

  const decline = (): void => {
    if (locked) return
    clearFields()
    setError(null)
    setPicked({ kind: 'dismiss', phase: 'sending' })
    let sent: unknown
    try {
      sent = onDismiss()
    } catch (e) {
      setPicked(null)
      setError(daemonErrorText(e))
      return
    }
    Promise.resolve(sent).then(
      () => setPicked((p) => (p?.kind === 'dismiss' ? { kind: 'dismiss', phase: 'sent' } : p)),
      (e: unknown) => {
        setPicked(null)
        setError(daemonErrorText(e))
      },
    )
  }
  const pickedLine = picked
    ? picked.kind === 'save'
      ? picked.phase === 'sending'
        ? 'Saving…'
        : 'Saved'
      : picked.phase === 'sending'
        ? 'Not now…'
        : 'Not given'
    : null

  if (!pending) return <SecretCardClosed secret={secret} answeredBy={answeredBy ?? null} answeredAt={answeredAt} agent={agent} />

  const scopeLabel: Record<SecretScope, string> = {
    workspace: `${workspace} only`,
    server: 'the server (share with others later)',
    session: 'this session',
  }
  const deliveryLabel: Record<SecretDelivery, string> = {
    fetch: `${PRODUCT_NAME} adds it to calls`,
    file: `a file ${agent} can read`,
    env: `an environment variable ${agent} can read`,
    agent: `${PRODUCT_NAME} signs with it (ssh and git); ${agent} never sees it`,
  }
  // `agent` is for ssh keys only: offered when the agent proposed it.
  const deliveryChoices: readonly SecretDelivery[] =
    proposedDelivery === 'agent' ? ['agent', 'file', 'env'] : ['fetch', 'file', 'env']
  const mode = injectMode(inject)
  const modeLabel: Record<InjectMode, string> = {
    default: `The format ${PRODUCT_NAME} knows for this key (else a Bearer token)`,
    bearer: 'A Bearer token (Authorization: Bearer)',
    header: 'A header',
    basic: 'A Basic login',
    query: 'A URL parameter',
  }
  const pickMode = (m: InjectMode): void => {
    const keep = (want: InjectMode): SecretInject | null =>
      injectMode(proposedInject) === want ? proposedInject : null
    const next: Record<InjectMode, SecretInject | null> = {
      default: null,
      bearer: { dst: 'header:Authorization', fmt: 'Bearer {}' },
      header: keep('header') ?? { dst: 'header:', fmt: '{}' },
      basic: keep('basic') ?? { dst: 'basic', fmt: '{}' },
      query: keep('query') ?? { dst: 'query:', fmt: '{}' },
    }
    setInject(next[m])
    changed()
  }
  const editInject = (patch: Partial<SecretInject>): void => {
    setInject((prev) => (prev ? { ...prev, ...patch } : prev))
    changed()
  }
  const injectModes: InjectMode[] = proposedInject
    ? ['bearer', 'header', 'basic', 'query']
    : ['default', 'bearer', 'header', 'basic', 'query']
  const legend = (words: ReactNode): JSX.Element => (
    <legend className="mb-0.5" style={{ color: CARD_MUTED }}>
      {words}
    </legend>
  )
  // A quiet text control (Advanced, More options, a site's remove).
  const quiet = `cursor-pointer border-0 bg-transparent p-0 transition-colors ${CARD_CONTROL_RADIUS}`

  return (
    <CardFrame
      testId="thread-secret-card"
      label="Secret request"
      edge={warning ? CARD_DANGER : CARD_EDGE}
      style={{ color: CARD_TEXT }}
      attrs={{ 'data-compact': compact ? 'true' : 'false', 'data-warning': warning?.code ?? '' }}
    >
      <CardKind>Secret</CardKind>
      {/* Drawn by the app, never the agent: who asks, from where. */}
      <div data-testid="thread-secret-header">
        <div className="text-[12px] font-medium">{`${agent} asks for ${ask.noun}`}</div>
        <Muted>
          Saved as <span className="font-mono" data-testid="thread-secret-name">{secret.name}</span>
          {[workspace, server].filter(Boolean).map((w) => ` · ${w}`).join('')}
        </Muted>
      </div>
      {prompt && (
        <div data-testid="thread-secret-prompt" className="whitespace-pre-wrap break-words" style={{ color: CARD_TEXT2 }}>
          <span style={{ color: CARD_MUTED }}>{agent} says: </span>
          {prompt}
        </div>
      )}
      <SecretPlan
        agent={agent}
        delivery={delivery}
        scope={scope}
        sites={siteValues}
        compact={compact}
        advancedOpen={advanced}
        inject={delivery === 'fetch' ? inject : null}
        envName={secret.envName ?? null}
      />
      {noSite && delivery === 'file' && sites.length === 0 && (
        <Muted testId="thread-secret-no-site">
          {agent} didn&apos;t name a site, so this is saved as a file for {agent}. To have {PRODUCT_NAME} add it to calls to a site
          instead, {compact ? 'use More options' : 'open Advanced'}.
        </Muted>
      )}
      {secret.once && <div data-testid="thread-secret-once">Used once, then deleted.</div>}
      {secret.replaces && (
        <div data-testid="thread-secret-replaces">
          This replaces the <span className="font-mono">{secret.name}</span> already saved, with what this card says.
        </div>
      )}
      {unknownInject && (
        <Danger testId="thread-secret-update" alert>
          Update {PRODUCT_NAME} to answer this card. {agent} asked {PRODUCT_NAME} to send this secret in a way this app can&apos;t show.
        </Danger>
      )}
      {splitLogin && (
        <CardField
          ref={userRef}
          testId="thread-secret-user"
          type="text"
          autoComplete="off"
          spellCheck={false}
          aria-label="User"
          placeholder="User"
          disabled={locked}
          onChange={(e) => {
            setHasUser(e.currentTarget.value !== '')
            changed()
          }}
        />
      )}
      <CardField
        ref={fieldRef}
        testId="thread-secret-field"
        type={shown ? 'text' : 'password'}
        data-secret-field=""
        autoComplete="off"
        spellCheck={false}
        aria-label={splitLogin ? 'Password' : `Value for ${secret.name}`}
        placeholder={placeholder}
        disabled={locked}
        onChange={(e) => {
          setHasValue(e.currentTarget.value !== '')
          changed()
        }}
        end={<CardRevealButton shown={shown} onToggle={() => setShown((v) => !v)} testId="thread-secret-reveal" disabled={locked} />}
      />
      <Muted testId="thread-secret-hint">Not right? Tell {agent} in the chat; it can cancel this and ask again.</Muted>

      {compact ? (
        onMoreOptions && (
          <button
            type="button"
            data-testid="thread-secret-more"
            onClick={onMoreOptions}
            className={`self-start text-[10px] underline-offset-2 hover:underline ${quiet}`}
            style={{ color: CARD_LINK }}
          >
            More options
          </button>
        )
      ) : secret.once ? null : (
        <>
          <button
            type="button"
            data-testid="thread-secret-advanced-toggle"
            aria-expanded={advanced}
            onClick={() => setAdvanced((v) => !v)}
            className={`self-start inline-flex items-center gap-1 text-[10px] font-medium text-[var(--thread-card-muted,var(--color-text-muted))] hover:text-[var(--thread-card-text,var(--color-text-primary))] ${quiet}`}
          >
            <ChevronRight size={12} aria-hidden="true" className={`transition-transform motion-reduce:transition-none ${advanced ? 'rotate-90' : ''}`} />
            Advanced
          </button>
          {advanced && (
            <fieldset disabled={locked} data-testid="thread-secret-advanced" className="flex min-w-0 flex-col gap-2 pt-2" style={{ borderTop: `1px solid ${CARD_EDGE}` }}>
              <fieldset className="flex flex-col gap-1" data-testid="thread-secret-delivery">
                {legend(<>How {agent} uses it</>)}
                {deliveryChoices.map((d) => (
                  <label key={d} className="flex items-start gap-1 cursor-pointer">
                    <Radio
                      className="mt-0.5"
                      name={`secret-delivery-${secret.name}`}
                      value={d}
                      checked={delivery === d}
                      onChange={() => {
                        setDelivery(d)
                        changed()
                      }}
                    />
                    <span>
                      {deliveryLabel[d]}
                      {isReadableDelivery(d) && delivery === d && (
                        <span className="block text-[10px]" style={{ color: CARD_MUTED }} data-testid="thread-secret-readable">
                          {agent} can see this value
                        </span>
                      )}
                    </span>
                  </label>
                ))}
              </fieldset>

              {delivery === 'fetch' && !unknownInject && (
                <fieldset className="flex flex-col gap-1" data-testid="thread-secret-inject">
                  {legend(<>How {PRODUCT_NAME} sends it</>)}
                  {injectModes.map((m) => (
                    <label key={m} className="flex items-start gap-1 cursor-pointer">
                      <Radio
                        className="mt-0.5"
                        name={`secret-inject-${secret.name}`}
                        value={m}
                        checked={mode === m}
                        onChange={() => pickMode(m)}
                      />
                      <span>{modeLabel[m]}</span>
                    </label>
                  ))}
                  {mode === 'header' && inject && (
                    <div className="flex gap-1.5">
                      <CardField
                        testId="thread-secret-inject-header"
                        className="flex-1"
                        aria-label="Header name"
                        placeholder="Header name, like X-Api-Key"
                        value={inject.dst.slice('header:'.length)}
                        onChange={(e) => editInject({ dst: `header:${e.target.value.trim()}` })}
                      />
                      <CardField
                        testId="thread-secret-inject-format"
                        className="flex-1"
                        aria-label="Format"
                        placeholder="{}"
                        value={inject.fmt}
                        onChange={(e) => editInject({ fmt: e.target.value })}
                      />
                    </div>
                  )}
                  {mode === 'basic' && inject && (
                    <CardField
                      testId="thread-secret-inject-user"
                      aria-label="Basic login user"
                      placeholder="User (leave empty to type it on the card)"
                      value={basicUser(inject) ?? (inject.fmt === '{}' ? '' : inject.fmt)}
                      onChange={(e) => {
                        const u = e.target.value.trim()
                        editInject({ fmt: u ? `${u}:{}` : '{}' })
                      }}
                    />
                  )}
                  {mode === 'query' && inject && (
                    <CardField
                      testId="thread-secret-inject-query"
                      aria-label="URL parameter"
                      placeholder="Parameter name, like appid"
                      value={inject.dst.slice('query:'.length)}
                      onChange={(e) => editInject({ dst: `query:${e.target.value.trim()}` })}
                    />
                  )}
                  {!sameInject(inject, proposedInject) && proposedInject && (
                    <Muted testId="thread-secret-inject-changed">
                      {agent} suggested {injectWords(proposedInject)}.
                    </Muted>
                  )}
                  {injectFix && <Danger testId="thread-secret-inject-problem">{injectFix}</Danger>}
                </fieldset>
              )}

              <div className="flex flex-col gap-1" data-testid="thread-secret-sites">
                <div style={{ color: CARD_MUTED }}>Only send it to</div>
                {sites.length > 0 && (
                  <div className="flex flex-wrap gap-1">
                    {sites.map((s) => (
                      <span
                        key={s.value}
                        data-testid="thread-secret-site"
                        data-by-agent={s.byAgent ? 'true' : 'false'}
                        data-chamfer=""
                        className={`inline-flex items-center gap-1 px-1.5 py-0.5 text-[10px] ${CARD_CONTROL_RADIUS}`}
                        style={{ ...chipBox(CARD_EDGE), color: CARD_TEXT2 }}
                      >
                        <span className="font-mono">{siteLabel(s.value)}</span>
                        {s.byAgent && <span style={{ color: CARD_MUTED }}>{agent} suggests</span>}
                        <button
                          type="button"
                          aria-label={`Remove ${siteLabel(s.value)}`}
                          onClick={() => {
                            setSites((prev) => prev.filter((c) => c.value !== s.value))
                            changed()
                          }}
                          className={`inline-flex text-[var(--thread-card-muted,var(--color-text-muted))] hover:text-[var(--thread-card-text,var(--color-text-primary))] ${quiet}`}
                        >
                          <X size={10} aria-hidden="true" />
                        </button>
                      </span>
                    ))}
                  </div>
                )}
                <div className="flex gap-1.5">
                  <CardField
                    testId="thread-secret-site-input"
                    className="flex-1"
                    aria-label="Add a site"
                    value={siteDraft}
                    onChange={(e) => setSiteDraft(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') {
                        e.preventDefault()
                        addSites()
                      }
                    }}
                    placeholder="Add a site, like api.example.com"
                  />
                  <CardButton label="Add" testId="thread-secret-site-add" disabled={!siteDraft.trim()} onClick={addSites} />
                </div>
              </div>

              <fieldset className="flex flex-col gap-1" data-testid="thread-secret-scope">
                {legend('Keep it for')}
                <div className="flex flex-wrap gap-x-3 gap-y-1">
                  {(['workspace', 'server', 'session'] as const).map((s) => (
                    <label key={s} className="flex items-center gap-1 cursor-pointer">
                      <Radio
                        name={`secret-scope-${secret.name}`}
                        value={s}
                        checked={scope === s}
                        onChange={() => {
                          setScope(s)
                          changed()
                        }}
                      />
                      {scopeLabel[s]}
                    </label>
                  ))}
                </div>
              </fieldset>

              {keyLike(secret.secretKind) && (
                <Muted testId="thread-secret-honest">
                  This key can still do anything {provider ?? 'its service'} allows it to. Use a restricted key if you can.
                </Muted>
              )}
            </fieldset>
          )}
        </>
      )}

      {warning && (
        <div className="text-[11px]" style={{ color: CARD_DANGER_TEXT }} role="alert" data-testid="thread-secret-warning">
          <strong>Check this first.</strong> {mismatchText(warning.hint, siteValues)} If {agent} set this up wrong,
          tell it in the chat instead.
        </div>
      )}
      {error && (
        <Danger testId="thread-secret-error" alert>
          {error}
        </Danger>
      )}
      {picked && (
        <div className="text-[10px]" style={{ color: CARD_MUTED }} data-testid="thread-secret-picked" data-kind={picked.kind} data-phase={picked.phase}>
          <span className="font-mono">{secret.name}</span> {pickedLine}
        </div>
      )}
      {savedNote && (
        <div className="text-[10px] leading-relaxed" style={{ color: CARD_WARN_TEXT }} role="status" data-testid="thread-secret-saved-note">
          {savedNote}
        </div>
      )}
      <div className="flex flex-wrap gap-1.5">
        {/* Save is the card's yes; after a host-mismatch warning, "Save
            anyway" is the risky yes, in the danger fill. Saving and saved,
            it is dimmed like any disabled button (the line above says it). */}
        <CardButton
          label={warning ? 'Save anyway' : 'Save'}
          testId="thread-secret-submit"
          primary={!warning}
          danger={!!warning}
          disabled={!filled || locked || needsSite || unknownInject || injectFix !== null}
          onClick={() => void save()}
        />
      </div>
      {/* Not now: the shared Dismiss's look, the time frame beside it,
          but one tap (no reason step): saying no to a password is one move. */}
      <CardDismiss
        instant
        label="Not now"
        testId="thread-secret-dismiss"
        disabled={locked}
        onDismiss={decline}
        aside={expiry ? <Muted testId="thread-secret-expiry">{expiry}</Muted> : null}
      />
    </CardFrame>
  )
}
