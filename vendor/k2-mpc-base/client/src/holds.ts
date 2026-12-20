// The holds index's data (kit v0.29.1; docs/SESSIONS.md, "The holds index"): who holds which
// doc across a host's loaded docs, as the kit's `HoldsEvent::to_json` encodes it, and a pure fold
// of its events into a table. Data only, no DOM: a host's list ("Agents working") draws from it.
// The kit's own fold (crates/base/src/session/holds_test_kit.rs) and this one read one recorded
// stream (test/golden/holds-stream.json) and must reach the same table.

/** A doc's place: the host's space (a workspace) and the doc's path in it. */
export interface HoldKey {
  space: string;
  path: string;
}

/** `editing` (an edit or a caret move within the editor window, or a tier-0 doc's lease),
 * else `claiming` (a live claim), else `viewing`. */
export type HoldMode = "editing" | "claiming" | "viewing";

/** One participant in one doc. Never doc text. */
export interface HoldRow {
  key: HoldKey;
  /** The pack's name (`markdown`, `csv`, a tier-0 pack's). */
  pack: string;
  tier: "text" | "keyed" | "blob";
  pid: string;
  name: string;
  colour: string;
  /** `person`, `agent`, `app`... */
  kind: string;
  /** The agent this helper works for. */
  part_of: string | null;
  on_behalf_of: string | null;
  /** Any connection is held (stays until it leaves). */
  held: boolean;
  /** Joined past the doc's participants cap: no roster row, but a row here. */
  watcher: boolean;
  connections: number;
  mode: HoldMode;
  claims: number;
  /** Host clock: the earliest join among its connections now in the doc. */
  since_ms: number;
  /** Host clock: its latest call, to the kit's `activity_step_ms`. */
  last_active_ms: number;
  last_edit_ms: number | null;
  /** Its own line on what it is doing, at most 120 characters. */
  doing: string | null;
}

/** The fields of a row that changed: each one present changed. */
export type HoldPatch = Partial<Omit<HoldRow, "key" | "pack" | "tier" | "pid" | "kind" | "since_ms">>;

/** One participant an `ended` event ended, with its docs. */
export interface EndedPid {
  pid: string;
  keys: HoldKey[];
}

/** One event of the holds index. Every event but `snapshot` has the next number (`seq`) of
 * one counter; a filtered subscriber sees gaps, never a number again or a lower one. */
export type HoldsEvent =
  | { kind: "snapshot"; seq: number; rows: HoldRow[] }
  | { kind: "opened"; seq: number; row: HoldRow }
  | { kind: "changed"; seq: number; key: HoldKey; pid: string; patch: HoldPatch }
  | { kind: "left"; seq: number; key: HoldKey; pid: string; reason: string }
  | { kind: "ended"; seq: number; pid: string; reason: string; ended: EndedPid[] }
  | { kind: "moved"; seq: number; from: HoldKey; to: HoldKey }
  | { kind: "closed"; seq: number; key: HoldKey; reason: string };

/** A subscriber's table: the rows by doc and pid, and the last number it applied. */
export interface HoldsTable {
  readonly seq: number;
  readonly rows: ReadonlyMap<string, HoldRow>;
}

const id = (k: HoldKey, pid: string) => JSON.stringify([k.space, k.path, pid]);
const sameDoc = (a: HoldKey, b: HoldKey) => a.space === b.space && a.path === b.path;

/** The table before any event. */
export function emptyHolds(): HoldsTable {
  return { seq: 0, rows: new Map() };
}

/**
 * `table` with `event` applied, a new table (the given one is never changed). A `snapshot`
 * replaces everything; `changed` patches a row (a row it doesn't have is left alone); `left`
 * drops one row; `ended` drops every listed pid's row in every listed doc; `moved` moves every
 * row of a doc to its new key; `closed` drops every row of a doc.
 */
export function applyHolds(table: HoldsTable, event: HoldsEvent): HoldsTable {
  const rows = new Map(table.rows);
  switch (event.kind) {
    case "snapshot":
      return { seq: event.seq, rows: new Map(event.rows.map((r) => [id(r.key, r.pid), copy(r)])) };
    case "opened":
      rows.set(id(event.row.key, event.row.pid), copy(event.row));
      break;
    case "changed": {
      const k = id(event.key, event.pid);
      const r = rows.get(k);
      if (r) rows.set(k, { ...r, ...event.patch });
      break;
    }
    case "left":
      rows.delete(id(event.key, event.pid));
      break;
    case "ended":
      for (const e of event.ended) for (const k of e.keys) rows.delete(id(k, e.pid));
      break;
    case "moved":
      for (const [k, r] of table.rows) {
        if (!sameDoc(r.key, event.from)) continue;
        rows.delete(k);
        rows.set(id(event.to, r.pid), { ...r, key: { ...event.to } });
      }
      break;
    case "closed":
      for (const [k, r] of table.rows) if (sameDoc(r.key, event.key)) rows.delete(k);
      break;
  }
  return { seq: event.seq, rows };
}

const copy = (r: HoldRow): HoldRow => ({ ...r, key: { ...r.key } });

/** The rows sorted as the kit's snapshot sorts them: by space, then path, then pid. */
export function holdsRows(table: HoldsTable): HoldRow[] {
  const cmp = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);
  return [...table.rows.values()].sort((a, b) => cmp(a.key.space, b.key.space) || cmp(a.key.path, b.key.path) || cmp(a.pid, b.pid));
}

/** Whether a row is working in its doc, for a list of who works where: held, or (through
 * one-shot calls) editing or claiming. A one-shot read is a peek, and comes and goes. */
export function holdsListed(row: HoldRow): boolean {
  return row.held || row.mode !== "viewing";
}

/**
 * The listed rows no one shows: `shown(row)` says whether the host shows a row's doc (a tab
 * in the workspace, open in this window). Each row counts: a doc two agents hold is two.
 */
export function hiddenCount(table: HoldsTable, shown: (row: HoldRow) => boolean = () => false): number {
  let n = 0;
  for (const r of table.rows.values()) if (holdsListed(r) && !shown(r)) n++;
  return n;
}
