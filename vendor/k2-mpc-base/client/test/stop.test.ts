// What a tab goes through when its server is stopped without warning and started again: this
// client, and older ones an app may still carry, over this tree's kit (tools/xver/host, feature
// `stop`) with grouped commits (32 changes, 100 ms), killed for real. The first change after such
// a stop takes a version past the ones the store may have lost, so a client, which counts the
// versions one by one, sees a gap. It must ask `since` once, be answered, and go on: never the
// whole text again, never an edit shown as refused that is in the document. Every `since` is
// counted, so asking without end is red, not slow.
//
// Run only by `tools/xver/xver.sh stop` (it builds the host, lays the older clients out in
// test/xver-old/<version>/src and sets XVER=1, XVER_HOST_STOP, XVER_CLIENTS); a missing host or
// client fails the rows, never skips them. `XVER_PLANT=lost-not-filled` (the host leaves the lost
// numbers out of its answer, as a kit did) must turn every row red.
import { spawn, type ChildProcessByStdio } from "node:child_process";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import type { Readable, Writable } from "node:stream";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

type J = Record<string, any>;
const HERE = dirname(fileURLToPath(import.meta.url));
const CLIENTS = (process.env.XVER_CLIENTS ?? "now").split(" ");
const enc = new TextEncoder();
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** Waits for `cond`; false when it never holds. */
async function until(cond: () => boolean, ms = 5_000): Promise<boolean> {
  const end = Date.now() + ms;
  while (!cond() && Date.now() < end) await sleep(4);
  return cond();
}

class Server {
  private child!: ChildProcessByStdio<Writable, Readable, null>;
  readonly conns = new Map<number, (m: J) => void>();
  private waits: Array<{ name: string; r: (m: J) => void }> = [];
  private n = 1;
  constructor(private readonly env: Record<string, string>) {
    expect(process.env.XVER_HOST_STOP, "the host binary (tools/xver/xver.sh stop sets it)").toBeTruthy();
    this.start();
  }
  start() {
    this.conns.clear();
    this.child = spawn(process.env.XVER_HOST_STOP!, [], { stdio: ["pipe", "pipe", "inherit"], env: { ...process.env, ...this.env } });
    createInterface({ input: this.child.stdout }).on("line", (l) => {
      const m = JSON.parse(l) as J;
      if (m.ctl === undefined) return this.conns.get(m.conn)?.(m);
      const i = this.waits.findIndex((w) => w.name === m.ctl);
      if (i >= 0) this.waits.splice(i, 1)[0].r(m);
    });
  }
  conn = () => this.n++;
  send = (o: J) => void this.child.stdin.write(JSON.stringify(o) + "\n");
  private ask(send: J, name: string): Promise<J> {
    return new Promise((r) => {
      this.waits.push({ name, r });
      this.send(send);
    });
  }
  read = (): Promise<J> => this.ask({ ctl: "read" }, "text");
  agent = (insert: string): Promise<J> => this.ask({ ctl: "agent_write", insert }, "agent_wrote");
  async kill() {
    const gone = new Promise((r) => this.child.on("exit", r));
    this.child.kill("SIGKILL");
    await gone;
  }
}

/** A tab as an app's editor drives the library. */
class Tab {
  live: any = null;
  private conn = 0;
  asked = 0; // `since` frames sent
  refused = 0; // `since` frames refused
  whole = 0; // the whole text: a `snapshot` asked for, or a welcome with the text
  unsaved: string[] = []; // edits shown as not saved
  empty = 0; // `change` events of the library with nothing in them
  /** Whether what the tab sends reaches the server, and its answers the tab. */
  out = true;
  in = true;
  private ls = new Set<(f: J) => void>();
  constructor(private readonly p: Server, private readonly pid: string, private readonly LiveText: any) {}
  async connect() {
    const n = (this.conn = this.p.conn());
    let welcome = false;
    this.out = this.in = true;
    this.p.conns.set(n, (m) => {
      if (m.dropped || !this.in || n !== this.conn) return;
      const f = m.frame;
      if (f.type === "welcome") {
        welcome = true;
        const { type: _, ...w } = f;
        if (!this.live) return this.open(w);
        if (w.text !== undefined) this.whole++;
        return this.live.reconnected(w);
      }
      if (f.type === "refused" && f.error?.id === "MPC-E112") this.refused++;
      for (const l of [...this.ls]) l(f);
    });
    this.p.send({ ctl: "connect", conn: n, pid: this.pid, name: this.pid, resume: this.live?.version, prev: this.live?.client });
    expect(await until(() => welcome), `${this.pid}'s welcome`).toBe(true);
  }
  private open(w: J) {
    const t = {
      send: (f: J) => {
        if (!this.out) return;
        if (f.type === "since") this.asked++;
        if (f.type === "snapshot") this.whole++;
        this.p.send({ conn: this.conn, frame: f });
      },
      onFrame: (cb: (f: J) => void) => {
        this.ls.add(cb);
        return () => this.ls.delete(cb);
      },
    };
    this.live = new this.LiveText({ text: w.text, version: w.version }, t, { root: "source", self: w.self, client: w.client });
    this.live.onReload(() => void this.live.reload());
    this.live.onRejected((r: J) => void this.unsaved.push(`${r.error?.id}: ${r.text}`));
    this.live.onChange((c: J) => void (c.hunks.length || this.empty++));
  }
  type(line: string) {
    const at = enc.encode(this.live.text).length;
    this.live.applyLocal([{ start: at, end: at, insert: line }]);
  }
  async typed(line: string) {
    this.type(line);
    expect(await until(() => this.live.pending === 0), `${this.pid}: "${line.trim()}" answered`).toBe(true);
  }
  /** The socket is gone: nothing goes out or comes in until `connect`. */
  cut() {
    this.out = this.in = false;
    this.live.disconnected();
  }
}

async function clientOf(version: string): Promise<any> {
  const at = version === "now" ? join(HERE, "../src/live.ts") : join(HERE, "xver-old", version, "src/live.ts");
  return (await import(/* @vite-ignore */ at)).LiveText;
}

/** The tab shows the document, and nothing was lost or shown as lost on the way. */
async function same(what: string, p: Server, t: Tab, whole = 0, unsaved: string[] = []) {
  const doc = await p.read();
  const there = await until(() => t.live.version === doc.version && t.live.pending === 0);
  expect({ what, there, version: t.live.version, text: t.live.text }).toEqual({ what, there: true, version: doc.version, text: doc.text });
  expect(t.whole, `${what}: the whole text loaded again`).toBeLessThanOrEqual(whole);
  expect({ what, refused: t.refused, unsaved: t.unsaved, empty: t.empty }).toEqual({ what, refused: 0, unsaved, empty: 0 });
  t.whole = 0;
  return doc;
}
const times = (text: string, line: string) => text.split(line).length - 1;

for (const version of CLIENTS) {
  describe.each(["standard", "native"])(`client ${version}, %s engine`, (engine) => {
    const server = () => new Server({ XVER_DIR: mkdtempSync(join(tmpdir(), "stop-")), XVER_NATIVE: engine === "native" ? "1" : "0" });

    // who makes the first change after the stop, and whether the tab's last edit was on disk or
    // still waiting with its group
    it.each([
      ["somebody else", true],
      ["somebody else", false],
      ["the tab itself", true],
      ["the tab itself", false],
      ["an agent", true],
    ] as const)("a tab open through two stops; the first change by %s; its last edit on disk: %s", { timeout: 60_000 }, async (first, onDisk) => {
      const LiveText = await clientOf(version);
      const p = server();
      try {
        const ada = new Tab(p, "ada", LiveText);
        await ada.connect();
        for (const k of [1, 2]) {
          await ada.typed(`before ${k}\n`);
          if (onDisk) await sleep(400);
          await p.kill();
          ada.cut();
          p.start();
          const asked = ada.asked;
          await ada.connect();
          // an edit answered "not on disk yet" may be gone with its group, and the version the tab
          // had with it: then, and only then, it loads the text anew
          const here = await same(`stop ${k}, back`, p, ada, onDisk ? 0 : 1);
          const kept = times(here.text, `before ${k}\n`);
          expect(onDisk ? kept === 1 : kept <= 1, `its last edit is in the text ${kept} times`).toBe(true);
          const back = ada.asked;
          expect(back - asked, "asked on coming back").toBeLessThanOrEqual(1);
          const bob = new Tab(p, "bob", LiveText);
          await bob.connect();
          if (first === "an agent") await p.agent(`first ${k}\n`);
          else await (first === "the tab itself" ? ada : bob).typed(`first ${k}\n`);
          const doc = await same(`stop ${k}, the first change`, p, ada);
          expect(doc.version, "control: the stop lost numbers").toBeGreaterThan(here.version + 1);
          expect(times(doc.text, `first ${k}\n`)).toBe(1);
          await sleep(200);
          expect(ada.asked - back, "asked at the gap").toBe(1);
          await bob.typed(`second ${k}\n`);
          await ada.typed(`third ${k}\n`);
          await same(`stop ${k}, after`, p, ada);
          await same(`stop ${k}, the other tab`, p, bob);
          expect(ada.asked - back, "never asked again").toBe(1);
        }
      } finally {
        await p.kill();
      }
    });

    // a tab asleep through several stops, with changes between some of them, and an edit nobody
    // answered it: one that landed is in the document once, and its own; one that didn't is never
    // sent again by itself, but handed back, once, with its text (client/WIRE.md, Reconnecting)
    it.each([true, false])("a tab asleep through five stops; its unanswered edit landed: %s", { timeout: 60_000 }, async (landed) => {
      const LiveText = await clientOf(version);
      const p = server();
      try {
        const ada = new Tab(p, "ada", LiveText);
        await ada.connect();
        await ada.typed("start\n");
        ada.in = false;
        ada.out = landed;
        ada.type("unanswered\n");
        await sleep(400);
        expect(times((await p.read()).text, "unanswered\n"), "control: landed or not").toBe(landed ? 1 : 0);
        ada.cut();
        for (let k = 1; k <= 5; k++) {
          await p.kill();
          p.start();
          if (k % 2 === 0) continue;
          const bob = new Tab(p, "bob", LiveText);
          await bob.connect();
          await bob.typed(`bob ${k}\n`);
          await p.agent(`agent ${k}\n`);
          await sleep(400);
        }
        const asked = ada.asked;
        await ada.connect();
        const doc = await same("back", p, ada, 0, landed ? [] : ["MPC-E000: unanswered\n"]);
        expect(times(doc.text, "unanswered\n"), "its edit in the text").toBe(landed ? 1 : 0);
        await sleep(200);
        expect(ada.asked - asked, "asked on coming back").toBe(1);
      } finally {
        await p.kill();
      }
    });
  });
}
