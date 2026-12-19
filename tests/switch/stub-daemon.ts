// A stand-in daemon for the agent-switch measurements: real HTTP and real sockets on loopback, with a chosen delay for
// every trip (and a line rate), so the app's own request code, pools and sockets run as they do against a server.
//
// Nothing here reads a running daemon or a person's home. Every request and every byte typed is kept (`calls`,
// `inputs`), so a spec can say which agent got a key and how many trips a switch made.
import { createServer, type IncomingMessage, type Server, type ServerResponse } from 'node:http'
import Ws from 'ws'
import { DEFAULT_SETTINGS } from '../parity/mock-daemon'

export const STUB_VERSION = '0.47.7'

export interface StubAgent {
  n: number
  projectId: string
  workspaceId: string
  path: string
  handle: string
  /** Rows above the screen in its Chat's terminal. */
  scrollback: number
  /** A second column with a terminal tab of its own. */
  split: boolean
}

export interface StubOptions {
  /** ms for one trip there and back. */
  rtt: number
  /** Bytes per ms towards the app (0: no limit). */
  bytesPerMs?: number
  agents: StubAgent[]
  /** Agents whose Chat the daemon already runs (all by default). */
  features?: string[]
  /** Every agent pinned to the top of the Active list. */
  pinned?: boolean
  /** Over the daemon's default settings. */
  settings?: Record<string, unknown>
}

export interface StubCall { at: number; method: string; path: string; query: string; body: unknown }
export interface StubResize { at: number; agent: string; cols: number; rows: number }
export interface StubInput { at: number; session: string; agent: string; text: string }

/** `ws` is jsdom's; its CommonJS entry is the WebSocket class with the server on it. */
type WebSocket = import('ws').WebSocket
const WebSocketServer = (Ws as unknown as { Server: typeof import('ws').WebSocketServer }).Server
const OPEN = 1

const enc = new TextEncoder()

interface Run { text: string; fg?: number | null; bold?: boolean }
class Bytes {
  parts: number[] = []
  u8(v: number): void { this.parts.push(v & 0xff) }
  u16(v: number): void { this.u8(v); this.u8(v >> 8) }
  u32(v: number): void { this.u16(v & 0xffff); this.u16(Math.floor(v / 0x10000)) }
  u64(v: number): void { this.u32(v % 0x1_0000_0000); this.u32(Math.floor(v / 0x1_0000_0000)) }
  str(s: string): void { const b = enc.encode(s); this.u16(b.length); for (const x of b) this.parts.push(x) }
  row(runs: Run[]): void {
    this.u16(runs.length)
    for (const r of runs) { this.str(r.text); this.u32(r.fg ?? 0xffffffff); this.u32(0xffffffff); this.u8(r.bold ? 1 : 0) }
  }
  rows(rows: Run[][]): void { this.u32(rows.length); for (const r of rows) this.row(r) }
}

const WORDS = 'the agent read the file and changed the test so the switch stays quick while the build runs on another machine'.split(' ')
function line(agent: string, i: number, cols: number): Run[] {
  const words = Array.from({ length: 14 }, (_, k) => WORDS[(i * 7 + k * 3) % WORDS.length]).join(' ')
  return [
    { text: `${agent} `, fg: 0x7dcfff, bold: true },
    { text: `${String(i).padStart(5)} `, fg: 0x565f89 },
    { text: words.slice(0, Math.max(0, cols - agent.length - 8)), fg: i % 5 === 0 ? 0x9ece6a : null },
  ]
}

/** k1 wire frames (crates/kessel-wire/src/k1.rs; the app's reader is kessel-term/gridWire.ts). */
export function k1Snapshot(s: StubSession, scrollback: number): Buffer {
  const b = new Bytes()
  b.u8(0x6b); b.u8(1); b.u8(1)
  b.str(s.id); b.u16(s.cols); b.u16(s.rows); b.u64(s.version); b.u32(0)
  b.u16(s.rows - 1); b.u16(2 + s.typed.length); b.u8(1); b.u8(0)
  b.rows(screenOf(s))
  b.rows(Array.from({ length: scrollback }, (_, i) => line(s.label, i, s.cols)))
  return Buffer.from(b.parts)
}
function k1Delta(s: StubSession): Buffer {
  const b = new Bytes()
  b.u8(0x6b); b.u8(1); b.u8(2)
  b.str(s.id); b.u16(s.cols); b.u16(s.rows); b.u64(s.version); b.u32(0)
  b.u16(s.rows - 1); b.u16(2 + s.typed.length); b.u8(1)
  b.u32(1); b.u16(s.rows - 1); b.row(prompt(s))
  b.rows([])
  return Buffer.from(b.parts)
}
const prompt = (s: StubSession): Run[] => [{ text: '> ', fg: 0xff9e64, bold: true }, { text: s.typed || ' ' }]
const screenOf = (s: StubSession): Run[][] => [
  ...Array.from({ length: s.rows - 1 }, (_, i) => line(s.label, s.scrollback + i, s.cols)),
  prompt(s),
]

export interface StubSession {
  id: string
  key: string
  label: string
  cols: number
  rows: number
  version: number
  typed: string
  scrollback: number
}

export interface StubDaemon {
  port: number
  calls: StubCall[]
  inputs: StubInput[]
  resizes: StubResize[]
  sockets: { at: number; path: string; query: string }[]
  /** Grid frames sent: bytes per attach. */
  frames: { at: number; session: string; bytes: number }[]
  sessions: Map<string, StubSession>
  openGrids(): number
  push(event: unknown): void
  /** Every socket drops, as when the line to the server does. */
  drop(): void
  close(): Promise<void>
}

export function makeAgents(count: number, longAt: number[], splitAt: number[]): StubAgent[] {
  return Array.from({ length: count }, (_, i) => {
    const n = i + 1
    const id = String(n).padStart(2, '0')
    return {
      n,
      projectId: `p${id}`,
      workspaceId: `w${id}`,
      path: `/work/agent-${id}`,
      handle: `agent-${id}`,
      scrollback: longAt.includes(n) ? 5000 : 300,
      split: splitAt.includes(n),
    }
  })
}

const uuid = (kind: number, n: number): string => `${String(kind).padStart(8, '0')}-0000-4000-8000-${String(n).padStart(12, '0')}`

function layoutOf(a: StubAgent): unknown {
  const term = (n: number) => {
    const pg = uuid(6, a.n * 10 + n)
    return {
      id: uuid(7, a.n * 10 + n), title: `Shell ${n}`, mosaicTree: pg,
      paneGroups: { [pg]: { id: pg, activeItemIndex: 0, items: [{ id: uuid(8, a.n * 10 + n), type: 'terminal', paneGroupId: pg }] } },
    }
  }
  const chat = {
    id: uuid(3, a.n), title: 'Chat', mosaicTree: uuid(4, a.n), isSystemAgent: true, pinned: true,
    paneGroups: { [uuid(4, a.n)]: { id: uuid(4, a.n), activeItemIndex: 0, items: [{ id: uuid(5, a.n), type: 'agent', agentName: a.handle, projectPath: a.path, section: 'chat', sessionId: uuid(2, a.n) }] } },
  }
  return { version: 2, tabs: [chat], ...(a.split ? { extraGroups: [{ tabs: [term(1)] }], splitCount: 2 } : {}) }
}

export async function startStubDaemon(opts: StubOptions): Promise<StubDaemon> {
  const { rtt, agents } = opts
  const rate = opts.bytesPerMs ?? 0
  const calls: StubCall[] = []
  const inputs: StubInput[] = []
  const resizes: StubResize[] = []
  const sockets: StubDaemon['sockets'] = []
  const frames: StubDaemon['frames'] = []
  const sessions = new Map<string, StubSession>()
  const eventSockets = new Set<WebSocket>()
  const gridSockets = new Map<WebSocket, StubSession>()
  const projectIds = agents.map((a) => a.projectId)
  const settings: Record<string, unknown> = { ...DEFAULT_SETTINGS, lastActiveProjectId: projectIds[0], lastActiveWorkspaceId: agents[0].workspaceId, ...opts.settings }

  const sessionFor = (key: string, cols = 120, rows = 40, cwd = ''): { s: StubSession; reused: boolean } => {
    const had = [...sessions.values()].find((s) => s.key === key)
    if (had) return { s: had, reused: true }
    const agent = agents.find((a) => a.projectId === key)
    const s: StubSession = {
      id: agent ? uuid(1, agent.n) : uuid(9, sessions.size + 1), key, label: agent ? agent.handle : `shell of ${agents.find((a) => a.path === cwd)?.projectId ?? cwd}`,
      cols, rows, version: 1, typed: '', scrollback: agent ? agent.scrollback : 300,
    }
    sessions.set(s.id, s)
    return { s, reused: false }
  }
  // Every agent's Chat already runs, as on a server that has been up a while.
  for (const a of agents) sessionFor(a.projectId)

  const threadItems = (a: StubAgent) => Array.from({ length: 25 }, (_, i) => ({
    collection: 'thread', seq: i + 1, id: `${a.handle}-m${i + 1}`, conversation_id: uuid(2, a.n),
    doc: { id: `${a.handle}-m${i + 1}`, kind: 'text', from: i % 3 ? a.handle : 'owner', created_at: 1_700_000_000 + i * 600, body: `${a.handle} message ${i + 1}: **done**, with a [link](https://example.com) and \`code\`.\n\n- one\n- two` },
  }))

  const answer = (method: string, path: string, q: URLSearchParams, body: Record<string, unknown>): unknown => {
    const route = path.replace(/^\/cli\//, '')
    const byProject = (): StubAgent | undefined => agents.find((a) => [body.project, q.get('project'), q.get('project_path'), q.get('path')].includes(a.path))
    switch (route) {
      case '/boot-status': return { version: STUB_VERSION, protocol: 1, phase: 'ready', detail: '', instanceId: 'stub', features: opts.features ?? [] }
      case 'auth/whoami': return { username: 'owner', role: 'owner' }
      case 'settings/get': return settings
      case 'settings/update': return Object.assign(settings, body)
      case 'projects/active': return { projectIds, activeWindowHours: 24 }
      case 'projects/list': return agents.map((a, i) => ({
        id: a.projectId, name: a.handle, path: a.path, color: '#7aa2f7', tabOrder: i, lastOpenedAt: 1_700_000_000, worktreeMode: 0, iconUrl: null,
        focusGroupId: null, pinned: 0, manuallyActive: opts.pinned ? 1 : 0, lastInteractionAt: 1_700_000_000, createdAt: 1_700_000_000, agentEnabled: 1, heartbeatEnabled: 0,
        agentMode: 'custom', stateId: null, heartbeatMode: 'off', heartbeatSchedule: null, heartbeatLastFire: null, allowRemoteInstruct: 1, dnsManageEnabled: 0,
        agentsCanCreateConnections: 0, defaultAgent: 'claude', handle: a.handle, agentDisplayName: a.handle, designModeEnabled: 0, mobileTabEnabled: 0,
        workspaces: [{ id: a.workspaceId, projectId: a.projectId, sectionId: null, type: 'main', branch: 'main', name: 'main', tabOrder: 0, worktreePath: a.path, navVisible: 1, createdAt: 1_700_000_000 }],
      }))
      case 'workspace-layouts/load-all': return agents.map((a) => ({ projectId: a.projectId, workspaceId: a.workspaceId, layoutJson: JSON.stringify(layoutOf(a)), revision: 1 }))
      case 'workspace-layouts/load': {
        const a = agents.find((x) => x.projectId === (q.get('project_id') ?? q.get('projectId')))
        return a ? { layoutJson: JSON.stringify(layoutOf(a)), revision: 1 } : null
      }
      case 'workspace-layouts/save': return { revision: 2 }
      case 'workspace/ensure-pinned-chat': {
        const a = byProject()
        if (!a) return {}
        const { s } = sessionFor(a.projectId)
        return { sessionId: s.id, claudeSessionId: uuid(2, a.n), provider: 'claude', command: 'claude', args: [], reused: true }
      }
      case 'sessions/lookup-by-agent': return { sessionAlive: true }
      case 'sessions/v2/spawn': {
        const name = String(body.agent_name)
        const cwd = String(body.cwd ?? '')
        const { s, reused } = sessionFor(agents.some((a) => a.projectId === name) ? name : `${name} in ${cwd}`, Number(body.cols) || 120, Number(body.rows) || 40, cwd)
        return { sessionId: s.id, agentName: name, cols: s.cols, rows: s.rows, reused }
      }
      case 'sessions/list-for-workspace': {
        const at = q.get('path')
        return [...sessions.values()].flatMap((s) => {
          const a = agents.find((x) => x.projectId === s.key)
          return a && (at === '/' || a.path === at) ? [{ agentName: s.key, sessionId: s.id, conversationId: uuid(2, a.n), command: 'claude', cwd: a.path, isV2: true }] : []
        })
      }
      case 'agents/list': { const a = byProject(); return a ? [{ name: a.handle, agentType: 'custom', isManager: false }] : [] }
      case 'chat/list': { const a = byProject(); return a ? [{ sessionId: uuid(2, a.n), title: `${a.handle} chat`, timestamp: 1_700_000_000, messageCount: 12, provider: 'claude' }] : [] }
      case 'chat/custom-names': return {}
      case 'workspace/agent-display-name': { const a = byProject(); return { name: a?.handle ?? '', displayName: a?.handle ?? '' } }
      case 'fs/read-dir': return Array.from({ length: 30 }, (_, i) => ({ name: i < 8 ? `folder-${i}` : `file-${i}.ts`, path: `${q.get('path')}/${i < 8 ? `folder-${i}` : `file-${i}.ts`}`, isDirectory: i < 8, size: 1000, modifiedAt: 1_700_000_000 }))
      case 'thread': {
        const a = agents.find((x) => x.handle === (q.get('addr') ?? '').split('::')[0] || uuid(2, x.n) === q.get('addr'))
        const after = Number(q.get('after_seq') ?? 0)
        return a ? { conversation_id: uuid(2, a.n), items: threadItems(a).filter((i) => i.seq > after), has_more: false } : { conversation_id: '', items: [] }
      }
      case 'thread/post': {
        const a = agents.find((x) => x.handle === String(body.addr ?? '').split('::')[0] || uuid(2, x.n) === body.addr)
        const id = String(body.client_msg_id ?? body.clientMsgId ?? `post-${calls.length}`)
        return { ok: true, id, seq: 1000 + calls.length, conversation_id: a ? uuid(2, a.n) : '', collection: 'thread', doc: { id, kind: 'text', from: 'owner', body: body.text, created_at: 1_700_000_000 } }
      }
      case 'terminal/send-message': return { success: true, delivered: true, status: 'delivered' }
      case 'claude-auth/status': return { state: 'unknown', expiresAt: null, secondsRemaining: null, schedulerInstalled: false }
      default: return method === 'GET' && /\/(list|list-running|load-all|running|pinned|history|unread)$/.test(path) ? [] : {}
    }
  }

  const readBody = (req: IncomingMessage): Promise<string> => new Promise((done) => {
    let s = ''
    req.on('data', (c: Buffer) => { s += c.toString() })
    req.on('end', () => done(s))
  })
  const server: Server = createServer((req: IncomingMessage, res: ServerResponse) => {
    const url = new URL(req.url ?? '/', 'http://stub')
    res.setHeader('Access-Control-Allow-Origin', req.headers.origin ?? '*')
    res.setHeader('Access-Control-Allow-Headers', String(req.headers['access-control-request-headers'] ?? '*'))
    res.setHeader('Access-Control-Allow-Methods', 'GET, POST, OPTIONS')
    res.setHeader('Access-Control-Allow-Credentials', 'true')
    // As the daemon does: the app asks once, not before every call.
    res.setHeader('Access-Control-Max-Age', '600')
    if (req.method === 'OPTIONS') { res.writeHead(204).end(); return }
    void readBody(req).then((raw) => {
      let body: Record<string, unknown> = {}
      try { body = raw ? JSON.parse(raw) as Record<string, unknown> : {} } catch { /* not JSON: kept as {} */ }
      calls.push({ at: Date.now(), method: req.method ?? 'GET', path: url.pathname, query: url.searchParams.toString().replace(/token=[^&]*&?/, ''), body })
      const text = JSON.stringify(answer(req.method ?? 'GET', url.pathname, url.searchParams, body))
      setTimeout(() => { res.writeHead(200, { 'Content-Type': 'application/json' }).end(text) }, rtt + (rate ? text.length / rate : 0))
    })
  })
  // A small answer goes out at once, as the daemon's does.
  server.on('connection', (s) => s.setNoDelay(true))

  const wss = new WebSocketServer({ noServer: true })
  server.on('upgrade', (req, socket, head) => {
    const url = new URL(req.url ?? '/', 'http://stub')
    sockets.push({ at: Date.now(), path: url.pathname, query: url.searchParams.toString().replace(/token=[^&]*&?/, '') })
    setTimeout(() => wss.handleUpgrade(req, socket, head, (ws) => connected(ws, url)), rtt)
  })
  const gridSend = (ws: WebSocket, s: StubSession, bytes: Buffer, after = 0): void => {
    frames.push({ at: Date.now(), session: s.id, bytes: bytes.length })
    setTimeout(() => { if (ws.readyState === OPEN) ws.send(bytes) }, after + (rate ? bytes.length / rate : 0))
  }
  const connected = (ws: WebSocket, url: URL): void => {
    ws.on('error', () => { /* the page went away */ })
    if (url.pathname === '/cli/sessions/grid') {
      const s = sessions.get(url.searchParams.get('session') ?? '')
      // As the daemon does for a session it doesn't have.
      if (!s) { ws.send(JSON.stringify({ event: 'error', payload: { message: 'session not found in v2 session map' } })); ws.close(); return }
      gridSockets.set(ws, s)
      ws.on('close', () => gridSockets.delete(ws))
      ws.send(JSON.stringify({ event: 'label_initial', payload: { label: s.label } }))
      gridSend(ws, s, k1Snapshot(s, s.scrollback))
      ws.on('message', (data) => setTimeout(() => {
        const m = JSON.parse(String(data)) as { action?: string; text?: string; cols?: number; rows?: number }
        if (m.action === 'input' && typeof m.text === 'string') {
          inputs.push({ at: Date.now(), session: s.id, agent: s.label, text: m.text })
          s.typed = (s.typed + m.text.replace(/[^ -~]/g, '')).slice(-60)
          s.version += 1
          for (const [other, os] of gridSockets) if (os === s) gridSend(other, s, k1Delta(s), rtt / 2)
        } else if (m.action === 'resize' && m.cols && m.rows) {
          resizes.push({ at: Date.now(), agent: s.label, cols: m.cols, rows: m.rows })
          if (m.cols === s.cols && m.rows === s.rows) return
          s.cols = m.cols; s.rows = m.rows; s.version += 1
          for (const [other, os] of gridSockets) if (os === s) gridSend(other, s, k1Snapshot(s, s.scrollback), rtt / 2)
        }
      }, rtt / 2))
      return
    }
    if (url.pathname === '/cli/sessions/events') {
      eventSockets.add(ws)
      ws.on('close', () => eventSockets.delete(ws))
      ws.send(JSON.stringify({ kind: 'hello', workspace_path: url.searchParams.get('path') ?? '', subscriber_id: 1, instance_id: 'stub' }))
    }
  }

  await new Promise<void>((ok) => server.listen(0, '127.0.0.1', ok))
  const address = server.address()
  if (!address || typeof address === 'string') throw new Error('stub daemon: no port')
  return {
    port: address.port, calls, inputs, resizes, sockets, frames, sessions,
    openGrids: () => gridSockets.size,
    push: (event) => { for (const ws of eventSockets) ws.send(JSON.stringify(event)) },
    drop: () => { for (const ws of wss.clients) ws.terminate() },
    close: async () => {
      for (const ws of wss.clients) ws.terminate()
      server.closeAllConnections()
      await new Promise<void>((ok) => server.close(() => ok()))
    },
  }
}
