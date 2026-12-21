#!/usr/bin/env python3
"""End to end: the self-learning filter on a real, throwaway Stalwart (the
version hosted mail installs). As a normal user, in a temp folder: no root, no
systemd. `confine.c` keeps the server and the K5 side on loopback, in this
run's own ports; no mail, lookup or download leaves.

K5's part is the ignored Rust test `live_spam_filter_step_on_a_real_stalwart`:
the route's change, then the pass the daemon runs at its start and after a
change, on a home folder and a database of its own that stay between steps.
This script reads the server back over JMAP, with the admin's own login, and
reads the headers the server writes on messages it delivers.

  new      a new mail server, looked at as K5 sets it up (the live step's
           `set-up`), goes to learning; the verdict adds 0.00
  kept     a trained one: nothing written, one notice, the same mail to Junk
  modes    learning, on, off, before: read back, and where mail goes
  hand     scores and settings an owner set by hand stay, also ones that equal
           ours; `on` follows the server's own spam line
  proof    what must not pass for "never trained": lists cut short by the
           server's limits, examples that are gone after a move
  off      a filter found off gets the safety settings when it is turned on
  fresh    start-over: the model, the examples nobody marked, what stays, and
           how long mail was away
  freshcut the same, cut at every request four ways: no later run restarts the server
  import   an import that dies half way leaves no marks behind
  cut      (cut:learning-on and so on for one change) every request of every change, failing four ways (no answer, login
           refused, done but the answer lost, K5 killed): the next pass
           finishes, and `before` puts everything back
  two      two K5 at once: one change, one notice
  between  an older version ran in between and rewrote its part of the record

  SF_TEST_BIN=<k2-daemon test binary> SF_STALWART=<stalwart binary> \\
  SF_RULES=<spam-filter-rules.json.gz> CONFINE_BASE=<first of 100 free ports> \\
    python3 -I tests/mail/stalwart-spam-filter-e2e.py [part...]
"""

import base64
import http.client
import http.server
import json
import os
import random
import re
import secrets
import shutil
import signal
import smtplib
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
BASE = int(os.environ["CONFINE_BASE"])
SMTP, SETUP, PROXY, CONTROL = BASE, BASE + 6, BASE + 50, BASE + 51
CORE, REGISTRY, MAIL = "urn:ietf:params:jmap:core", "urn:stalwart:jmap", "urn:ietf:params:jmap:mail"
LIVE_TEST = os.environ.get("SF_LIVE_TEST", "mail::self_learning::live_tests::live_spam_filter_step_on_a_real_stalwart")
NOTICE = "You can now choose how this mail server's self-learning spam filter works"
DAY = 86_400
STOCK = {"minHamSamples": 100, "minSpamSamples": 100, "learnSpamFromRblHits": 2, "learnSpamFromTraps": True, "learnHamFromReply": True, "learnHamFromCard": True}
OURS = {"minHamSamples": 200, "minSpamSamples": 200, "learnSpamFromRblHits": 0, "learnSpamFromTraps": False, "learnHamFromReply": False, "learnHamFromCard": False}
if os.environ.get("SF_FOUR_FIELDS"):  # code from before the two learnHam settings
    for f in ("learnHamFromReply", "learnHamFromCard"):
        del OURS[f], STOCK[f]
FIELDS = tuple(STOCK)
RULES = {"PROB_SPAM_HIGH": 8, "PROB_SPAM_MEDIUM": 6, "PROB_SPAM_LOW": 2, "PROB_HAM_LOW": -2, "PROB_HAM_MEDIUM": -6, "PROB_HAM_HIGH": -8}
ZERO = {k: 0 for k in RULES}
CAPPED = dict(RULES, PROB_SPAM_HIGH=4, PROB_SPAM_MEDIUM=3)
FAILED, PASSED = [], 0


def check(step, ok, detail=""):
    global PASSED
    if ok:
        PASSED += 1
    else:
        FAILED.append(step)
    print(f"[{'PASS' if ok else 'FAIL'}] {step}{': ' + str(detail) if detail or not ok else ''}"[:1500], flush=True)


def info(step, detail=""):
    print(f"[INFO] {step}: {detail}"[:1500], flush=True)


def retry(f, secs=30, every=0.1):
    end = time.time() + secs
    while True:
        try:
            return f()
        except Exception:
            if time.time() > end:
                raise
            time.sleep(every)


class Client:
    def __init__(self, user, pw, port=SETUP):
        self.url = f"http://127.0.0.1:{port}"
        self.auth = "Basic " + base64.b64encode(f"{user}:{pw}".encode()).decode()
        self.session = self.req("/jmap/session")
        self.account = self.session["primaryAccounts"].get(REGISTRY) or next(iter(self.session["accounts"]))

    def req(self, path, body=None, kind="application/json"):
        path = "/" + path.split("://", 1)[1].split("/", 1)[1] if "://" in path else path
        r = urllib.request.Request(self.url + path, data=body, headers={"Authorization": self.auth})
        if body is not None:
            r.add_header("Content-Type", kind)
        for wait in (1, 2, 4, 8, 16, 32, 60, 0):
            try:
                with urllib.request.urlopen(r, timeout=30) as f:
                    return json.loads(f.read())
            except urllib.error.HTTPError as e:
                # The server's own limit on requests: this script asks a lot.
                if e.code == 429 and not getattr(Client, "said_429", False):
                    Client.said_429 = True
                    info("429 from the mail server", {"path": path, "answer": e.read().decode(errors="replace")[:400]})
                if e.code != 429 or not wait:
                    raise
                time.sleep(wait)

    def call(self, method, args, using=(CORE, REGISTRY)):
        args = dict({"accountId": self.account}, **args)
        body = json.dumps({"using": using, "methodCalls": [[method, args, "0"]]}).encode()
        name, out = self.req(self.session["apiUrl"], body)["methodResponses"][0][:2]
        bad = name != method or out.get("notCreated") or out.get("notUpdated")
        if bad:
            raise RuntimeError(f"{method}: {name} {json.dumps(out)[:400]}")
        return out


class Stalwart:
    """A fresh server, set up as `hostmail enable` does it, over JMAP."""

    def __init__(self, name):
        # A folder of its own each time: several parts make a server of the same name.
        self.dir = tempfile.mkdtemp(prefix=name + ".", dir=WORK)
        os.mkdir(self.dir + "/etc")
        self.proc, self.starts = None, 0
        recovery = secrets.token_urlsafe(24)
        self.start(recovery)
        boot = retry(lambda: Client("admin", recovery))
        up = boot.call("x:Bootstrap/set", {"update": {"singleton": {
            "serverHostname": "mail.example.test", "defaultDomain": "example.test", "requestTlsCertificate": False,
            "generateDkimKeys": True, "dataStore": {"@type": "RocksDb", "path": self.dir + "/data"}}}})["updated"]["singleton"]
        self.login = (up["username"], up["secret"])
        self.stop()
        self.start()
        self.admin = retry(lambda: Client(*self.login))
        # This script asks far more than a person would (1,360 marks for one
        # check), past Stalwart's 1,000 requests a minute per login. The per-login request limit (x:Http rateLimitAuthenticated,
        # counted per account) is skipped for an address on the allowlist
        # (x:AllowedIp; confine.c binds the IPv6 listeners to ::ffff:127.0.0.1,
        # so both spellings), and raised for any other. Read at its start.
        for i, ip in enumerate(("127.0.0.1", "::ffff:127.0.0.1")):
            self.admin.call("x:AllowedIp/set", {"create": {f"k{i}": {"address": ip, "reason": "test", "expiresAt": None}}})
        self.admin.call("x:Http/set", {"update": {"singleton": {"rateLimitAuthenticated": {"count": 1000000, "period": 60000}}}})
        # And the upload quota, per login: marking 1,360 messages uploads 1,360
        # files, past its 1,000 (maxUploadCount) while they are kept.
        self.admin.call("x:Jmap/set", {"update": {"singleton": {"maxUploadCount": 100000, "uploadQuota": 2000000000}}})
        self.restart()
        self.admin = retry(lambda: Client(*self.login))
        http = self.admin.call("x:Http/get", {"ids": ["singleton"], "properties": ["rateLimitAuthenticated"]})["list"][0]
        jmap = self.admin.call("x:Jmap/get", {"ids": ["singleton"], "properties": ["maxUploadCount", "uploadQuota"]})["list"][0]
        allowed = [a["address"] for a in self.admin.call("x:AllowedIp/get", {"ids": None})["list"]]
        info(f"{name}: limits read back after the restart", {"rateLimitAuthenticated": http.get("rateLimitAuthenticated"), "maxUploadCount": jmap.get("maxUploadCount"), "uploadQuota": jmap.get("uploadQuota"), "allowed": allowed})
        # The rules, from a file: the server can't download them here.
        self.admin.call("x:SpamSettings/set", {"update": {"singleton": {"spamFilterRulesUrl": "file://" + os.environ["SF_RULES"]}}})
        self.reload()
        self.task("updateRules")
        self.domain = self.admin.call("x:Domain/query", {})["ids"][0]
        svc = self.user("k2-daemon", roles={"@type": "Admin"})
        self.key = self.admin.call("x:ApiKey/set", {"accountId": svc, "create": {"k": {
            "description": "k2", "permissions": {"@type": "Inherit"}, "allowedIps": {"127.0.0.1": True}}}})["created"]["k"]["secret"]
        pw = secrets.token_urlsafe(24)
        self.user("alice", pw)
        self.alice = Client("alice@example.test", pw)
        self.mailbox = self.alice.session["primaryAccounts"][MAIL]
        boxes = self.alice.call("Mailbox/get", {"accountId": self.mailbox, "ids": None}, (CORE, MAIL))["list"]
        self.boxes = {b["role"]: b["id"] for b in boxes}
        self.marked, self.sent = 0, 0

    running = []

    def start(self, recovery=None):
        env = {"PATH": "/usr/bin:/bin", "HOME": self.dir, "LD_PRELOAD": WORK + "/confine.so", "CONFINE_BASE": str(BASE)}
        if recovery:
            env["STALWART_RECOVERY_ADMIN"] = "admin:" + recovery
        with open(self.dir + "/log", "ab") as log:
            self.proc = subprocess.Popen([os.environ["SF_STALWART"], "--config", self.dir + "/etc/config.json"], env=env, stdout=log, stderr=log)
        self.starts += 1
        Stalwart.running = [self.proc]

    def stop(self):
        self.proc.terminate()
        self.proc.wait(30)

    def restart(self):
        self.stop()
        self.start()
        retry(lambda: Client(*self.login))

    def user(self, name, pw=None, roles=None):
        acct = {"@type": "User", "name": name, "domainId": self.domain,
                "credentials": {"0": {"@type": "Password", "secret": pw or secrets.token_urlsafe(24)}}}
        if roles:
            acct["roles"] = roles
        return self.admin.call("x:Account/set", {"create": {"k": acct}})["created"]["k"]["id"]

    def reload(self):
        self.admin.call("x:Action/set", {"create": {"k": {"@type": "ReloadSettings"}}})

    def task(self, kind):
        due = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
        made = self.admin.call("x:Task/set", {"create": {"k": {
            "@type": "SpamFilterMaintenance", "maintenanceType": kind, "status": {"@type": "Pending", "due": due}}}})
        self.settle(made["created"]["k"]["id"])

    def settle(self, task=None):
        """Wait until that task, or every filter task, is done."""
        def done():
            rows = self.admin.call("x:Task/get", {"ids": [task] if task else None})["list"]
            rows = [r for r in rows if r["@type"] == "SpamFilterMaintenance" and (task or r["maintenanceType"] != "updateRules")]
            if rows:
                raise RuntimeError(f"not done: {rows}")
        retry(done)

    # ── what the server says ────────────────────────────────────────
    def classifier(self):
        return self.admin.call("x:SpamClassifier/get", {"ids": ["singleton"]})["list"][0]

    def tags(self):
        rows = self.admin.call("x:SpamTag/get", {"ids": None})["list"]
        return {r["tag"]: r for r in rows if r["tag"] in RULES}

    def state(self):
        return {"classifier": self.classifier(), "tags": self.tags()}

    def tags_by_id(self):
        """Like tags(), for a server that cuts its lists."""
        ids = self.admin.call("x:SpamTag/query", {"calculateTotal": True})
        rows, at = [], 0
        while at < ids["total"]:
            page = self.admin.call("x:SpamTag/query", {"position": at, "calculateTotal": True})["ids"]
            rows += self.admin.call("x:SpamTag/get", {"ids": page})["list"]
            at += len(page)
        return {r["tag"]: r for r in rows if r["tag"] in RULES}

    def scores(self):
        return {k: r["score"] for k, r in self.tags().items()}

    def fields(self):
        c = self.classifier()
        return {k: c[k] for k in FIELDS}

    def put(self, state):
        """Set the server back to `state`, as the admin."""
        c = {k: v for k, v in state["classifier"].items() if k != "id"}
        self.admin.call("x:SpamClassifier/set", {"update": {"singleton": c}})
        self.admin.call("x:SpamTag/set", {"update": {r["id"]: {"score": r["score"]} for r in state["tags"].values()}})
        self.reload()

    def hand(self, tag, score):
        self.admin.call("x:SpamTag/set", {"update": {self.tags()[tag]["id"]: {"score": score}}})
        self.reload()

    def whereabouts(self, mid):
        """Where a message is that didn't arrive: the queue, the mailboxes, the log."""
        out = {}
        try:
            q = self.admin.call("x:QueuedMessage/query", {})
            out["queued"] = len(q.get("ids") or [])
        except Exception as e:
            out["queued"] = f"? {e}"
        for role, box in self.boxes.items():
            try:
                out[role] = len(self.alice.call("Email/query", {"accountId": self.mailbox, "filter": {"inMailbox": box}, "limit": 5000}, (CORE, MAIL))["ids"])
            except Exception as e:
                out[role] = f"? {e}"
        with open(self.dir + "/log", "rb") as f:
            lines = f.read().decode(errors="replace").splitlines()
        out["log"] = [l[:240] for l in lines if mid.split("@")[0] in l or "smtp" in l.lower() and ("reject" in l.lower() or "error" in l.lower())][-6:]
        return out

    def setting(self, kind, **values):
        self.admin.call(f"x:{kind}/set", {"update": {"singleton": values}})
        self.reload()

    def examples(self):
        ids = self.admin.call("x:SpamTrainingSample/query", {"limit": 5000})["ids"]
        rows = []
        for i in range(0, len(ids), 400):
            rows += self.admin.call("x:SpamTrainingSample/get", {"ids": ids[i:i + 400]})["list"]
        return rows

    def forget_examples(self, only=lambda e: True):
        ids = [e["id"] for e in self.examples() if only(e)]
        for i in range(0, len(ids), 400):
            self.admin.call("x:SpamTrainingSample/set", {"destroy": ids[i:i + 400]})

    def learned_at_delivery(self, n):
        """Examples in no mailbox, as a trap or a block list makes them."""
        path = self.admin.session["uploadUrl"].replace("{accountId}", self.admin.account)
        for i in range(n):
            blob = self.admin.req(path, message(True, f"trap{i}").encode(), "message/rfc822")["blobId"]
            self.admin.call("x:SpamTrainingSample/set", {"create": {"k": {"blobId": blob, "isSpam": True}}})

    # ── mail ────────────────────────────────────────────────────────
    def mark(self, ham, spam):
        """What a person does: file messages in the Inbox / in Junk."""
        path = self.alice.session["uploadUrl"].replace("{accountId}", self.mailbox)
        for is_spam in [False] * ham + [True] * spam:
            self.marked += 1
            blob = self.alice.req(path, message(is_spam, f"m{self.marked}").encode(), "message/rfc822")["blobId"]
            self.alice.call("Email/import", {"accountId": self.mailbox, "emails": {"m": {
                "blobId": blob, "mailboxIds": {self.boxes["junk" if is_spam else "inbox"]: True},
                "keywords": {"$junk" if is_spam else "$notjunk": True}}}}, (CORE, MAIL))

    def deliver(self, spam=True):
        """Send one message in, over SMTP: {box, verdict, adds, score}."""
        self.sent += 1
        host = f"n{self.sent}.example.com"
        mid = f"probe{self.sent}.{secrets.token_hex(4)}@{host}"
        with smtplib.SMTP("127.0.0.1", SMTP, timeout=30) as s:
            s.ehlo("mail." + host)
            s.sendmail("x@" + host, ["alice@example.test"], message(spam, f"p{self.sent}", "x@" + host, mid).encode())

        def find():
            # Every message's id: a sort by time doesn't always put it first.
            ids = self.alice.call("Email/query", {"accountId": self.mailbox, "limit": 5000}, (CORE, MAIL))["ids"]
            for at in range(0, len(ids), 400):
                rows = self.alice.call("Email/get", {"accountId": self.mailbox, "ids": ids[at:at + 400], "properties": ["messageId"]}, (CORE, MAIL))["list"]
                hit = next((r["id"] for r in rows if mid in (r["messageId"] or [])), None)
                if hit:
                    return self.alice.call("Email/get", {"accountId": self.mailbox, "ids": [hit], "properties": ["messageId", "mailboxIds", "headers"]}, (CORE, MAIL))["list"][0]
            raise StopIteration
        try:
            mail = retry(find, 120, every=1)
        except StopIteration:
            raise RuntimeError(f"message {mid} not delivered in 120 s: {self.whereabouts(mid)}") from None
        head = {h["name"]: h["value"] for h in mail["headers"]}
        verdict = re.search(r"(PROB_\w+) \((-?[\d.]+)\)", head["X-Spam-Result"])
        return {"box": next(k for k, v in self.boxes.items() if v in mail["mailboxIds"]),
                "verdict": verdict and verdict[1], "adds": float(verdict[2]) if verdict else None,
                "score": float(re.search(r"score=(-?[\d.]+)", head["X-Spam-Score"])[1])}


HAM_WORDS = "meeting agenda invoice schedule project draft review kitchen tiles delivery quote contract lunch tomorrow drawing measure site visit plan supplier sample budget weekly report notes team".split()
SPAM_WORDS = "winner prize casino bonus free money urgent claim lottery pills discount crypto profit guaranteed offer limited click loan miracle rich bitcoin jackpot exclusive cash".split()
RND = random.Random(7)


def message(spam, tag, sender=None, mid=None):
    words = SPAM_WORDS if spam else HAM_WORDS
    text = "\r\n".join(" ".join(RND.choice(words) for _ in range(12)) for _ in range(8))
    sender = sender or f"{'promo' if spam else 'anna'}@{tag}.example.com"
    date = time.strftime("%a, %d %b %Y %H:%M:%S +0000", time.gmtime())
    return (f"From: Someone <{sender}>\r\nTo: Alice <alice@example.test>\r\nSubject: {' '.join(RND.choice(words) for _ in range(5))} {tag}\r\n"
            f"Message-ID: <{mid or secrets.token_hex(8) + '@x.example.com'}>\r\nDate: {date}\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{text}\r\n")


class Proxy:
    """Between K5 and the server: from the nth call on, `how` it fails."""

    def __init__(self):
        self.server, self.calls, self.fail_from, self.how, self.victim, self.hold = None, [], None, None, None, None
        proxy = self

        class H(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *a):
                pass

            def do_GET(self):
                if self.server.server_port == CONTROL:
                    proxy.server.restart()
                    self.answer(200, b"{}")
                    return
                self.relay()

            do_POST = do_PUT = lambda self: self.relay()

            def answer(self, code, body):
                self.send_response(code)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def relay(self):
                body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
                # A change lands; K5's login reads (the session) aren't counted,
                # they fail with the call they belong to.
                if body and self.path.startswith("/jmap/") and not self.path.startswith("/jmap/upload"):
                    m = json.loads(body)["methodCalls"][0]
                    proxy.calls.append(m[0] + (" " + json.dumps(m[1].get("update") or m[1].get("create")) if m[0].endswith("/set") else ""))
                if proxy.hold and len(proxy.calls) == proxy.hold[0]:
                    proxy.hold[1].set()
                    proxy.hold[2].wait(60)
                failing = proxy.fail_from is not None and len(proxy.calls) >= proxy.fail_from
                if failing and proxy.how == "refused":
                    return self.answer(401, b'{"type":"about:blank","status":401,"title":"Unauthorized"}')
                if failing and proxy.how == "silent":
                    self.close_connection = True
                    return
                up = http.client.HTTPConnection("127.0.0.1", SETUP, timeout=60)
                up.request(self.command, self.path, body or None, {k: v for k, v in self.headers.items() if k.lower() not in ("host", "connection")})
                r = up.getresponse()
                data = r.read()
                if failing and proxy.how == "killed":
                    os.kill(proxy.victim, signal.SIGKILL)
                if failing and proxy.how in ("killed", "answer lost"):
                    self.close_connection = True
                    return
                self.answer(r.status, data)

        for port in (PROXY, CONTROL):
            s = http.server.ThreadingHTTPServer(("127.0.0.1", port), H)
            s.daemon_threads = True
            threading.Thread(target=s.serve_forever, daemon=True).start()


class K5:
    """K5 for one mail server: its home folder, and one step at a time."""

    def __init__(self, server, installed_days):
        self.server, self.home = server, server.dir + "/k5-home"
        os.makedirs(self.home)
        self.installed = int(time.time()) - installed_days * DAY

    def keep(self):
        copy = tempfile.mkdtemp(dir=WORK)
        # cp -a: K5's home holds k2so.db as a hard link to k2.db, and a copy
        # that makes them two files is a different home (K5 then sets one
        # database aside at its next start).
        subprocess.run(["cp", "-a", self.home, copy + "/home"], check=True)
        return copy + "/home"

    def put(self, copy):
        shutil.rmtree(self.home)
        subprocess.run(["cp", "-a", copy, self.home], check=True)

    def db(self, sql, *args):
        found = [os.path.join(d, f) for d, _, fs in os.walk(self.home) for f in fs if f in ("k2.db", "k5.db")]
        c = sqlite3.connect(found[0])
        try:
            rows = c.execute(sql, args).fetchall()
            c.commit()
            return rows
        finally:
            c.close()

    def notices(self):
        return self.db("SELECT count(*) FROM feedback WHERE title = ?", NOTICE)[0][0]

    def start(self, word, import_body=None):
        env = {"PATH": "/usr/bin:/bin", "HOME": self.home, "TMPDIR": WORK, "LD_PRELOAD": WORK + "/confine.so", "CONFINE_BASE": str(BASE),
               "SF_LIVE_URL": f"http://127.0.0.1:{PROXY}", "SF_LIVE_KEY": self.server.key, "SF_LIVE_DO": word, "SF_LIVE_ACCOUNT": self.server.mailbox,
               "SF_LIVE_INSTALLED_AT": str(self.installed), "SF_LIVE_RESTART_URL": f"http://127.0.0.1:{CONTROL}/restart"}
        if import_body:
            env["SF_LIVE_IMPORT"] = json.dumps(import_body)
        return subprocess.Popen([os.environ["SF_TEST_BIN"], "--ignored", "--exact", LIVE_TEST, "--nocapture", "--test-threads=1"],
                                env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)

    def do(self, word, fail_from=None, how=None, import_body=None):
        PROXY_.server, PROXY_.calls, PROXY_.fail_from, PROXY_.how, PROXY_.hold = self.server, [], fail_from, how, None
        p = self.start(word, import_body)
        PROXY_.victim = p.pid
        return self.end(p, word, how)

    def end(self, p, word, how=None):
        out, err = p.communicate(timeout=1200)
        killed = how == "killed" and p.returncode == -signal.SIGKILL
        if not killed and (p.returncode or "test result: ok. 1 passed" not in out):
            raise SystemExit(f"the K5 step {word!r} broke: exit {p.returncode}\n{out[-3000:]}\n{err[-3000:]}")
        said = [l.split("SF_LIVE ", 1)[1] for l in out.splitlines() if "SF_LIVE " in l]
        self.lines = [l[5:] for l in said if l.startswith("line ")]
        self.answer = next((l[7:] for l in said if l.startswith("answer ")), "")
        self.status = next((json.loads(l[7:]) for l in said if l.startswith("status ")), None)
        self.writes = [c for c in PROXY_.calls if c.startswith(("x:SpamClassifier/set", "x:SpamTag/set", "x:Task/set", "x:SpamTrainingSample/set"))]
        self.calls = [c for c in PROXY_.calls]
        self.restarted = "restart" in said
        # A home whose database K5 had to set aside is no test of its record.
        aside = os.path.join(self.home, ".k5", "db-quarantine")
        if os.path.isdir(aside) and os.listdir(aside):
            raise SystemExit(f"K5 set a database aside in its home at the step {word!r}: {sorted(os.listdir(aside))}")
        if how is None:
            self.server.settle()
            if any("refused to reload" in l for l in self.lines):
                check(f"{word}: the server took the reload", False, self.lines)
        return self


def counted(k):
    return (k.status or {}).get("counts") or {}


def new():
    s = Stalwart("new")
    k = K5(s, 0)
    plain = s.deliver()
    info("new: a spam-like message before anything was learned", plain)
    k.do("set-up")
    info("new: what K5 said", k.lines)
    check("new: goes to learning", s.fields() == OURS and s.scores() == ZERO, {**s.fields(), **s.scores()})
    check("new: no notice, nothing to go back to", k.notices() == 0 and k.status["canGoBack"] is False, k.status)
    s.mark(210, 210)
    s.task("train")
    got = s.deliver()
    check("new: the verdict is there and adds nothing", got["verdict"] == "PROB_SPAM_HIGH" and got["adds"] == 0, got)
    check("new: the message's score and place are what they were", (got["score"], got["box"]) == (plain["score"], "inbox"), {"before": plain, "after": got})
    k.do("pass")
    check("new: a later start writes nothing", not k.writes, k.writes)
    s.stop()
    threading.Timer(5, s.start).start()
    k.do("pass")
    check("new: a server that is down at first: K5 waits, then finds nothing to do", not k.writes and not any("stopped" in l for l in k.lines), k.lines)
    k.do("before")
    check("new: before is refused where there is nothing to go back to", "nothing_before" in k.answer and not k.writes, k.answer)
    s.stop()


def trained(name, ham=110, spam=130, hand=None, days=300):
    s = Stalwart(name)
    s.mark(ham, spam)
    s.task("train")
    for tag, score in (hand or {}).items():
        s.hand(tag, score)
    return s, K5(s, days)


def kept():
    s, k = trained("kept")
    was, had = s.state(), s.deliver()
    check("kept fixture: the trained filter sends spam-like mail to Junk by itself", had["box"] == "junk" and had["adds"] == 8, had)
    k.do("pass")
    info("kept: what K5 said", k.lines)
    check("kept: nothing written to the mail server", not k.writes and s.state() == was, k.writes)
    check("kept: it runs as before, and the owner gets one notice", k.status["mode"] == "before" and k.status["canGoBack"] and k.notices() == 1, k.status)
    got = s.deliver()
    check("kept: mail goes where it went", (got["box"], got["adds"], got["score"]) == (had["box"], had["adds"], had["score"]), {"before": had, "after": got})
    k.do("pass")
    check("kept: the next start writes nothing, and no second notice", not k.writes and s.state() == was and k.notices() == 1, k.writes)
    s.stop()


def modes():
    s, k = trained("modes")
    was = s.state()
    k.do("pass")
    k.do("on")
    check("modes: on from before is refused: learning first", "not_enough_marks" in k.answer and s.state() == was, k.answer)
    k.do("learning")
    info("modes: learning", k.lines)
    check("modes: learning, read back", s.fields() == OURS and s.scores() == ZERO, {**s.fields(), **s.scores()})
    got = s.deliver()
    check("modes: learning: the verdict adds nothing, the model is still there", (got["box"], got["adds"], got["verdict"]) == ("inbox", 0, "PROB_SPAM_HIGH"), got)
    k.do("on")
    c = counted(k)
    check("modes: on is refused: the examples from before don't count", "not_enough_marks" in k.answer and (c.get("personHam"), c.get("earlierHam")) == (0, 110), k.answer)
    time.sleep(2)
    s.mark(205, 205)
    k.do("on")
    check("modes: on, read back", s.fields() == OURS and s.scores() == CAPPED, s.scores())
    got = s.deliver()
    check("modes: on counts, and its verdict alone stays below the line", got["verdict"] == "PROB_SPAM_HIGH" and got["adds"] == 4 and got["adds"] < 5.0, got)
    k.do("off")
    check("modes: off, read back", s.classifier()["model"] == {"@type": "Disabled"}, s.classifier()["model"])
    got = s.deliver()
    check("modes: off: no verdict at all", got["verdict"] is None and got["box"] == "inbox", got)
    k.do("before")
    check("modes: before: the server is exactly as it was", s.state() == was, diff(was, s.state()))
    got = s.deliver()
    check("modes: before: the same model sends spam-like mail to Junk again", (got["box"], got["adds"]) == ("junk", 8), got)
    s.stop()


def hand():
    mine = {"PROB_SPAM_HIGH": 4, "PROB_SPAM_MEDIUM": 0, "PROB_HAM_LOW": -1.5}
    s, k = trained("hand", hand=mine)
    s.setting("SpamClassifier", learnSpamFromTraps=False)
    was = s.state()
    k.do("pass")
    check("hand: kept, the owner's scores too", s.state() == was, diff(was, s.state()))
    k.do("learning")
    time.sleep(2)
    s.mark(205, 205)
    for mode, rest in (("learning", ZERO), ("on", CAPPED), ("off", CAPPED), ("learning", ZERO)):
        k.do(mode)
        check(f"hand: {mode}: the owner's scores stay, also those that equal ours", s.scores() == dict(rest, **mine), s.scores())
    k.do("before")
    check("hand: before: exactly as it was", s.state() == was, diff(was, s.state()))
    s.stop()

    s, k = trained("hand2")
    k.do("pass")
    k.do("learning")
    s.hand("PROB_SPAM_HIGH", 8)
    s.hand("PROB_SPAM_MEDIUM", 3)
    s.setting("SpamClassifier", minHamSamples=150)
    k.do("pass")
    time.sleep(2)
    s.mark(205, 205)
    k.do("on")
    got = {**s.fields(), **s.scores()}
    check("hand: changed during learning: stays in on", (got["PROB_SPAM_HIGH"], got["PROB_SPAM_MEDIUM"], got["minHamSamples"]) == (8, 3, 150), got)
    k.do("before")
    want = {**STOCK, "minHamSamples": 150, **RULES, "PROB_SPAM_MEDIUM": 3}
    check("hand: and after before, which puts back the rest", {**s.fields(), **s.scores()} == want, {**s.fields(), **s.scores()})
    s.stop()

    s, k = trained("line")
    k.do("pass")
    k.do("learning")
    time.sleep(2)
    s.mark(205, 205)
    s.setting("SpamSettings", scoreSpam=3.5)
    k.do("on")
    got = s.deliver()
    check("hand: on stays below a lowered spam line: its verdict alone adds less", got["verdict"] == "PROB_SPAM_HIGH" and 0 < got["adds"] < 3.5 and got["adds"] == s.scores()["PROB_SPAM_HIGH"], {**got, **s.scores()})
    s.setting("SpamSettings", scoreSpam=5.0, scoreReject=3.0)
    k.do("pass")
    high = max(s.scores()[t] for t in ("PROB_SPAM_HIGH", "PROB_SPAM_MEDIUM", "PROB_SPAM_LOW"))
    check("hand: and below a score that refuses mail, at the next start", 0 < high < 3.0, s.scores())
    s.setting("SpamSettings", scoreReject=0.0)
    s.stop()


def proof():
    # 20 days old, 110 + 130 examples: trained, and the server cuts every list at 40.
    s, k = trained("limits", days=20)
    s.setting("Jmap", queryMaxResults=40, getMaxResults=40)
    was = {t: r["score"] for t, r in s.tags_by_id().items()}
    k.do("pass")
    info("proof: limits", k.lines)
    check("proof: lists cut at 40: not taken for a server that never trained", k.status["canGoBack"] and not k.writes and {t: r["score"] for t, r in s.tags_by_id().items()} == was, k.status)
    s.setting("Jmap", queryMaxResults=5000, getMaxResults=500)
    k.do("learning")
    check("proof: and a change still goes whole", s.scores() == ZERO and s.fields() == OURS, s.scores())
    s.stop()

    # More examples than one page: read in pages, every one once.
    s = Stalwart("pages")
    s.mark(60, 1300)
    k = K5(s, 0)
    k.do("set-up")
    c = counted(k)
    check("proof: 1360 examples read in pages, each once", c and sum(c.values()) == 1360 and c["earlierSpam"] + c["personSpam"] == 1300, c)
    check("proof: set up within the hour, 60 ham: never trained, so learning", k.status["mode"] == "learning" and s.scores() == ZERO, k.lines)
    s.stop()

    # Examples deleted on a server set up before the hour: nothing can show it
    # never learned, so it is kept, whatever the model answers.
    s, k = trained("deleted", days=10)
    s.forget_examples()
    was = s.state()
    k.do("pass")
    info("proof: deleted", k.lines)
    check("proof: examples deleted on a server older than the hour: kept", k.status["canGoBack"] and s.state() == was and not k.writes, k.lines)
    s.stop()

    # The same within the hour (trained by hand right away), looked at after
    # the set-up: kept, even though the model gives no verdict on a test message.
    s, k = trained("moved", days=0)
    s.forget_examples()
    was = s.state()
    k.do("pass")
    info("proof: moved", k.lines)
    check("proof: a model trained by hand within the hour, its examples deleted: kept", k.status["canGoBack"] and s.state() == was and not k.writes, k.lines)
    s.stop()


def fresh_cut():
    """A start-over killed or cut at every request: no later run restarts the
    mail server; asked again, it is done."""
    s, k = trained("overcut")
    s.learned_at_delivery(3)
    k.do("pass")
    home = k.keep()
    k.do("start-over")
    n, bad = len(k.calls), []
    for how in ("silent", "refused", "answer lost", "killed"):
        for i in range(1, n + 1):
            s.learned_at_delivery(1)
            s.task("train")
            k.put(home)
            k.do("start-over", fail_from=i, how=how)
            s.settle()
            starts = s.starts
            k.do("pass")
            by_itself = s.starts - starts
            if k.status["startingOver"] or s.deliver()["verdict"]:
                k.do("start-over")
            if by_itself or s.deliver()["verdict"] or not all(e["accountId"] for e in s.examples()):
                bad.append(f"{how} at {i}: restarted by itself {by_itself}, {k.status}")
    check(f"fresh: cut at each of {n} requests, four ways: no restart nobody asked for, and done when asked again", not bad, bad[:4] or f"{4 * n} cases")
    s.stop()


def off():
    s = Stalwart("off")
    s.setting("SpamClassifier", model={"@type": "Disabled"})
    k = K5(s, 5)
    k.do("pass")
    check("off: found off, stays off", k.status["mode"] == "off" and s.fields() == STOCK and not k.writes, k.status)
    k.do("learning")
    check("off: turned on with the safety settings", s.fields() == OURS and s.scores() == ZERO and s.classifier()["model"]["@type"] == "FtrlFh", {**s.fields(), **s.scores()})
    s.stop()


def fresh():
    s, k = trained("over")
    s.learned_at_delivery(7)
    k.do("pass")
    was, starts = s.state(), s.starts
    k.do("start-over")
    info("fresh", k.answer)
    check("fresh: the answer says how long mail was away", re.search(r"mail couldn't be reached for \d+\.\d seconds", k.answer), k.answer)
    got = s.deliver()
    check("fresh: the model no longer has a say", got["verdict"] is None and got["box"] == "inbox", got)
    left = s.examples()
    check("fresh: the 7 examples nobody marked are gone, the 240 marks stay", len(left) == 240 and all(e["accountId"] for e in left), len(left))
    check("fresh: no setting changed, one restart", s.state() == was and s.starts == starts + 1, s.starts - starts)
    check("fresh: the answer says what stays", "marked stays" in k.answer, k.answer)
    k.do("pass")
    check("fresh: once", not k.writes and s.starts == starts + 1, k.writes)
    s.task("train")
    got = s.deliver()
    check("fresh: it learns again from the marks", got["verdict"] == "PROB_SPAM_HIGH", got)
    s.stop()


def importing():
    s = Stalwart("import")
    k = K5(s, 0)
    k.do("set-up")
    time.sleep(2)
    junk = s.dir + "/maildir/.Junk/cur"
    os.makedirs(junk)
    for i in range(30):
        with open(f"{junk}/{i}", "w", newline="") as f:
            f.write(message(True, f"old{i}"))
    body = {"address": "alice@example.test", "maildir": s.dir + "/maildir", "skipInbox": True}
    k.do("import", fail_from=20, how="killed", import_body=body)
    came = len(s.examples())
    k.do("pass")
    c = counted(k)
    check("import: one that dies half way: none of it counts as a mark", came > 3 and c.get("personSpam") == 0 and c.get("importedSpam") == came, {"came": came, **c})
    s.forget_examples()
    k.do("import", import_body=body)
    info("import", k.answer)
    c = counted(k)
    check("import: a whole one neither", c.get("importedSpam") == 30 and c.get("personSpam") == 0, c)
    s.stop()


def cut(only=None):
    """`only`: one change, as `learning-on` (the part `cut:learning-on`)."""
    s, k = trained("cut", hand={"PROB_SPAM_MEDIUM": 3})
    s.setting("SpamClassifier", model=dict(s.classifier()["model"], parameters=dict(s.classifier()["model"]["parameters"], alpha=1.5)))
    orig, starts = s.state(), s.starts
    k.do("pass")
    at = {"before": (k.keep(), s.state())}
    k.do("learning")
    time.sleep(2)
    s.mark(205, 205)
    at["learning"] = (k.keep(), s.state())
    end = {}
    for a, b in (("learning", "on"), ("on", "off"), ("off", "before"), ("before", "learning"), ("before", "off")):
        if a in at:
            k.put(at[a][0])
            s.put(at[a][1])
        k.do(b)
        check(f"cut clean: {a} to {b}", not any("stopped" in l or "FAILED" in l for l in k.lines), k.lines)
        end[(a, b)] = (len(k.calls), s.state())
        at.setdefault(b, (k.keep(), s.state()))
    check("cut clean: the round trip ends where it began", end[("off", "before")][1] == orig, diff(orig, end[("off", "before")][1]))
    for (a, b), (n, want) in end.items():
        if only and only != f"{a}-{b}":
            continue
        bad, cases = {}, 0
        for how in ("silent", "refused", "answer lost", "killed"):
            for i in range(1, n + 1):
                k.put(at[a][0])
                s.put(at[a][1])
                k.do(b, fail_from=i, how=how)
                call, said, cases = (k.calls[i - 1] if len(k.calls) >= i else "-"), k.lines[-2:], cases + 1
                s.settle()
                k.do("pass")
                if k.status["mode"] != b:
                    k.do(b)  # cut before it was recorded: asked again
                after = s.state()
                k.do("before")
                back = s.state()
                if after != want or back != orig:
                    bad[f"{how} at {i} of {n} ({call[:100]})"] = {"after the next pass": diff(want, after), "then before": diff(orig, back), "said": said}
        for where, what in list(bad.items())[:12]:
            info(f"cut: {a} to {b}: {where}", json.dumps(what))
        check(f"cut: {a} to {b} at each of {n} requests, four ways: finished by the next pass, and before puts all back", not bad, f"{len(bad)} of {cases} left wrong" if bad else f"{cases} cases")
    check("cut: the mail server was never restarted", s.starts == starts, s.starts - starts)
    s.stop()


def two():
    s, k = trained("two")
    # Both at their first question; the second starts while the first waits.
    PROXY_.server, PROXY_.calls, PROXY_.fail_from, PROXY_.hold = s, [], None, (3, threading.Event(), threading.Event())
    first = k.start("pass")
    PROXY_.hold[1].wait(60)
    held = PROXY_.hold
    second = k.start("pass")
    time.sleep(6)
    held[2].set()
    k.end(first, "pass")
    k.end(second, "pass")
    check("two: one notice", k.notices() == 1, k.notices())
    k.do("pass")
    check("two: nothing left over", not k.writes and k.notices() == 1, k.writes)
    s.stop()


def between():
    """An older version saves its own record at every start, without the parts
    it doesn't know (what 0.47.6 does: part `older`)."""
    def ran(k):
        raw = k.db("SELECT outbound_json FROM mail_server")[0][0]
        known = {a: b for a, b in json.loads(raw or "{}").items() if a in ("mxRoute", "dane", "spamUrl", "spamRepair", "acmeRetry", "pendingReload")}
        k.db("UPDATE mail_server SET outbound_json = ?", json.dumps(known))
    s, k = trained("between")
    was = s.state()
    k.do("pass")
    k.do("learning")
    ran(k)
    k.do("pass")
    check("between: the mode a person chose is still known", k.status["mode"] == "learning" and k.status["chosen"], k.status)
    k.do("before")
    check("between: and before still puts everything back", s.state() == was, diff(was, s.state()))
    s.stop()


def older():
    """0.47.6's own pass (SF_TEST_BIN built from it) on a server in learning."""
    s = Stalwart("older")
    s.mark(60, 99)
    state = s.state()
    state["classifier"].update(OURS)
    for t in state["tags"].values():
        t["score"] = 0
    s.put(state)
    k = K5(s, 1)
    had = s.deliver()
    for i in (1, 2):
        k.do("pass")
        check(f"older: 0.47.6, start {i}: leaves the filter as it is", s.state() == state and not k.writes, k.writes or k.lines)
        info("older: what it said", k.lines)
    s.mark(150, 150)
    s.task("train")
    got = s.deliver()
    check("older: with 0.47.6 running, a filter that has learned still adds nothing", got["adds"] == 0 and (got["score"], got["box"]) == (had["score"], had["box"]), {"before": had, "after": got})
    s.stop()


def diff(want, got):
    out = {}
    for k in want["classifier"]:
        if want["classifier"][k] != got["classifier"].get(k):
            out[k] = [want["classifier"][k], got["classifier"].get(k)]
    for t in want["tags"]:
        if want["tags"][t] != got["tags"].get(t):
            out[t] = [want["tags"][t]["score"], got["tags"][t]["score"]]
    return out


CUTS = ("learning-on", "on-off", "off-before", "before-learning", "before-off")
PARTS = {"new": new, "kept": kept, "modes": modes, "hand": hand, "proof": proof, "off": off, "fresh": fresh, "freshcut": fresh_cut, "import": importing, "two": two, "between": between, "cut": cut, "older": older}

if __name__ == "__main__":
    WORK = tempfile.mkdtemp(prefix="k5spam.")
    subprocess.run(["cc", "-shared", "-fPIC", "-O1", "-Wall", "-Werror", "-o", WORK + "/confine.so", HERE + "/confine.c", "-ldl"], check=True)
    PROXY_ = Proxy()
    t0 = time.time()
    try:
        for part in sys.argv[1:] or [p for p in PARTS if p not in ("older", "cut")] + ["cut:" + c for c in CUTS]:
            try:
                if part.startswith("cut:"):
                    cut(part[4:])
                else:
                    PARTS[part]()
            except Exception as e:
                # One part that breaks doesn't hide the others.
                check(f"{part}: ran to its end", False, f"{type(e).__name__}: {e} (line {e.__traceback__.tb_next.tb_lineno if e.__traceback__.tb_next else '?'})")
                for p in Stalwart.running:
                    p.kill()
                    p.wait()
            info(f"{part} done", f"{time.time() - t0:.0f} s")
    finally:
        logs = subprocess.run(f"cat {WORK}/*/log | grep -a ^CONFINE | sort | uniq -c | sort -rn | head -20", shell=True, capture_output=True, text=True).stdout
        print("what the server tried to reach, all refused:\n" + logs, flush=True)
        for p in Stalwart.running:
            p.kill()
        shutil.rmtree(WORK, ignore_errors=True)
    print(f"RESULT: {PASSED} passed, {len(FAILED)} failed {FAILED}", flush=True)
    sys.exit(1 if FAILED else 0)
