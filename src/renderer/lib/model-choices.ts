// The models K2 offers per harness, and the rows of the model picker
// (0.46.13): the Thread's `/model` menu and Settings → Providers / Models
// "Default model". One list, so the workspace default, the server default
// and a chat's switch offer the same models.

/** The CLI binary a preset command runs (first token, path and `.exe` stripped). */
export function binaryTokenFromCommand(command: string): string {
  const first = command.trim().split(/\s+/)[0] ?? ''
  const base = first.split(/[/\\]/).pop() ?? first
  return base.replace(/\.exe$/i, '')
}

/** The server-default key (`defaultModels`) for a CLI binary, if it has one. */
export function defaultModelHarness(bin: string): string | null {
  const b = bin === 'agent' ? 'cursor-agent' : bin
  return DEFAULT_MODEL_HARNESSES.includes(b) ? b : null
}

/** Harnesses a server default model can be set for (the daemon's list). */
export const DEFAULT_MODEL_HARNESSES: readonly string[] = ['claude', 'codex', 'grok', 'gemini', 'cursor-agent', 'pi']

/** The models K2 suggests for a harness's CLI binary. */
export function modelSuggestionsForAgent(command: string): string[] {
  switch (binaryTokenFromCommand(command)) {
    case 'claude':
      return ['opus', 'sonnet', 'haiku']
    case 'codex':
      return ['gpt-5.3-codex', 'o3', 'gpt-4.1']
    case 'grok':
      return ['grok-4', 'grok-3-mini']
    case 'gemini':
      return ['gemini-2.5-pro', 'gemini-2.5-flash']
    case 'cursor-agent':
    case 'agent':
      return ['composer-1']
    default:
      return []
  }
}

/** A model's name for people ("Opus 5.5"); an id without one shows as itself. */
const LABELS: Record<string, { name: string; note?: string }> = {
  opus: { name: 'Opus 5.5', note: 'Most capable' },
  sonnet: { name: 'Sonnet 5.5', note: 'Balanced' },
  haiku: { name: 'Haiku 5.5', note: 'Fastest' },
}

export function modelLabel(id: string): string {
  return LABELS[id]?.name ?? id
}

/** A model id as a person says it, for lists that show whatever id a
 *  session reports: the picker's names for its short ids ("opus" →
 *  "Opus 5.5"); a full Claude id read as its family and version, with any
 *  date dropped ("claude-opus-5-5" → "Opus 5.5", "claude-opus-4-20250514" →
 *  "Opus 4", "claude-3-5-sonnet-20241022" → "Sonnet 3.5"), and a 1M-context
 *  id says so ("Opus 4.6 (1M)"). Any other id shows as itself. */
export function friendlyModelLabel(id: string): string {
  const raw = id.trim()
  if (LABELS[raw]) return LABELS[raw].name
  const wide = /\[1m\]$/i.test(raw)
  const bare = raw.replace(/\[1m\]$/i, '').toLowerCase()
  const cap = (w: string): string => w.charAt(0).toUpperCase() + w.slice(1)
  const ver = (major: string, minor: string | undefined): string => (minor ? `${major}.${minor}` : major)
  // claude-<family>-<major>[-<minor>][-<yyyymmdd>]
  const now = /^claude-([a-z]+)-(\d+)(?:-(\d{1,2}))?(?:-\d{8})?$/.exec(bare)
  // claude-<major>[-<minor>]-<family>[-<yyyymmdd>] (the older order)
  const old = now ? null : /^claude-(\d+)(?:-(\d{1,2}))?-([a-z]+)(?:-\d{8})?$/.exec(bare)
  const name = now ? `${cap(now[1])} ${ver(now[2], now[3])}` : old ? `${cap(old[3])} ${ver(old[1], old[2])}` : null
  if (!name) return raw
  return wide ? `${name} (1M)` : name
}

/** The model's family ("Opus" for Opus 5.5): its name's first word; an id
 *  without a name shows as itself. */
export function modelFamilyLabel(id: string): string {
  return LABELS[id] ? LABELS[id].name.split(' ')[0] : id
}

export function modelNote(id: string): string | undefined {
  return LABELS[id]?.note
}

/** One picker row. `value` '' is the server default (Thread) or "Harness
 *  default" (Settings): no model of its own. */
export interface ModelRow {
  value: string
  label: string
  secondary?: string
}

/** The picker's rows. `harness` is the CLI binary; `serverDefault` names the
 *  first row (`thread` mode: "Server default (Opus 5.5)"; `setting` mode:
 *  "Harness default"); `query` filters by id and name, case-insensitive. A
 *  current model that isn't a suggestion still gets its row. */
export function modelPickerRows(input: {
  harness: string
  mode: 'thread' | 'setting'
  serverDefault?: string | null
  current?: string | null
  query?: string
}): ModelRow[] {
  const ids = [...modelSuggestionsForAgent(input.harness)]
  const cur = input.current?.trim()
  if (cur && !ids.includes(cur)) ids.push(cur)
  const first: ModelRow =
    input.mode === 'thread'
      ? {
          value: '',
          label: input.serverDefault ? `Server default (${modelLabel(input.serverDefault)})` : 'Server default (harness picks)',
          secondary: 'Set in Settings → Providers / Models',
        }
      : { value: '', label: 'Harness default', secondary: 'The harness picks' }
  const rows: ModelRow[] = [first, ...ids.map((id) => ({ value: id, label: modelLabel(id), secondary: modelNote(id) }))]
  const q = (input.query ?? '').trim().toLowerCase()
  if (!q) return rows
  return rows.filter((r) => r.label.toLowerCase().includes(q) || r.value.toLowerCase().includes(q))
}

/** Which row is checked: the current model's row; the server default's
 *  (Thread) or "Harness default" (Settings) when none is set or it is the
 *  default. */
export function checkedModelRow(rows: readonly ModelRow[], current: string | null | undefined, serverDefault?: string | null): string {
  const cur = current?.trim() ?? ''
  if (!cur || (serverDefault && cur === serverDefault)) return ''
  return rows.some((r) => r.value === cur) ? cur : ''
}

/** The model the composer names for a chat: the one it's on, else the
 *  server default; none for a harness without models (a shell), or when K2
 *  knows neither. */
export function composeModelId(o: { harness: string; current: string | null; serverDefault: string | null }): string | null {
  // The answer is the daemon's: read each field only when it is a string.
  const text = (v: unknown): string => (typeof v === 'string' ? v.trim() : '')
  if (!defaultModelHarness(binaryTokenFromCommand(text(o.harness)))) return null
  return text(o.current) || text(o.serverDefault) || null
}
