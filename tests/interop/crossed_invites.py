"""Two invites that cross, between two real k2-daemon builds: each side's
person invites the other before either request was answered. One exchange of
codes must make one friendship, and nothing may be confirmed, rejected or
revoked for the other request, which runs out.

    python3 -B tests/interop/crossed_invites.py --out DIR --a DAEMON --b DAEMON [--expect-mismatch] [--restart-a]

Run it new with new, and new with an older build in both seats (A asks
first, so A's pairing has the lower id). --expect-mismatch: two older
builds, where each may hold its own pairing: passes only when their codes
differ, which shows the test crosses the requests for real. --restart-a:
A restarts right after B answered A's request (the test plane shows A that
answer only after the restart), so A has lost it; the two must still settle
on one pairing, in about two minutes, not when the plane ends it.

The plane is postal_plane.py's, which here lists no pairing to anyone until
two are open in opposite directions, so the crossing never depends on
timing. Starts daemons and opens ports: on K2 Compute only. Stdlib only."""
import argparse
import json
import os
import shutil
import time
import sys
import uuid

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import harness  # noqa: E402
import postal_plane  # noqa: E402
from capture import Recorder  # noqa: E402

# Labels of its own: the harness's "acme" is one the Postal network reserves,
# so no server would give an address under it. The harness's daemons read
# this same dict when they write their Connect settings.
harness.LABELS.update({"A": "globex", "B": "initech"})
ADDR = {r: f"{harness.HANDLES[r]}::{harness.LABELS[r]}.postal.bot" for r in ("A", "B")}
OTHER = {"A": "B", "B": "A"}


class CrossedPlane(postal_plane.Plane):
    """Lists no pairing until one is open each way; keeps every step posted."""

    def __init__(self, *a, **kw):
        self.steps = []
        self.hold = None  # a label that isn't shown the answer to its own request yet
        super().__init__(*a, **kw)

    def view(self, x, label):
        v = super().view(x, label)
        if self.hold == label and v["side"] == "from" and v["step"] == "responded":
            v.update(step="requested", status="pending_out", nb=None, peer_key_pem=None)
        return v

    def crossed(self):
        ways = {(x["from"], x["to"]) for x in self.pairs.values()}
        return any((t, f) in ways for f, t in ways)

    def route(self, req, bearer):
        status, body = super().route(req, bearer)
        if status == 200 and isinstance(body, dict) and "pairs" in body and not self.crossed():
            body = {"pairs": []}
        return status, body

    def pair_route(self, m, rest, bearer, b):
        pid, _, action = rest.partition("/")
        if m == "POST":
            self.steps.append((self.role_of_label.get(self._who(bearer), "?"), pid, action, (b or {}).get("decision")))
        return super().pair_route(m, rest, bearer, b)


def run(args, root):
    rec = Recorder()
    creds = {r: "k2c_" + uuid.uuid4().hex + uuid.uuid4().hex[:8].upper() for r in ("A", "B")}
    plane = CrossedPlane({creds[r]: harness.LABELS[r] for r in creds}, rec, role_of_label={harness.LABELS[r]: r for r in creds})
    daemons = {r: harness.Daemon(r, b, root, plane.base, creds[r]) for r, b in (("A", args.a), ("B", args.b))}
    own = harness.Owner(rec, daemons)
    ws = {}
    try:
        for r, d in daemons.items():
            d.start()
        for r, d in daemons.items():
            own.poll(f"{r} ready", 90, r, "/boot-status", lambda v: v.get("phase") == "ready")
            ws[r] = os.path.join(d.home, "ws", harness.WORKSPACES[r])
            own.ok(r, "POST", "/cli/projects/create", {"name": harness.WORKSPACES[r], "path": ws[r]})
            own.ok(r, "POST", "/cli/postal/settings", {"enabled": True})
            own.ok(r, "POST", "/cli/postal/claim", {"workspace": ws[r], "address": ADDR[r]})
            own.poll(f"{ADDR[r]} on the test plane", 120, r, f"/cli/postal/status?workspace={harness.quote(ws[r])}",
                     lambda v: (v.get("plane") or {}).get("connected") is True and (v.get("handle") or {}).get("status") == "claimed")
            own.ok(r, "POST", "/cli/postal/route", {"workspace": ws[r], "targets": "inbox", "wake": False})
        if args.restart_a:
            plane.hold = harness.LABELS["A"]
        for r in ("A", "B"):
            v = own.ok(r, "POST", "/cli/postal/invite", {"workspace": ws[r], "to": ADDR[OTHER[r]], "why": "crossed"})
            if v.get("sent") is not True:
                raise harness.Fail(f"{r}'s invite did not go out: {v}")
            time.sleep(0.01)  # the two ids in order
        ids = {x["from"]: pid for pid, x in plane.pairs.items()}
        first, second = ids[ADDR["A"]], ids[ADDR["B"]]
        if len(plane.pairs) != 2 or not first < second:
            raise harness.Fail(f"the requests did not cross with A's lower: {ids}")
        print(f"crossed: A's {first}, B's {second}", flush=True)
        if args.restart_a:
            own.until("B's answer to A's request", 120, lambda: plane.pairs[first]["step"] == "responded")
            d = daemons["A"]
            d.stop()
            os.remove(os.path.join(d.dot(), "daemon.port"))
            d.start()
            own.poll("A ready again", 90, "A", "/boot-status", lambda v: v.get("phase") == "ready")
            with plane.cv:
                plane.hold = None
                plane._pair_event(plane.pairs[first])
                plane.cv.notify_all()
            print("A restarted after B answered A's request", flush=True)

        def friend(r, status, code=None):
            st, v = own.call(r, "GET", f"/cli/postal/friends?workspace={harness.quote(ws[r])}", poll=True)
            for f in (v or {}).get("friends") or [] if st == 200 else []:
                if f.get("peer") == ADDR[OTHER[r]] and f.get("status") == status and (code is None or f.get("codeWaiting") is code):
                    return f
            return None

        wait = 300 if args.restart_a else 150
        rows = {r: own.until(f"a code at {r}", wait, lambda r=r: friend(r, "pending_in", True)) for r in ("A", "B")}
        codes = {r: own.ok(r, "GET", f"/cli/postal/code?workspace={harness.quote(ws[r])}&id={rows[r]['id']}")["code"].replace(" ", "") for r in rows}
        held = {r: rows[r]["pairId"] for r in rows}
        if args.expect_mismatch:
            if codes["A"] == codes["B"] or held["A"] == held["B"]:
                raise harness.Fail(f"two older servers were expected to hold different pairings: {held}")
            print("older with older: the codes differ, as they do today", flush=True)
            return
        if held["A"] != held["B"] or codes["A"] != codes["B"]:
            raise harness.Fail(f"the two servers hold different pairings: {held}; the codes {'match' if codes['A'] == codes['B'] else 'differ'}")
        win, lose = held["A"], second if held["A"] == first else first
        print(f"both hold {win}", flush=True)
        for r in ("A", "B"):
            own.ok(r, "POST", "/cli/postal/decide", {"workspace": ws[r], "id": rows[r]["id"], "decision": "accept", "code": codes[OTHER[r]]})
        for r in ("A", "B"):
            own.until(f"friends on {r}", 150, lambda r=r: friend(r, "accepted"))
        # The other request runs out, as it does on the network after 10 minutes.
        with plane.cv:
            x = plane.pairs[lose]
            x.update(decided="expired")
            plane._pair_event(x)
            plane.cv.notify_all()
        for frm in ("A", "B"):
            to, text = OTHER[frm], f"crossed {frm}"
            s = own.ok(frm, "POST", "/cli/postal/send", {"workspace": ws[frm], "to": ADDR[to], "text": text, "wake": False})
            if not s.get("badge"):
                raise harness.Fail(f"the message from {frm} was not sent: {s}")
            own.poll(f"the message from {frm} on {to}", 150, to, f"/cli/msg/verify?code={s['badge']}", lambda v: v.get("delivered") is True)
        for r in ("A", "B"):
            if not friend(r, "accepted"):
                raise harness.Fail(f"{r} lost the friend when the other request ran out")
        bad = [s for s in plane.steps if s[1] == lose and s[2] in ("confirm", "revoke", "reject")]
        if bad:
            raise harness.Fail(f"something was sent for the losing request: {bad}")
        done = [s for s in plane.steps if s[1] == win and s[2] == "confirm"]
        if sorted((s[0], s[3]) for s in done) != [("A", "accept"), ("B", "accept")]:
            raise harness.Fail(f"the winner's confirmations: {done}")
        print("friends on both, mail each way, nothing sent for the losing request", flush=True)
    finally:
        for d in daemons.values():
            d.stop()
        plane.close()
        for r, d in daemons.items():
            if os.path.exists(d.log):
                shutil.copyfile(d.log, os.path.join(args.out, f"crossed-{r}.log"))
        print("steps: " + json.dumps(plane.steps), flush=True)


def main(argv):
    ap = argparse.ArgumentParser(description="Two crossed Postal invites make one friendship.")
    ap.add_argument("--a", required=True)
    ap.add_argument("--b", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--expect-mismatch", action="store_true")
    ap.add_argument("--restart-a", action="store_true")
    args = ap.parse_args(argv)
    os.makedirs(args.out, exist_ok=True)
    root = harness.free_tmp_root()
    try:
        run(args, root)
    except harness.Fail as e:
        print(f"crossed: FAIL: {e}", flush=True)
        return 1
    finally:
        shutil.rmtree(root, ignore_errors=True)
    print("crossed: ok", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
