// A change that names nobody (client 0: the kit can't say which connection made it, WIRE.md,
// `welcome.client`) may be the client's own lost one. `presence` says `unknown` for it, not
// `absent`, so a host asks the person to compare instead of offering a plain Re-apply, which would
// double the text. Nothing else about it changes: it is never taken as landed, and the client's own
// edit is still `present`. Plant caught by name: `NobodyIsAnother` (`withNobodyAsAnother`).

import { describe, expect, it } from "vitest";
import { LiveText, type Landed, type Rejection } from "../src/live";
import type { ChangeEvent, ChangeKind, ClientFrame, ServerFrame } from "../src/wire";
import { withNobodyAsAnother } from "./plants";

const NOBODY = 0;
const OWN = 7;
const OTHER = 8;

/** A tab (client 7, at version 1) whose edit "s" at 2 had no answer when its socket went; it is back
 * as client 9, and `since` lists `made`: one change a version from 2 on, by whom, of what kind, and
 * whether it is that very edit (`same`) or an "x" at the start. */
type Made = [client: number, kind: ChangeKind | undefined, same?: "same"];
function back(made: Made[], prevEnded?: number, kept = false) {
  const sent: ClientFrame[] = [];
  let deliver: (f: ServerFrame) => void = () => {};
  const t = { send: (f: ClientFrame) => void sent.push(f), onFrame: (cb: (f: ServerFrame) => void) => ((deliver = cb), () => {}) };
  const lease = prevEnded === undefined ? {} : { lease: "11" };
  const l = new LiveText({ text: "ab", version: 1 }, t, { client: OWN, ...lease });
  const rejected: Rejection[] = [];
  const landed: Landed[] = [];
  l.onRejected((r) => rejected.push(r));
  l.onLanded((x) => landed.push(x));
  l.applyLocal([{ start: 2, end: 2, insert: "s" }], { group: "g1" });
  l.disconnected();
  l.reconnected({ client: 9, ...(prevEnded === undefined ? {} : { lease: "21", kept, prevEnded }) });
  const since = sent.filter((f): f is Extract<ClientFrame, { type: "since" }> => f.type === "since").pop()!;
  let start = 2; // where the edit is by then
  const events = made.map(([client, kind, same], i): ChangeEvent => ({
    version: 2 + i,
    pid: "p1",
    client,
    via: "tab",
    kind,
    root: "source",
    hunks: [same ? { start, end: start, insert: "s" } : (start++, { start: 0, end: 0, insert: "x" })],
    at_ms: 0,
  }));
  deliver({ type: "events", op: since.op, events });
  const id = rejected[0]?.id;
  const send = (e: Pick<ChangeEvent, "version" | "client" | "kind" | "hunks">) =>
    deliver({ type: "change", event: { pid: "p1", via: "tab", root: "source", at_ms: 0, ...e } });
  return { l, send, rejected, landed, presence: id === undefined ? null : l.presence(id) };
}

describe("a change that names nobody (client 0)", () => {
  it("presence can't tell (nobody_unknown); with every change named, it isn't there (the control)", () => {
    const r = back([[OTHER, "edit"], [NOBODY, "edit", "same"]]);
    expect(r.presence, "row: it may be this change").toBe("unknown");
    expect(back([[OTHER, "edit"], [OTHER, "edit", "same"]]).presence, "control: somebody else's").toBe("absent");
    expect(back([]).presence, "control: nothing since").toBe("absent");
    // nothing else changes: reported, never taken as landed, and it stays
    expect([r.rejected.length, r.l.rejected.length, r.landed.length, r.l.pending]).toEqual([1, 1, 0, 0]);
    expect([r.rejected[0].text, r.l.text]).toEqual(["s", "xabs"]);
    expect(r.l.marks()[0].presence, "row: its mark").toBe("unknown");
    expect(back([[NOBODY, undefined, "same"]]).presence, "row: of no kind").toBe("unknown");
    // its writer kept: the same, and none of that writer's later edits is read as it
    const kept = back([[NOBODY, "edit", "same"]], 2, true);
    kept.send({ version: 3, client: OWN, kind: "edit", hunks: [{ start: 0, end: 0, insert: "s" }] });
    expect([kept.presence, kept.l.presence(kept.rejected[0].id)], "row: its writer kept").toEqual(["unknown", "unknown"]);
    expect(kept.landed, "row: its writer kept").toHaveLength(0);
  });

  it("the client's own edit is still there, whoever else is unnamed (nobody_present)", () => {
    const own = back([[NOBODY, "edit"], [OWN, "edit", "same"]]);
    expect([own.rejected.length, own.l.pending], "row: listed: acknowledged").toEqual([0, 0]);
    // it lands after the reply: recognised, and gone from the rejections
    const r = back([[NOBODY, "edit", "same"]]);
    r.send({ version: 3, client: OWN, kind: "edit", hunks: [{ start: 0, end: 0, insert: "s" }] });
    expect([r.landed.length, r.l.rejected.length], "row: landed late").toEqual([1, 0]);
  });

  it("only an edit it could be counts (nobody_not_it)", () => {
    expect(back([[NOBODY, "edit"]]).presence, "row: other words").toBe("absent");
    expect(back([[NOBODY, "undo", "same"], [NOBODY, "external"]]).presence, "row: not an edit").toBe("absent");
    expect(back([[OTHER, "edit"], [NOBODY, "edit", "same"]], 2).presence, "row: after its lease ended").toBe("absent");
    expect(back([[NOBODY, "edit", "same"], [OTHER, "edit"]], 2).presence, "row: before").toBe("unknown");
  });

  it("one that comes after the reply (a later `since`) may be it too (nobody_later)", () => {
    const r = back([[OTHER, "edit"]]);
    expect(r.presence, "control").toBe("absent");
    r.send({ version: 3, client: NOBODY, kind: "edit", hunks: [{ start: 0, end: 0, insert: "s" }] });
    expect(r.l.presence(r.rejected[0].id), "row: it may have landed since").toBe("unknown");
  });

  it("plant caught: nobody read as somebody else says the edit isn't there (nobody_unknown)", () => {
    const run = () => back([[NOBODY, "edit", "same"]]).presence;
    expect(withNobodyAsAnother(run)).toBe("absent");
    expect(run()).toBe("unknown");
  });
});
