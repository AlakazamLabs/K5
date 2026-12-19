#!/usr/bin/env bash
# Every form of every verb (crates/k5-cli/tests/data/router_forms.tsv), with
# -h and --help where a person types them and where a flag or a command of
# its own takes them, with K2_HOST naming another server: no request of any of
# them has the owner token in it. A line that only prints help asks nothing
# about the address, so it goes without the token
# (_k2_settle_owner_token; crates/k5-cli/src/owner_host.rs).
#
# First the check itself: the same server, allowed, gets the token from one
# ordinary line, and is seen to.
#
# Nothing leaves this computer, and nothing here is changed: the named server
# is a stand-in on loopback (0.0.0.0 reaches it and is no address of this
# computer), every proxy is a dead port, the homes are scratch folders, and
# the programs that work on services or open windows are stand-ins, first on
# PATH.
# Run with: bash tests/cli/help_lines_carry_no_owner_token.sh
# cli-parity-timeout: 2400
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; CLI="$CLI_UNDER_TEST"
python3 -I - "$CLI" "$SCRIPT_DIR/../../crates/k5-cli/tests/data/router_forms.tsv" <<'PY'
import os, shutil, subprocess, sys, tempfile, threading
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

cli, forms_file = sys.argv[1], sys.argv[2]
OWNER = "owner-tok-sweep-4471"
work = tempfile.mkdtemp(prefix="k2-help-sweep-")
got, lock = [], threading.Lock()

class H(BaseHTTPRequestHandler):
    def _any(self):
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        with lock:
            got.append((self.path, self.path + "\n" + str(self.headers) + body.decode("utf-8", "replace")))
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", "2")
        self.end_headers()
        self.wfile.write(b"{}")
    do_GET = do_POST = do_PUT = do_DELETE = _any
    def log_message(self, *a):
        pass

class Server(ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 256

srv = Server(("127.0.0.1", 0), H)
port = str(srv.server_port)
threading.Thread(target=srv.serve_forever, daemon=True).start()

stand_ins = os.path.join(work, "bin")
os.mkdir(stand_ins)
for n in ("systemctl launchctl loginctl journalctl sudo doas pkexec open xdg-open osascript security secret-tool docker podman "
          "code ssh scp sftp git gh npm brew apt-get systemd-run kill pkill killall reboot shutdown").split():
    p = os.path.join(stand_ins, n)
    with open(p, "w") as f:
        f.write("#!/bin/sh\nexit 1\n")
    os.chmod(p, 0o755)

local = threading.local()
def home():
    if not hasattr(local, "home"):
        local.home = tempfile.mkdtemp(prefix="home-", dir=work)
        os.makedirs(local.home + "/ws/.k2")
        os.makedirs(local.home + "/tmp")
    k2 = local.home + "/.k2"
    os.makedirs(k2, exist_ok=True)
    for f, t in (("heartbeat.token", OWNER), ("daemon.token", OWNER), ("heartbeat.port", "1")):
        with open(os.path.join(k2, f), "w") as h:
            h.write(t + "\n")
    return local.home

def run(words, allow=False):
    h = home()
    hosts = h + "/.k2/owner-token-hosts"
    if allow:
        with open(hosts, "w") as f:
            f.write("http://0.0.0.0:%s\n" % port)
    elif os.path.exists(hosts):
        os.remove(hosts)
    dead = "http://127.0.0.1:1"
    env = {"PATH": stand_ins + ":" + os.environ["PATH"], "HOME": h, "TMPDIR": h + "/tmp", "K2_PROJECT_PATH": h + "/ws", "TERM": "dumb",
           "K2_HOST": "0.0.0.0", "K2_PORT": port, "http_proxy": dead, "https_proxy": dead, "HTTPS_PROXY": dead, "ALL_PROXY": dead, "all_proxy": dead}
    try:
        return subprocess.run([cli] + words, env=env, cwd=h + "/ws", stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                              stderr=subprocess.DEVNULL, timeout=120).returncode
    except subprocess.TimeoutExpired:
        return "no end in 120 s"

failed = []
try:
    run(["activity"], allow=True)
    if not any(OWNER in text for _, text in got):
        failed.append("the check itself: an allowed server was not seen to get the token")
    got.clear()

    forms = [l.split("\t")[0].split() for l in open(forms_file, encoding="utf-8") if l.strip() and not l.startswith(("#", "form\t"))]
    if len(forms) < 2000:
        failed.append("only %d forms in %s" % (len(forms), forms_file))
    lines = []
    for f in forms:
        for tail in (["-h"], ["--help"], ["x", "-h"], ["--agent", "--help"]):
            lines.append(f + tail)
    lines += [["sudo", "ls", "-h"], ["sudo", "ls", "--help"], ["sudo", "-n", "ls", "-h"], ["app", "exec", "web", "ls", "-h"]]
    workers = max(2, min(8, os.cpu_count() or 2))
    with ThreadPoolExecutor(workers) as pool:
        for words, rc in zip(lines, pool.map(run, lines)):
            if isinstance(rc, str):
                failed.append("%s: %s" % (" ".join(words), rc))
    with_token = sorted({p.split("?")[0] for p, text in got if OWNER in text})
    if with_token:
        failed.append("lines that sent the owner token to the named server, on: " + ", ".join(with_token[:40]))
    print("  %d lines of %d forms, %d requests, %d with the owner token" % (len(lines), len(forms), len(got), sum(OWNER in t for _, t in got)))
finally:
    srv.shutdown()
    shutil.rmtree(work, ignore_errors=True)
for f in failed:
    print("  FAIL: " + f, file=sys.stderr)
print("help_lines_carry_no_owner_token: %s" % ("FAILED" if failed else "passed"))
sys.exit(1 if failed else 0)
PY
