// The doing line and the `ended` leave on the wire (kit v0.29.1; WIRE.md, "The roster"):
// test/golden/roster_events_doing.json is a person's roster stream while an agent sets, replaces
// and clears its doing line on two connections and is then ended everywhere, as the kit encodes
// it (crates/base/src/session/doing_wire_tests.rs), and a late subscriber's members. The
// presence channel folds each connection's line, agrees with the late snapshot, and reads
// `ended` as a leave.

import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { DOING_FEATURE, PresenceChannel } from "../src/presence";
import type { ClientFrame, RosterEvent, ServerFrame, Transport, Welcome } from "../src/wire";

interface Member {
  handle: string;
  name: string;
  doing?: string;
  devices: { client: number; doing?: string }[];
}

const golden: { events: RosterEvent[]; members: Member[] } = JSON.parse(readFileSync(new URL("./golden/roster_events_doing.json", import.meta.url), "utf8"));

function fold(events: RosterEvent[]): PresenceChannel {
  const ls = new Set<(f: ServerFrame) => void>();
  const t: Transport = {
    send: (_f: ClientFrame) => {},
    onFrame: (cb) => {
      ls.add(cb);
      return () => ls.delete(cb);
    },
  };
  const welcome: Welcome = { root: "source", version: 1, client: 9, self: "ada", rights: "edit", features: ["presence", DOING_FEATURE] };
  const c = new PresenceChannel(t, welcome, { schedule: (deliver: () => void) => deliver() });
  for (const event of events) [...ls].forEach((l) => l({ type: "roster_event", event }));
  return c;
}

describe("the doing line on the wire", () => {
  it("every event parses as the client's types", () => {
    const kinds = golden.events.map((e) => e.kind);
    expect(kinds).toContain("doing");
    for (const e of golden.events) {
      if (e.kind === "doing") {
        expect(e.doing === null || (typeof e.doing === "string" && [...e.doing].length <= 120)).toBe(true);
        if (e.client !== undefined) expect(Number.isSafeInteger(e.client)).toBe(true);
      }
    }
  });

  it("folds per connection to what a late subscriber's snapshot says", () => {
    const at = golden.events.findIndex((e) => e.kind === "left");
    const c = fold(golden.events.slice(0, at));
    const quill = golden.members.find((m) => m.handle === "quill")!;
    for (const d of quill.devices) {
      const peer = c.peers().find((p) => p.handle === "quill" && p.client === d.client);
      expect(peer?.doing ?? null, `connection ${d.client}`).toBe(d.doing ?? null);
    }
    expect(quill.doing).toBe("checking the links");
  });

  it("reads `ended` as a leave", () => {
    const left = golden.events.filter((e): e is Extract<RosterEvent, { kind: "left" }> => e.kind === "left");
    expect(left.map((e) => [e.who, e.reason])).toEqual([["quill", "ended"]]);
    const c = fold(golden.events);
    expect(c.peers().some((p) => p.handle === "quill")).toBe(false);
  });
});
