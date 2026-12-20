// The holds index's fold, against the kit's own (`holds_ts_rust_converge`, the agents-working
// contract r1, 6.3): test/golden/holds-stream.json is one stream of events from a real manager
// (crates/base/src/session/holds_ts_rust_converge_tests.rs writes it) and the table the kit's
// snapshot held after it. `applyHolds` over the stream must reach that table exactly; and with
// its planted fault (`holds-ts-ended-drops-one`: an end leaves one row behind) it must not.

import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { applyHolds, emptyHolds, hiddenCount, holdsListed, holdsRows, type HoldRow, type HoldsEvent, type HoldsTable } from "../src/holds";

interface Golden {
  events: HoldsEvent[];
  table: { seq: number; rows: HoldRow[] };
}

const golden: Golden = JSON.parse(readFileSync(new URL("./golden/holds-stream.json", import.meta.url), "utf8"));

const fold = (events: HoldsEvent[], apply: (t: HoldsTable, e: HoldsEvent) => HoldsTable = applyHolds) => events.reduce(apply, emptyHolds());

/** The planted fault: an `ended` event leaves its last listed row behind. */
function endedDropsOne(t: HoldsTable, e: HoldsEvent): HoldsTable {
  if (e.kind !== "ended") return applyHolds(t, e);
  const last = e.ended[e.ended.length - 1];
  const kept = last && last.keys.length > 0 ? { ...last, keys: last.keys.slice(1) } : last;
  return applyHolds(t, { ...e, ended: last ? [...e.ended.slice(0, -1), kept] : e.ended });
}

describe("the holds index's fold", () => {
  it("reaches the kit's table from the kit's stream (holds_ts_rust_converge)", () => {
    // the stream is the kit's: every kind of event is in it
    const kinds = new Set(golden.events.map((e) => e.kind));
    for (const k of ["snapshot", "opened", "changed", "left", "ended", "moved", "closed"]) expect(kinds.has(k as HoldsEvent["kind"]), k).toBe(true);
    const t = fold(golden.events);
    expect(t.seq).toBe(golden.table.seq);
    expect(holdsRows(t)).toEqual(golden.table.rows);
    // numbers only go up
    let last = -1;
    for (const e of golden.events) {
      expect(e.seq, e.kind).toBeGreaterThanOrEqual(e.kind === "snapshot" ? last : last + 1);
      last = e.seq;
    }
  });

  it("plant holds-ts-ended-drops-one: an end that leaves a row behind is caught", () => {
    const t = fold(golden.events, endedDropsOne);
    expect(holdsRows(t), "plant missed").not.toEqual(golden.table.rows);
  });

  it("never changes the table it is given", () => {
    const before = fold(golden.events.slice(0, 3));
    const copy = holdsRows(before);
    for (const e of golden.events.slice(3)) applyHolds(before, e);
    expect(holdsRows(before)).toEqual(copy);
  });

  it("counts the hidden rows: held or working, and not shown", () => {
    const row = (pid: string, held: boolean, mode: HoldRow["mode"]): HoldRow => ({
      key: { space: "ws", path: `${pid}.md` },
      pack: "markdown",
      tier: "text",
      pid,
      name: pid,
      colour: "#7c3aed",
      kind: "agent",
      part_of: null,
      on_behalf_of: null,
      held,
      watcher: false,
      connections: 1,
      mode,
      claims: 0,
      since_ms: 1,
      last_active_ms: 1,
      last_edit_ms: null,
      doing: null,
    });
    const t = applyHolds(emptyHolds(), {
      kind: "snapshot",
      seq: 4,
      rows: [row("a", true, "viewing"), row("b", false, "editing"), row("c", false, "claiming"), row("d", false, "viewing")],
    });
    expect([...t.rows.values()].filter(holdsListed).map((r) => r.pid)).toEqual(["a", "b", "c"]);
    expect(hiddenCount(t)).toBe(3);
    expect(hiddenCount(t, (r) => r.pid === "a")).toBe(2);
  });
});
