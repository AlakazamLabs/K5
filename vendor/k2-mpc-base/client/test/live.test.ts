import { describe, expect, it, vi } from "vitest";
import type { Hunk } from "../src/hunk";
import { LiveText, type Rejection } from "../src/live";
import type { ChangeEvent, ClientFrame, ServerFrame, Transport } from "../src/wire";

/** A transport the test drives by hand. */
function wire() {
  const sent: ClientFrame[] = [];
  const ls = new Set<(f: ServerFrame) => void>();
  const t: Transport = {
    send: (f) => sent.push(f),
    onFrame: (cb) => {
      ls.add(cb);
      return () => ls.delete(cb);
    },
  };
  const deliver = (f: ServerFrame) => ls.forEach((l) => l(f));
  return { t, sent, deliver };
}

const h = (start: number, end: number, insert = ""): Hunk => ({ start, end, insert });
const ev = (version: number, hunks: Hunk[], pid = "p2", root = "source"): ChangeEvent => ({
  version,
  pid,
  client: 2,
  via: "tab",
  root,
  hunks,
  at_ms: 0,
});

describe("LiveText", () => {
  it("keeps one change in flight and composes the rest per group (rule 0)", () => {
    const w = wire();
    const l = new LiveText({ text: "abc", version: 5 }, w.t);
    l.applyLocal([h(3, 3, "d")], { group: "g" });
    l.applyLocal([h(4, 4, "e")], { group: "g" });
    l.applyLocal([h(5, 5, "f")], { group: "g" });
    expect(l.text).toBe("abcdef");
    expect(w.sent).toEqual([{ type: "edit", op: 1, root: "source", base: 5, hunks: [h(3, 3, "d")], group: "g" }]);
    expect(l.pending).toBe(2); // one in flight, one queued entry ("ef")
    w.deliver({ type: "ack", op: 1, version: 6, hunks: [h(3, 3, "d")] });
    expect(w.sent[1]).toEqual({ type: "edit", op: 2, root: "source", base: 6, hunks: [h(4, 4, "ef")], group: "g" });
    w.deliver({ type: "ack", op: 2, version: 7, hunks: [h(4, 4, "ef")] });
    expect(l.pending).toBe(0);
    expect(l.version).toBe(7);
  });

  it("rebases incoming changes through its pending one, server first at a tie", () => {
    const w = wire();
    const l = new LiveText({ text: "ab", version: 1 }, w.t);
    const changes: Hunk[][] = [];
    l.onChange((e) => !e.local && changes.push(e.hunks));
    l.applyLocal([h(1, 1, "X")]);
    w.deliver({ type: "change", event: ev(2, [h(1, 1, "Y")]) });
    expect(l.text).toBe("aYXb"); // theirs, applied first by the server, stays left
    expect(changes).toEqual([[h(1, 1, "Y")]]);
    w.deliver({ type: "ack", op: 1, version: 3, hunks: [h(2, 2, "X")] });
    expect(l.text).toBe("aYXb");
    expect(l.version).toBe(3);
  });

  it("keeps refused text (MPC-E111): out of the doc, handed to onRejected; Re-apply refuses it (the server's rule: a conflict)", () => {
    const w = wire();
    const l = new LiveText({ text: "abcdef", version: 1 }, w.t);
    const rej: Rejection[] = [];
    l.onRejected((r) => rej.push(r));
    l.applyLocal([h(1, 4, "XYZ")]); // a replacement...
    w.deliver({ type: "change", event: ev(2, [h(2, 5, "")]) }); // ...meeting a deletion since
    // the client sees the conflict coming: its change leaves the text now
    expect(l.text).toBe("abf");
    expect(rej).toEqual([]);
    w.deliver({
      type: "refused",
      op: 1,
      error: { id: "MPC-E111", message: "write conflict", details: { conflicts: [] } },
    });
    expect(rej).toHaveLength(1);
    expect(rej[0]).toMatchObject({ text: "XYZ", base: 1, hunks: [h(1, 4, "XYZ")], region: { start: 1, end: 2 } });
    expect(rej[0].error?.id).toBe("MPC-E111");
    // its replacement met a deletion since: the server's rule refuses it again; kept
    expect(l.placeRejection(rej[0].id)).toEqual({ refused: "conflict" });
    expect(l.reapply(rej[0].id)).toBeNull();
    expect(l.text).toBe("abf");
    expect(l.rejected.map((r) => r.id)).toEqual([rej[0].id]);
  });

  it("re-applies a refused insertion where the server would, at the new base; one inside a deletion since is refused", () => {
    const w = wire();
    const l = new LiveText({ text: "abcdef", version: 1 }, w.t);
    const rej: Rejection[] = [];
    l.onRejected((r) => rej.push(r));
    l.applyLocal([h(3, 3, "XYZ")]);
    w.deliver({ type: "change", event: ev(2, [h(0, 1, "")]) }); // elsewhere
    w.deliver({ type: "refused", op: 1, error: { id: "MPC-E901", message: "rate" } });
    expect(rej).toHaveLength(1);
    expect(l.text).toBe("bcdef");
    expect(l.placeRejection(rej[0].id)).toEqual({ hunks: [h(2, 2, "XYZ")] });
    l.reapply(rej[0].id);
    expect(l.text).toBe("bcXYZdef");
    expect(w.sent[w.sent.length - 1]).toMatchObject({ type: "edit", base: 2, hunks: [h(2, 2, "XYZ")] });
    // an insertion strictly inside a range deleted since (MPC-E111): its place snapped
    l.applyLocal([h(5, 5, "Q")], { group: "q" });
    w.deliver({ type: "ack", op: 2, version: 3, hunks: [h(2, 2, "XYZ")] });
    w.deliver({ type: "change", event: ev(4, [h(4, 7, "")]) });
    w.deliver({ type: "refused", op: 3, error: { id: "MPC-E111", message: "write conflict", details: { conflicts: [] } } });
    const q = rej.find((r) => r.text === "Q")!;
    expect(l.placeRejection(q.id)).toEqual({ refused: "conflict" });
    expect(l.reapply(q.id)).toBeNull();
  });

  it("an unforeseen refusal (rate limit) rolls back and keeps later typing", () => {
    const w = wire();
    const l = new LiveText({ text: "ab", version: 1 }, w.t);
    const rej: Rejection[] = [];
    l.onRejected((r) => rej.push(r));
    l.applyLocal([h(2, 2, "c")]);
    l.applyLocal([h(0, 0, "Z")], { group: "other" });
    w.deliver({ type: "refused", op: 1, error: { id: "MPC-E901", message: "rate" } });
    expect(l.text).toBe("Zab");
    expect(rej.map((r) => r.text)).toEqual(["c"]);
    expect(w.sent[1]).toMatchObject({ type: "edit", base: 1, hunks: [h(0, 0, "Z")] });
  });

  describe("a deletion whose text a save of the file wrote back (MPC-E111, deleted_text_back)", () => {
    // the person deletes "of " and types "s" after "plan"; another program saves both ends changed
    const was = "Monday of Friday plan\n";
    const save = ev(2, [h(0, 17, "Tuesday of Sunday ")], "kit:external");
    const refused: ServerFrame = {
      type: "refused",
      op: 1,
      error: { id: "MPC-E111", message: "written back", details: { conflicts: [{ why: "deleted_text_back" }] } },
    };
    const start = () => {
      const w = wire();
      const l = new LiveText({ text: was, version: 1 }, w.t);
      const rej: Rejection[] = [];
      l.onRejected((r) => rej.push(r));
      l.applyLocal([h(7, 10)]);
      l.applyLocal([h(18, 18, "s")], { group: "later" });
      expect(l.text).toBe("Monday Friday plans\n");
      return { w, l, rej };
    };

    it("the save first: the word is on the screen again with it, what was typed after stays", () => {
      const { w, l, rej } = start();
      w.deliver({ type: "change", event: save });
      expect(l.text).toBe("Tuesday of Sunday plans\n");
      w.deliver(refused);
      expect(l.text).toBe("Tuesday of Sunday plans\n");
      expect(rej.map((r) => [r.hunks, r.error?.id])).toEqual([[[h(7, 10)], "MPC-E111"]]);
      expect(w.sent[1]).toMatchObject({ type: "edit", base: 2, hunks: [h(22, 22, "s")] });
      w.deliver({ type: "ack", op: 2, version: 3, hunks: [h(22, 22, "s")] });
      expect([l.text, l.pending]).toEqual(["Tuesday of Sunday plans\n", 0]);
    });

    it("the refusal first: the word comes back by itself, then the save lands on it", () => {
      const { w, l, rej } = start();
      w.deliver(refused);
      expect(l.text).toBe("Monday of Friday plans\n");
      expect(rej.length).toBe(1);
      w.deliver({ type: "change", event: save });
      expect(l.text).toBe("Tuesday of Sunday plans\n");
      w.deliver({ type: "ack", op: 2, version: 3, hunks: [h(22, 22, "s")] });
      expect([l.text, l.pending]).toEqual(["Tuesday of Sunday plans\n", 0]);
    });

    it("text typed in the deletion's own place is handed back, never lost", () => {
      const w = wire();
      const l = new LiveText({ text: was, version: 1 }, w.t);
      const rej: Rejection[] = [];
      l.onRejected((r) => rej.push(r));
      l.applyLocal([h(7, 10)]);
      l.applyLocal([h(7, 7, "late ")], { group: "later" });
      w.deliver({ type: "change", event: save });
      w.deliver(refused);
      expect(l.text).toBe("Tuesday of Sunday plan\n");
      expect(rej.map((r) => r.text)).toEqual(["late ", ""]);
    });

    it("Re-apply refuses it: nothing is done while the word stands there", () => {
      const { w, l, rej } = start();
      w.deliver({ type: "change", event: save });
      w.deliver(refused);
      expect(l.placeRejection(rej[0].id)).toEqual({ refused: "conflict" });
      expect(l.reapply(rej[0].id)).toBeNull();
      expect(l.rejected.length).toBe(1);
      expect(l.text).toContain("of ");
    });
  });

  it("a deletion whose rest would join two words (deletion_joins_words): the words stay, Re-apply refuses it", () => {
    // the person deletes " two"; a save made it "TWO", so only the blank before it is left to delete
    const w = wire();
    const l = new LiveText({ text: "one two three\n", version: 1 }, w.t);
    const rej: Rejection[] = [];
    l.onRejected((r) => rej.push(r));
    l.applyLocal([h(3, 7)]);
    l.applyLocal([h(9, 9, "!")], { group: "later" });
    w.deliver({ type: "change", event: ev(2, [h(4, 8, "TWO ")], "kit:external") });
    w.deliver({
      type: "refused",
      op: 1,
      error: { id: "MPC-E111", message: "joins", details: { conflicts: [{ why: "deletion_joins_words" }] } },
    });
    expect(l.text).toBe("one TWO three!\n");
    expect(rej.map((r) => [r.hunks, r.error?.id])).toEqual([[[h(3, 7)], "MPC-E111"]]);
    expect(l.placeRejection(rej[0].id)).toEqual({ refused: "conflict" });
    expect(l.reapply(rej[0].id)).toBeNull();
    expect(l.text).toBe("one TWO three!\n");
  });


  describe("typed behind a word that changed (welcome.features: behind_words)", () => {
    const run = (features: string[] | undefined, typed: string) => {
      const w = wire();
      const l = new LiveText({ text: "one two three\n", version: 1 }, w.t, features ? { features } : {});
      const rej: Rejection[] = [];
      const reloads: string[] = [];
      l.onRejected((r) => rej.push(r));
      l.onReload((r) => reloads.push(r.reason));
      l.applyLocal([h(7, 7, typed)]);
      w.deliver({ type: "change", event: ev(2, [h(4, 8, "TWO ")]) });
      return { w, l, rej, reloads };
    };

    it("a host that lists it: the edit asks, and goes behind the new word, here as on the server", () => {
      const { w, l, rej, reloads } = run(["behind_words"], " more");
      expect(w.sent[0]).toEqual({ type: "edit", op: 1, root: "source", base: 1, hunks: [h(7, 7, " more")], behind_words: true });
      expect(l.text).toBe("one TWO more three\n");
      w.deliver({ type: "ack", op: 1, version: 3, hunks: [h(7, 7, " more")] });
      expect([l.text, l.version, l.pending, rej.length, reloads]).toEqual(["one TWO more three\n", 3, 0, 0, []]);
    });

    it("a letter first is refused all the same, as the server refuses it", () => {
      const { w, l, rej, reloads } = run(["behind_words"], "s");
      expect(l.text).toBe("one TWO three\n");
      w.deliver({ type: "refused", op: 1, error: { id: "MPC-E111", message: "conflict" } });
      expect([rej.map((r) => r.text), reloads]).toEqual([["s"], []]);
    });

    it("a host that doesn't list it (v0.28.2 and every one before): no field sent, refused as today, never a reload", () => {
      for (const features of [undefined, [], ["presence", "claims"]]) {
        const { w, l, rej, reloads } = run(features, " more");
        expect(w.sent[0]).toEqual({ type: "edit", op: 1, root: "source", base: 1, hunks: [h(7, 7, " more")] });
        expect(l.text).toBe("one TWO three\n");
        w.deliver({ type: "refused", op: 1, error: { id: "MPC-E111", message: "conflict" } });
        expect([rej.map((r) => r.text), reloads, l.text]).toEqual([[" more"], [], "one TWO three\n"]);
        // and Insert my text here puts it where the rule would have
        expect("at" in l.insertHere(rej[0].id)).toBe(true);
        expect(l.text).toBe("one TWO more three\n");
      }
    });

    it("a reconnect to a host that doesn't list it: the next edit asks no more", () => {
      const w = wire();
      const l = new LiveText({ text: "ab", version: 1 }, w.t, { features: ["behind_words"], client: 1 });
      l.applyLocal([h(2, 2, " c")]);
      expect(w.sent[0]).toMatchObject({ behind_words: true });
      w.deliver({ type: "ack", op: 1, version: 2, hunks: [h(2, 2, " c")] });
      l.reconnected({ client: 2, features: [] });
      w.deliver({ type: "events", op: (w.sent.find((f) => f.type === "since") as { op: number }).op, events: [] });
      l.applyLocal([h(4, 4, " d")]);
      const edit = w.sent.filter((f) => f.type === "edit").pop()!;
      expect(edit).not.toHaveProperty("behind_words");
    });
  });
  describe("Insert my text here goes right behind the word that changed (MPC-E111 on typed text)", () => {
    // typed at `at` in `text`; others' `theirs` lands first, the server refuses; then the place
    const placed = (text: string, typed: Array<[number, string]>, theirs: Hunk[]) => {
      const w = wire();
      const l = new LiveText({ text, version: 1 }, w.t);
      typed.forEach(([at, t], k) => l.applyLocal([h(at, at, t)], { group: `g${k}` }));
      w.deliver({ type: "change", event: ev(2, theirs) });
      w.deliver({ type: "refused", op: 1, error: { id: "MPC-E111", message: "conflict" } });
      return { w, l };
    };
    const inserted = (l: LiveText, ids = l.rejected.map((r) => r.id)) => {
      for (const id of ids) {
        const p = l.insertHerePreview(id);
        const r = l.insertHere(id);
        if (!("at" in p) || !("at" in r)) throw new Error(JSON.stringify([p, r]));
        expect(r.at).toBe(p.at);
      }
      return l.text;
    };
    const two = [h(4, 8, "TWO ")];

    for (const [name, text, typed, theirs, want] of [
      ["a blank and a word at its end", "one two three\n", [[7, " more"]], two, "one TWO more three\n"],
      ["a letter at its end", "one two three\n", [[7, "s"]], two, "one TWOs three\n"],
      ["a full stop at its end", "one two three\n", [[7, "."]], two, "one TWO. three\n"],
      ["inside it", "one two three\n", [[5, "x"]], two, "one TWOx three\n"],
      ["a replaced phrase", "one two three four\n", [[7, ","]], [h(4, 14, "2 and 3 ")], "one 2 and 3, four\n"],
      ["Japanese, inside a replaced piece", "月曜に会議\n", [[3, "の"]], [h(0, 6, "火曜")], "火曜のに会議\n"],
      ["the last word of a line", "one two\nthree\n", [[5, "x"]], [h(4, 7, "TWO")], "one TWOx\nthree\n"],
      ["the last word of the document", "one two", [[5, "x"]], [h(4, 7, "TWO")], "one TWOx"],
      ["the last word, its line break replaced too", "one two\n", [[7, "!"]], [h(4, 8, "TWO\n")], "one TWO!\n"],
      ["a word somebody took out", "one two three\n", [[5, "x"]], [h(4, 8)], "one xthree\n"],
    ] as Array<[string, string, Array<[number, string]>, Hunk[], string]>) {
      it(name, () => {
        const { l } = placed(text, typed, theirs);
        expect(l.rejected.map((r) => r.text)).toEqual(typed.map((t) => t[1]));
        expect(inserted(l)).toBe(want);
      });
    }

    it("two of them at one place keep the order they were typed in, whichever goes first", () => {
      for (const turn of [0, 1]) {
        const { l } = placed("one two three\n", [[7, " more"], [12, " and"]], two);
        expect(l.text).toBe("one TWO three\n");
        // (the one in flight is listed once its refusal is in: by id, the order they were typed in)
        const ids = l.rejected.map((r) => r.id).sort((a, b) => a - b);
        expect(ids.map((id) => l.rejected.find((r) => r.id === id)!.text)).toEqual([" more", " and"]);
        expect(inserted(l, turn ? ids.reverse() : ids)).toBe("one TWO more and three\n");
      }
    });

    it("the place moves with what is typed and changed meanwhile", () => {
      const { w, l } = placed("one two three\n", [[7, " more"]], two);
      l.applyLocal([h(0, 0, "So ")]);
      l.applyLocal([h(l.text.length - 1, l.text.length - 1, "!")], { group: "end" });
      w.deliver({ type: "change", event: ev(3, [h(4, 8, "deux ")]) });
      expect(l.text).toBe("So one deux three!\n");
      expect(inserted(l)).toBe("So one deux more three!\n");
    });

    it("text typed over a word goes where that word began, and takes nothing out", () => {
      const w = wire();
      const l = new LiveText({ text: "one two three\n", version: 1 }, w.t);
      l.applyLocal([h(4, 7, "2")]);
      w.deliver({ type: "change", event: ev(2, two) });
      w.deliver({ type: "refused", op: 1, error: { id: "MPC-E111", message: "conflict" } });
      expect(inserted(l)).toBe("one 2TWO three\n");
    });
  });

  it("MPC-E112: everything pending goes to onRejected and the host reloads", () => {
    const w = wire();
    const l = new LiveText({ text: "ab", version: 1 }, w.t);
    const rej: Rejection[] = [];
    const reloads: string[] = [];
    l.onRejected((r) => rej.push(r));
    l.onReload((e) => reloads.push(e.error?.id ?? e.reason));
    l.applyLocal([h(2, 2, "c")]);
    l.applyLocal([h(3, 3, "d")], { group: "x" });
    w.deliver({ type: "refused", op: 1, error: { id: "MPC-E112", message: "base expired" } });
    expect(reloads).toEqual(["MPC-E112"]);
    expect(rej.map((r) => r.text)).toEqual(["c", "d"]);
    expect(l.text).toBe("ab");
    l.reset({ text: "abQ", version: 9 });
    expect(l.text).toBe("abQ");
    expect(l.version).toBe(9);
  });

  it("fills a gap with `since`, and ignores other roots' text but not their versions", () => {
    const w = wire();
    const l = new LiveText({ text: "ab", version: 1 }, w.t);
    w.deliver({ type: "change", event: ev(2, [h(0, 0, "x")], "p2", "meta") });
    expect(l.version).toBe(2);
    expect(l.text).toBe("ab");
    w.deliver({ type: "change", event: ev(4, [h(0, 0, "z")]) });
    expect(w.sent).toEqual([{ type: "since", op: 1, version: 2 }]);
    w.deliver({ type: "events", op: 1, events: [ev(3, [h(2, 2, "y")]), ev(4, [h(0, 0, "z")])] });
    expect(l.text).toBe("zaby");
    expect(l.version).toBe(4);
  });

  it("maps remote carets to the current text, and sends its own when nothing is pending", () => {
    const w = wire();
    const l = new LiveText({ text: "hello", version: 1 }, w.t);
    l.applyLocal([h(0, 0, ">")]);
    l.setCursor(1, 1);
    expect(w.sent.filter((f) => f.type === "cursor")).toEqual([]);
    w.deliver({
      type: "roster",
      entries: [
        { handle: "p2", name: "Ada", colour: "#f00", kind: "person", role: "editor", away: false, cursor: { root: "source", anchor: 5, head: 5, version: 1 } },
        { handle: "p1", name: "Me", colour: "#00f", kind: "person", role: "editor", away: false, self: true },
      ],
    });
    expect(l.carets()).toEqual([{ handle: "p2", name: "Ada", colour: "#f00", anchor: 6, head: 6, isSelf: false, sameUser: false }]);
    w.deliver({ type: "ack", op: 1, version: 2, hunks: [h(0, 0, ">")] });
    expect(w.sent.filter((f) => f.type === "cursor")).toEqual([
      { type: "cursor", root: "source", version: 2, anchor: 1, head: 1 },
    ]);
    expect(l.carets()[0].anchor).toBe(6);
  });

  it("undo and redo are requests; the result arrives as a change", () => {
    const w = wire();
    const l = new LiveText({ text: "ab", version: 1 }, w.t);
    const errors: string[] = [];
    l.onError((e) => errors.push(e.id));
    l.undo();
    expect(w.sent).toEqual([{ type: "undo", op: 1 }]);
    w.deliver({ type: "change", event: ev(2, [h(0, 1)], "p1") });
    expect(l.text).toBe("b");
    l.redo();
    w.deliver({ type: "refused", op: 2, error: { id: "MPC-E203", message: "nothing to redo" } });
    expect(errors).toEqual(["MPC-E203"]);
  });

  it("an undo goes after edits typed before it, and before edits typed after (undo_order_undo)", () => {
    const w = wire();
    const l = new LiveText({ text: "ab", version: 1 }, w.t, { client: 1 });
    l.applyLocal([h(2, 2, "c")], { group: "g1" });
    l.applyLocal([h(3, 3, "d")], { group: "g2" });
    const u = l.undo();
    expect(w.sent.map((f) => f.type)).toEqual(["edit"]);
    w.deliver({ type: "ack", op: 1, version: 2, hunks: [h(2, 2, "c")] });
    l.applyLocal([h(4, 4, "e")], { group: "g2" });
    expect(w.sent.map((f) => f.type)).toEqual(["edit", "edit", "undo"]);
    expect(w.sent[2]).toEqual({ type: "undo", op: u });
  });

  it("a redo goes after edits typed before it, and before edits typed after (undo_order_redo)", () => {
    const w = wire();
    const l = new LiveText({ text: "ab", version: 1 }, w.t, { client: 1 });
    l.applyLocal([h(2, 2, "c")], { group: "g1" });
    l.applyLocal([h(3, 3, "d")], { group: "g2" });
    const u = l.redo();
    expect(w.sent.map((f) => f.type)).toEqual(["edit"]);
    w.deliver({ type: "ack", op: 1, version: 2, hunks: [h(2, 2, "c")] });
    l.applyLocal([h(4, 4, "e")], { group: "g2" });
    expect(w.sent.map((f) => f.type)).toEqual(["edit", "edit", "redo"]);
    expect(w.sent[2]).toEqual({ type: "redo", op: u });
  });

  it("typing after a held undo never composes into the edit before it (undo_order_seal)", () => {
    const w = wire();
    const l = new LiveText({ text: "ab", version: 1 }, w.t, { client: 1 });
    l.applyLocal([h(2, 2, "c")], { group: "g1" });
    l.applyLocal([h(3, 3, "d")], { group: "g2" });
    const u = l.undo();
    l.applyLocal([h(4, 4, "e")], { group: "g2" }); // the same group as "d", but after the undo
    w.deliver({ type: "ack", op: 1, version: 2, hunks: [h(2, 2, "c")] });
    expect(w.sent.slice(1)).toEqual([
      { type: "edit", op: 3, root: "source", base: 2, hunks: [h(3, 3, "d")], group: "g2" },
      { type: "undo", op: u },
    ]);
  });

  it("a held undo or redo is no pending change (undo_order_pending)", () => {
    const w = wire();
    const l = new LiveText({ text: "ab", version: 1 }, w.t, { client: 1 });
    l.applyLocal([h(2, 2, "c")], { group: "g1" });
    l.applyLocal([h(3, 3, "d")], { group: "g2" });
    l.undo();
    l.redo();
    expect(l.pending).toBe(2); // "c" in flight, "d" queued
    w.deliver({ type: "ack", op: 1, version: 2, hunks: [h(2, 2, "c")] });
    expect(w.sent.map((f) => f.type)).toEqual(["edit", "edit", "undo", "redo"]);
    expect(l.pending).toBe(1);
  });

  it("refuses invalid local hunks", () => {
    const l = new LiveText({ text: "é", version: 1 }, wire().t);
    expect(() => l.applyLocal([h(1, 1, "x")])).toThrow(/invalid/);
  });

  it("an ack past a gap waits for `since`, then settles (the host's order slipped)", () => {
    const w = wire();
    const l = new LiveText({ text: "ab", version: 2 }, w.t, { client: 1 });
    l.applyLocal([h(2, 2, "!")]);
    // the ack for version 4 arrives before the change at 3
    w.deliver({ type: "ack", op: 1, version: 4, hunks: [h(3, 3, "!")] });
    expect(l.version).toBe(2);
    expect(w.sent[1]).toEqual({ type: "since", op: 2, version: 2 });
    w.deliver({ type: "change", event: ev(3, [h(0, 0, ">")]) }); // dropped: the since covers it
    w.deliver({
      type: "events",
      op: 2,
      events: [ev(3, [h(0, 0, ">")]), { ...ev(4, [h(3, 3, "!")], "p1"), client: 1 }],
    });
    expect(l.text).toBe(">ab!");
    expect(l.version).toBe(4);
    expect(l.pending).toBe(0);
  });

  it("a lost reply: `since` settles the change in flight (applied, or handed to onRejected)", () => {
    const w = wire();
    const l = new LiveText({ text: "ab", version: 1 }, w.t, { client: 1 });
    const acks: number[][] = [];
    const rej: string[] = [];
    l.onAck((a) => acks.push(a.ops));
    l.onRejected((r) => rej.push(r.text));
    const first = l.applyLocal([h(2, 2, "c")]);
    l.resync(); // the reply to the edit was lost
    w.deliver({ type: "events", op: 2, events: [{ ...ev(2, [h(2, 2, "c")], "p1"), client: 1 }] });
    expect(acks).toEqual([[first]]);
    l.applyLocal([h(3, 3, "d")]);
    l.resync();
    w.deliver({ type: "events", op: 4, events: [] }); // not applied: its refusal was lost
    expect(rej).toEqual(["d"]);
    expect(l.text).toBe("abc");
    // a late reply for a settled edit is ignored
    const errors: string[] = [];
    l.onError((e) => errors.push(e.id));
    w.deliver({ type: "refused", op: 3, error: { id: "MPC-E111", message: "late" } });
    expect(errors).toEqual([]);
  });

  it("folds the kit's roster events, stamping a caret without a version", () => {
    const w = wire();
    const l = new LiveText({ text: "hello", version: 3 }, w.t, { self: "p1" });
    const rosters: number[] = [];
    l.onRoster((r) => rosters.push(r.length));
    w.deliver({
      type: "roster_event",
      event: {
        kind: "snapshot",
        version: 3,
        members: [{ handle: "p1", name: "Me", colour: "#00f", kind: "person", role: "editor", away: false }],
        watching: 0,
      },
    });
    w.deliver({ type: "roster_event", event: { kind: "joined", who: "p2", participant: { name: "Ada", colour: "#f00", kind: "person" } } });
    w.deliver({ type: "roster_event", event: { kind: "role", who: "p2", role: "editor" } });
    w.deliver({ type: "roster_event", event: { kind: "cursor", who: "p2", cursor: { root: "source", anchor: 5, head: 5 } } });
    expect(l.roster.find((r) => r.handle === "p2")?.cursor?.version).toBe(3);
    w.deliver({ type: "change", event: ev(4, [h(0, 0, ">>")]) });
    expect(l.carets()).toEqual([{ handle: "p2", name: "Ada", colour: "#f00", anchor: 7, head: 7, isSelf: false, sameUser: false }]);
    w.deliver({ type: "roster_event", event: { kind: "watching", count: 4 } });
    expect(l.watchers).toBe(4);
    w.deliver({ type: "roster_event", event: { kind: "left", who: "p2" } });
    expect(l.roster.map((r) => r.handle)).toEqual(["p1"]);
    expect(rosters).toEqual([1, 2, 2, 2, 2, 1]);
  });
});


// One change touching several text roots is one event per root, all at one version (WIRE.md,
// Units and ordering): the client applies each (root, version) once, whichever root comes first.
describe("one change, several roots: each (root, version) applied once", () => {
  const evc = (version: number, hunks: Hunk[], root = "source", client = 2): ChangeEvent => ({ ...ev(version, hunks, "p2", root), client });

  /**
   * The planted fault: the skip as it was before (any event at a version already seen is
   * dropped, whatever its root), so a root's event after another root's at that version is lost.
   */
  async function withOldSkip<T>(f: () => T | Promise<T>): Promise<T> {
    type P = { _version: number };
    const spy = vi.spyOn(LiveText.prototype as unknown as { placeOf(v: number, r: string): string }, "placeOf");
    spy.mockImplementation(function (this: P, v: number) {
      if (v <= this._version) return "seen";
      return v === this._version + 1 ? "next" : "gap";
    });
    try {
      return await f();
    } finally {
      spy.mockRestore();
    }
  }

  function otherRootFirstLive() {
    const w = wire();
    const l = new LiveText({ text: "ab", version: 1 }, w.t);
    w.deliver({ type: "change", event: evc(2, [h(0, 0, "m")], "meta") });
    w.deliver({ type: "change", event: evc(2, [h(0, 0, "x")]) });
    w.deliver({ type: "change", event: evc(3, [h(3, 3, "y")]) });
    return { w, l };
  }

  it("another root's event first, at the same version, live: this root's is applied", () => {
    const { w, l } = otherRootFirstLive();
    expect(l.text).toBe("xaby");
    expect(l.version).toBe(3);
    expect(w.sent.filter((f) => f.type === "since")).toEqual([]); // no gap seen
  });

  it("the same inside a since reply", () => {
    const w = wire();
    const l = new LiveText({ text: "ab", version: 1 }, w.t);
    w.deliver({ type: "change", event: evc(4, [h(0, 0, "z")]) }); // a gap: since
    expect(w.sent).toEqual([{ type: "since", op: 1, version: 1 }]);
    w.deliver({
      type: "events",
      op: 1,
      events: [evc(2, [h(0, 0, "m")], "meta"), evc(2, [h(0, 0, "x")]), evc(3, [h(3, 3, "y")]), evc(4, [h(0, 0, "n")], "meta"), evc(4, [h(0, 0, "z")])],
    });
    expect(l.text).toBe("zxaby");
    expect(l.version).toBe(4);
    expect(w.sent.length).toBe(1); // no second since
  });

  it("this root's event first, then the other root's: both fine, nothing applied twice", () => {
    const w = wire();
    const l = new LiveText({ text: "ab", version: 1 }, w.t);
    w.deliver({ type: "change", event: evc(2, [h(0, 0, "x")]) });
    w.deliver({ type: "change", event: evc(2, [h(0, 0, "m")], "meta") });
    w.deliver({ type: "change", event: evc(3, [h(3, 3, "y")]) });
    expect(l.text).toBe("xaby");
    expect(l.version).toBe(3);
    expect(w.sent.filter((f) => f.type === "since")).toEqual([]);
  });

  it("a duplicate of this root's event at that version is applied once (live and in a since reply)", () => {
    const w = wire();
    const l = new LiveText({ text: "ab", version: 1 }, w.t);
    w.deliver({ type: "change", event: evc(2, [h(0, 0, "m")], "meta") });
    w.deliver({ type: "change", event: evc(2, [h(0, 0, "x")]) });
    w.deliver({ type: "change", event: evc(2, [h(0, 0, "x")]) });
    w.deliver({ type: "change", event: evc(2, [h(0, 0, "m")], "meta") });
    expect(l.text).toBe("xab");
    w.deliver({ type: "change", event: evc(4, [h(0, 0, "q")]) }); // a gap: since from 2
    expect(w.sent).toEqual([{ type: "since", op: 1, version: 2 }]);
    w.deliver({
      type: "events",
      op: 1,
      events: [evc(2, [h(0, 0, "x")]), evc(3, [h(0, 0, "m")], "meta"), evc(3, [h(3, 3, "y")]), evc(3, [h(3, 3, "y")]), evc(4, [h(0, 0, "q")])],
    });
    expect(l.text).toBe("qxaby");
    expect(l.version).toBe(4);
  });

  it("a snapshot has every root at its version: a late event at that version is seen", () => {
    const w = wire();
    const l = new LiveText({ text: "ab", version: 2 }, w.t);
    w.deliver({ type: "change", event: evc(2, [h(0, 0, "x")]) });
    expect(l.text).toBe("ab");
    l.reset({ text: "xab", version: 3 });
    w.deliver({ type: "change", event: evc(3, [h(0, 0, "x")]) });
    expect(l.text).toBe("xab");
  });

  function ownAfterOtherRoot(via: "ack" | "since") {
    const w = wire();
    const l = new LiveText({ text: "ab", version: 1 }, w.t, { client: 7 });
    const acks: number[] = [];
    const rej: Rejection[] = [];
    const reloads: string[] = [];
    l.onAck((a) => acks.push(a.version));
    l.onRejected((r) => rej.push(r));
    l.onReload((r) => reloads.push(r.reason));
    l.applyLocal([h(2, 2, "!")]);
    if (via === "ack") {
      // the change's other root comes first as a change; then this root's own edit is acked
      w.deliver({ type: "change", event: evc(2, [h(0, 0, "m")], "meta", 7) });
      w.deliver({ type: "ack", op: 1, version: 2, hunks: [h(2, 2, "!")] });
    } else {
      // a resync while the edit is in flight: the reply lists the other root first, then ours
      l.resync();
      w.deliver({ type: "events", op: 2, events: [evc(2, [h(0, 0, "m")], "meta", 7), evc(2, [h(2, 2, "!")], "source", 7)] });
    }
    return { l, acks, rej, reloads };
  }

  for (const via of ["ack", "since"] as const) {
    it(`an own edit is settled as ours when its other root's event came first (${via})`, () => {
      const { l, acks, rej, reloads } = ownAfterOtherRoot(via);
      expect(rej).toEqual([]);
      expect(reloads).toEqual([]);
      expect(acks).toEqual([2]);
      expect(l.text).toBe("ab!");
      expect(l.version).toBe(2);
      expect(l.pending).toBe(0);
    });
  }

  it("planted fault (the old skip): a root's event after another root's at that version is lost, and an own edit is taken for lost", async () => {
    await withOldSkip(() => {
      const { l } = otherRootFirstLive();
      expect(l.text, "the fault went unnoticed").not.toBe("xaby");
      const own = ownAfterOtherRoot("since");
      expect(own.rej.map((r) => r.error?.id), "the fault went unnoticed").toEqual(["MPC-E000"]);
    });
  });
});
