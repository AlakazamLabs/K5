// The live-edit rebase (amendment E-LIVE): a line-for-line port of the kit's
// `session/rebase.rs` (`map_point`, `map_range`, `rebase_ours`, `rebase_incoming`), without
// its planted mutants. The server (`Session::edit_at_base`) and this client apply the same
// rules, so both compute the same text; the shared vectors (`test/vectors/live_rebase.json`,
// written by the Rust kit) pin it.
//
// - `rebaseOurs` (the server's role, and the client's for its own pending change): ours was
//   made later, so at a tie ours goes after theirs; competing text refuses (rule 4 (b)).
// - `rebaseIncoming` (the client mirror): an incoming server change carried through the
//   client's own pending change; at a tie the incoming one goes before. Never refuses.

import { apply, byteToIndex, coalesce, utf8Len, type Hunk } from "./hunk";

/** Where a rebase found competing text (rule 4 (b)), as the kit's `LiveConflict`. */
export interface LiveConflict {
  /** Which of ours: its index among our hunks as carried to that step. */
  ours: number;
  /** Our hunk's deleted range (or insertion point) where it met theirs, before theirs. */
  start: number;
  end: number;
  insert: string;
  /** Theirs: the step (index of the change, from 0) and the hunk's range. */
  step: number;
  theirsStart: number;
  theirsEnd: number;
  why: "replacement" | "insert_inside_deleted";
}

export type RebaseResult = { ok: Hunk[] } | { conflict: LiveConflict };

interface Piece {
  at: number;
  /** r2.3 S3: the insertion point's other tie-break placement (left bias at every tie), so
   * an insertion conflicts as "strictly inside" only when it is under both placements. */
  lo: number;
  insert: string;
  dels: Array<[number, number]>;
  replacement: boolean;
  index: number;
}

/**
 * Where an insertion point `at` (of the text before `theirs`) goes when `theirs` (canonical)
 * is applied. `after`: at a tie, ours goes after theirs' inserted text; else before it. A
 * point strictly inside a range theirs deleted goes after theirs' inserted text there.
 */
export function mapPoint(at: number, theirs: readonly Hunk[], after: boolean): number {
  let delta = 0;
  for (const t of theirs) {
    const ts = t.start;
    const te = t.end;
    const j = utf8Len(t.insert);
    if (at < ts) break;
    if (ts === te) {
      if (at === ts && !after) break;
      delta += j;
      continue;
    }
    if (at === ts) return after ? ts + delta + j : ts + delta;
    if (at < te) return ts + delta + j;
    delta += j - (te - ts);
  }
  return at + delta;
}

/**
 * What survives of the deleted range `[a, b)` (of the text before `theirs`) once `theirs` is
 * applied: the characters theirs didn't delete, as ranges of the text after it, split around
 * every insertion of theirs, which they never cover.
 */
export function mapRange(a: number, b: number, theirs: readonly Hunk[]): Array<[number, number]> {
  const out: Array<[number, number]> = [];
  let delta = 0;
  let cur = a;
  for (const t of theirs) {
    const ts = t.start;
    const te = t.end;
    const grow = utf8Len(t.insert) - (te - ts);
    if (te <= cur && (ts < cur || ts === te)) {
      delta += grow;
      continue;
    }
    if (ts >= b) break;
    const start = cur + delta;
    if (ts > cur) out.push([start, Math.max(ts, cur) + delta]);
    delta += grow;
    cur = Math.max(cur, te);
  }
  if (cur < b) out.push([cur + delta, Math.max(b, cur) + delta]);
  const merged: Array<[number, number]> = [];
  for (const [s, e] of out) {
    if (s >= e) continue;
    const l = merged[merged.length - 1];
    if (l && l[1] === s) l[1] = e;
    else merged.push([s, e]);
  }
  return merged;
}

function insideDeleted(x: number, theirs: readonly Hunk[]): boolean {
  return theirs.some((t) => t.start < x && x < t.end);
}

function pieces(hunks: readonly Hunk[]): Piece[] {
  return hunks.map((h, index) => ({
    at: h.start,
    lo: h.start,
    insert: h.insert,
    dels: h.start < h.end ? [[h.start, h.end]] : [],
    replacement: h.start < h.end && h.insert.length > 0,
    index,
  }));
}

function hunksOf(ps: Piece[]): Hunk[] {
  const out: Hunk[] = [];
  for (const p of ps) {
    let k = 0;
    if (p.insert.length > 0) {
      let end = p.at;
      if (p.dels.length > 0 && p.dels[0][0] === p.at) {
        end = p.dels[0][1];
        k = 1;
      }
      out.push({ start: p.at, end, insert: p.insert });
    }
    for (; k < p.dels.length; k++) out.push({ start: p.dels[k][0], end: p.dels[k][1], insert: "" });
  }
  // stable: ties keep their order (as Rust's sort_by_key)
  const keyed = out.map((h, i) => ({ h, i }));
  keyed.sort((x, y) => {
    if (x.h.start !== y.h.start) return x.h.start - y.h.start;
    const dx = x.h.end > x.h.start ? 1 : 0;
    const dy = y.h.end > y.h.start ? 1 : 0;
    if (dx !== dy) return dx - dy;
    return x.i - y.i;
  });
  return coalesce(keyed.map((k) => k.h));
}

function carry(
  ps: Piece[],
  theirs: readonly Hunk[],
  after: boolean,
  check: number | null,
  before: (() => string) | null = null,
): { ok: Piece[] } | { conflict: LiveConflict } {
  const out: Piece[] = [];
  for (const p of ps) {
    let placed: number | null = null;
    if (check !== null) {
      for (const t of theirs) {
        const ts = t.start;
        const te = t.end;
        const conflict = (start: number, end: number, why: LiveConflict["why"]) => ({
          conflict: {
            ours: p.index,
            start,
            end,
            insert: p.insert,
            step: check,
            theirsStart: ts,
            theirsEnd: te,
            why,
          },
        });
        const deleting = p.dels.find(([s, e]) => Math.max(s, ts) < Math.min(e, te));
        if (ts < te) {
          if (p.replacement) {
            if (deleting) return conflict(deleting[0], deleting[1], "replacement");
          } else if (
            p.dels.length === 0 &&
            p.insert.length > 0 &&
            ts < p.at &&
            p.at < te &&
            insideDeleted(p.lo, theirs) // r2.3 S3: strictly inside under both placements
          ) {
            // placed behind a changed word where the edit asks for it and it has a clear place
            const off = before ? behindWord(before(), t, p.at, p.insert) : null;
            if (off === null) return conflict(p.at, p.at, "insert_inside_deleted");
            placed = mapPoint(ts, theirs, false) + off;
          }
        }
      }
    }
    const at = placed ?? mapPoint(p.at, theirs, after);
    const lo = Math.min(mapPoint(p.lo, theirs, false), at);
    const dels: Array<[number, number]> = [];
    for (const [s, e] of p.dels) dels.push(...mapRange(s, e, theirs));
    out.push({ ...p, at, lo, dels });
  }
  return { ok: out };
}

/** The gap form of carried pieces (as the kit's `gaps_of`): each insertion at its point and
 * each surviving deleted range as its own hunk, sorted; insertions at one point joined. */
function gapsOf(ps: readonly Piece[]): Hunk[] {
  const out: Hunk[] = [];
  for (const p of ps) {
    if (p.insert.length > 0) out.push({ start: p.at, end: p.at, insert: p.insert });
    for (const [s, e] of p.dels) out.push({ start: s, end: e, insert: "" });
  }
  const keyed = out.map((h, i) => ({ h, i }));
  keyed.sort((x, y) => {
    if (x.h.start !== y.h.start) return x.h.start - y.h.start;
    const dx = x.h.end > x.h.start ? 1 : 0;
    const dy = y.h.end > y.h.start ? 1 : 0;
    if (dx !== dy) return dx - dy;
    return x.i - y.i;
  });
  const joined: Hunk[] = [];
  for (const { h } of keyed) {
    const l = joined[joined.length - 1];
    if (l && l.start === l.end && h.start === h.end && l.start === h.start) l.insert += h.insert;
    else joined.push({ ...h });
  }
  return joined;
}

/**
 * A change being carried (amendment E-LIVE r2.3, the kit's `Carried`): its hunks **as sent**,
 * carried through every later change without re-canonicalizing between steps; only the
 * result (`hunks()`) is canonical. The server carries an edit this way through the changes
 * since its base; the client mirrors it for its own pending change.
 */
export class Carried {
  private constructor(private readonly ps: Piece[]) {}

  /** Start carrying `hunks` (joined where they touch, as sent). */
  static of(hunks: readonly Hunk[]): Carried {
    return new Carried(pieces(coalesce(hunks)));
  }

  /** Carried through `theirs` (applied first by the server): ours after at a tie; competing
   * text refuses (rule 4 (b)), naming our hunk's index as sent and the `step`. */
  /** `before`: the text before `theirs`, for an edit that asks for what is typed behind a changed
   * word to be placed there (`behindWord`; asked only where it would refuse). */
  through(
    theirs: readonly Hunk[],
    step: number,
    before: (() => string) | null = null,
  ): { ok: Carried } | { conflict: LiveConflict } {
    const r = carry(this.ps, theirs, true, step, before);
    return "conflict" in r ? r : { ok: new Carried(r.ok) };
  }

  /** Carried through the client's own `pending` change (incoming first at a tie). Never
   * refuses. */
  mirrored(pending: readonly Hunk[]): Carried {
    const r = carry(this.ps, pending, false, null);
    if ("conflict" in r) throw new Error("the mirror never refuses");
    return new Carried(r.ok);
  }

  /** The canonical hunks of the change now. */
  hunks(): Hunk[] {
    return hunksOf(this.ps.map((p) => ({ ...p, dels: p.dels.map((d) => [d[0], d[1]] as [number, number]) })));
  }

  /** The gap form: an incoming change is mirrored through this, not through `hunks()`. */
  gaps(): Hunk[] {
    return gapsOf(this.ps);
  }

  isEmpty(): boolean {
    return this.ps.every((p) => p.insert.length === 0 && p.dels.length === 0);
  }
}

/**
 * **The server's rebase** (rules 2–5): carry `ours` (hunks on the base version's text) through
 * `since` (each change applied after the base, in server order, each in its own pre-change
 * coordinates), as sent (r2.3). At a tie ours goes after; competing text refuses. The result
 * is canonical, on the text after the last change. `base`: the base version's text, for an edit
 * that asks for what is typed behind a changed word to be placed there (`behindWord`).
 */
export function rebaseOurs(
  ours: readonly Hunk[],
  since: readonly (readonly Hunk[])[],
  base: string | null = null,
): RebaseResult {
  let text = base;
  let c = Carried.of(ours);
  for (let step = 0; step < since.length; step++) {
    const now = text;
    const r = c.through(since[step], step, now === null ? null : () => now);
    if (text !== null) text = apply(text, since[step]);
    if ("conflict" in r) return r;
    c = r.ok;
  }
  return { ok: c.hunks() };
}

/**
 * **The client mirror** (rule 3): carry an `incoming` change (on the text before the
 * client's own `pending` change) through `pending`: at a tie the incoming one goes before.
 * Never refuses. The result is canonical, on the client's text with `pending` applied. When
 * `pending` is itself being carried, pass its gap form (`Carried.gaps()`).
 */
export function rebaseIncoming(incoming: readonly Hunk[], pending: readonly Hunk[]): Hunk[] {
  return Carried.of(incoming).mirrored(pending).hunks();
}

// ---- typed behind a word that changed (the kit's `rebase::behind_word`) ----
// The word rules are the kit's (`text::diff::units`, `text::lines`), character for character.

/** A character's code point. */
const cp = (c: string): number => c.codePointAt(0) ?? 0;

/** Rust's `char::is_whitespace` (Unicode White_Space). */
function isSpace(c: string): boolean {
  const x = cp(c);
  return (
    (x >= 0x9 && x <= 0xd) || x === 0x20 || x === 0x85 || x === 0xa0 || x === 0x1680 ||
    (x >= 0x2000 && x <= 0x200a) || x === 0x2028 || x === 0x2029 || x === 0x202f || x === 0x205f || x === 0x3000
  );
}

/** The kit's `lines::stands_alone`: a Chinese or Japanese character is a word of its own. */
function standsAlone(c: string): boolean {
  const x = cp(c);
  return (
    x >= 0x2e80 &&
    ((x >= 0x2e80 && x <= 0x2fdf) || (x >= 0x3005 && x <= 0x3007) || (x >= 0x3040 && x <= 0x30ff) ||
      (x >= 0x3100 && x <= 0x312f) || (x >= 0x31a0 && x <= 0x31bf) || (x >= 0x31f0 && x <= 0x31ff) ||
      (x >= 0x3400 && x <= 0x4dbf) || (x >= 0x4e00 && x <= 0x9fff) || (x >= 0xf900 && x <= 0xfaff) ||
      (x >= 0xff66 && x <= 0xff9f) || (x >= 0x20000 && x <= 0x3ffff))
  );
}

/** The kit's `lines::is_mark`: a mark that belongs to the character before it. */
function isMark(c: string): boolean {
  const x = cp(c);
  return (
    x >= 0x300 &&
    ((x >= 0x300 && x <= 0x36f) || x === 0x200d || (x >= 0x3099 && x <= 0x309a) || (x >= 0xfe00 && x <= 0xfe0f) ||
      (x >= 0xff9e && x <= 0xff9f) || (x >= 0xe0100 && x <= 0xe01ef))
  );
}

/** The kit's `lines::is_punctuation`: a sign that stands around words. */
export function isPunctuation(c: string): boolean {
  const x = cp(c);
  return (
    (x >= 0x21 && x <= 0x2f) || (x >= 0x3a && x <= 0x40) || (x >= 0x5b && x <= 0x60) || (x >= 0x7b && x <= 0x7e) ||
    x === 0xa1 || x === 0xa7 || x === 0xab || x === 0xb6 || x === 0xb7 || x === 0xbb || x === 0xbf ||
    (x >= 0x2010 && x <= 0x2027) || (x >= 0x2030 && x <= 0x205e) || (x >= 0x3001 && x <= 0x3003) ||
    (x >= 0x3008 && x <= 0x3011) || (x >= 0x3014 && x <= 0x301f) || x === 0x30fb || (x >= 0xff01 && x <= 0xff0f) ||
    (x >= 0xff1a && x <= 0xff20) || (x >= 0xff3b && x <= 0xff40) || (x >= 0xff5b && x <= 0xff65)
  );
}

/** The kit's `diff::starts_word`: a word starts at `b`, after `a`. */
function startsWord(a: string, b: string): boolean {
  if (isMark(b)) return isSpace(a);
  if (a === "\r" && b === "\n") return false;
  if (a === "\n" || a === "\r" || b === "\n" || b === "\r") return true;
  if (isSpace(b)) return false;
  return isSpace(a) || standsAlone(a) || standsAlone(b);
}

/** Rust's `char::is_alphanumeric`, and `_`: a name's characters. */
const NAME = /^[\p{Alphabetic}\p{N}_]$/u;

/** The kit's `diff::parts_name`: text without blanks may be cut between `a` and `b`. */
function partsName(a: string, b: string): boolean {
  return !(isSpace(b) || isMark(b) || (NAME.test(a) && NAME.test(b)));
}

/** The kit's `diff::units`: `s` cut where each word starts (a word with the blanks after it), and
 * a piece of more than 128 characters (`WORD_REACH`) also where text without blanks may be. */
function units(s: string): string[] {
  const chars = Array.from(s);
  const out: string[][] = [];
  for (let i = 0; i < chars.length; i++) {
    if (i === 0 || startsWord(chars[i - 1], chars[i])) out.push([]);
    out[out.length - 1].push(chars[i]);
  }
  const cut: string[] = [];
  for (const u of out) {
    if (u.length <= 128) {
      cut.push(u.join(""));
      continue;
    }
    let from = 0;
    for (let i = 1; i < u.length; i++) {
      if (partsName(u[i - 1], u[i])) {
        cut.push(u.slice(from, i).join(""));
        from = i;
      }
    }
    cut.push(u.slice(from).join(""));
  }
  return cut;
}

/** The ends of `s`'s words, in UTF-8 bytes. */
function wordEnds(s: string): number[] {
  const out: number[] = [];
  let at = 0;
  for (const u of units(s)) {
    const w = trimEndSpace(u);
    if (w !== "") out.push(at + utf8Len(w));
    at += utf8Len(u);
  }
  return out;
}

/** `s` without the blanks at its end (Rust's `trim_end`). */
function trimEndSpace(s: string): string {
  const c = Array.from(s);
  let n = c.length;
  while (n > 0 && isSpace(c[n - 1])) n--;
  return c.slice(0, n).join("");
}

/**
 * **Typed behind a word that changed** (the kit's `rebase::behind_word`): `typed`, at byte `at` of
 * `before`, is strictly inside what `t` replaced. The offset into `t.insert` where it goes, or
 * `null` (it stays refused): it starts a word of its own (a blank, a stop or a comma first), `at`
 * ends a word of what `t` took, that word has a clear place in `t`'s new text (behind its last
 * word when it was the last taken, else behind the word in the same place when `t` has as many),
 * and it would be joined to nothing after it.
 */
export function behindWord(before: string, t: Hunk, at: number, typed: string): number | null {
  const tc = Array.from(typed);
  if (tc.length === 0) return null;
  if (!(isSpace(tc[0]) || isPunctuation(tc[0])) || t.start >= at || at >= t.end) return null;
  const from = byteToIndex(before, t.start);
  const to = byteToIndex(before, t.end);
  if (from < 0 || to < 0) return null;
  const took = wordEnds(before.slice(from, to));
  const k = took.findIndex((e) => t.start + e === at);
  if (k < 0) return null;
  const put = wordEnds(t.insert);
  let off: number;
  if (k + 1 === took.length) {
    if (put.length === 0) return null;
    off = put[put.length - 1];
  } else if (put.length === took.length) off = put[k];
  else return null;
  const last = tc[tc.length - 1];
  const rest = t.insert.slice(byteToIndex(t.insert, off));
  const next = rest.length > 0 ? Array.from(rest)[0] : Array.from(before.slice(to))[0];
  const apart = (n: string) => isSpace(n) || isPunctuation(n) || startsWord(last, n);
  return next === undefined || apart(next) ? off : null;
}
