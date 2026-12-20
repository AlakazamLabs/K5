#!/usr/bin/env bash
# One function in each command line reads the owner token's two files
# (heartbeat.token, daemon.token), so one rule says where it goes: in the
# shell _k2_read_owner_token (cli/src/prelude.sh), in the k5 program
# owner_host::read. Any other line that opens one of them fails here.
#
# bash-only: reads the sources.
# Run with: bash tests/cli/owner_token_one_reader.sh
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
python3 -I - "$ROOT" <<'PY'
import os, re, sys
root = sys.argv[1]
NAME = re.compile(r"(heartbeat|daemon)\.token")
bad = []
# Lines that name a file and don't read the token, or only ever send it to 127.0.0.1.
SHELL_OK = [
    ("prelude.sh", "_k2_read_owner_token"), ("prelude.sh", "set -- heartbeat.token daemon.token"),
    ("cli-tools-policy.sh", 'echo "(Connection details:'),
    ("connect.sh", 'echo "(Connection details:'), ("daemon.sh", '_daemon_token_file="$K2_HOME/daemon.token"'),
    ("daemon.sh", "_k2_read_owner_token daemon.token"), ("daemon.sh", '_k2_owner_token_for_url "$host" daemon.token'), ("federation.sh", "_k2_read_owner_token daemon.token"),
    ("federation.sh", 'local _tok_file="$K2_HOME/daemon.token"'), ("app-updates.sh", "the code scan still names reads of"),
    ("cli-tools-policy.sh", '[ -s "${K2_HOME}/heartbeat.token" ] || [ -s "${K2_HOME}/daemon.token" ]'),   # only whether one is there
    # `heartbeat wake`: its address is always http://127.0.0.1, at the port
    # the run settled on, and only when the token goes there.
    ("talk-and-workspace.sh", "for name in ('heartbeat.token', 'daemon.token'):"),
]
src = os.path.join(root, "cli/src")
for f in sorted(os.listdir(src)):
    if not f.endswith(".sh"):
        continue
    for n, l in enumerate(open(os.path.join(src, f), encoding="utf-8"), 1):
        if l.lstrip().startswith("#"):
            continue
        reads_var = re.search(r'(cat|<|tr |open\().*_(daemon_)?tok(en)?_file', l)
        if (NAME.search(l) and not any(f == a and b in l for a, b in SHELL_OK)) or reads_var:
            bad.append("cli/src/%s:%d: %s" % (f, n, l.strip()))
RUST_OK = [
    ("owner_host.rs", ""), ("offline.rs", ""), ("families/app/grace_set.rs", ""),
    ("prelude.rs", "(Connection details:"), ("families/publish.rs", "(Connection details:"),
    ("admin_agents.rs", '["heartbeat.token", "daemon.token"]'),          # only whether one is there
    ("card_tiers.rs", '["heartbeat.token", "daemon.token"]'),            # only whether one is there
    ("families/daemon.rs", "metadata(home.join"),                       # the same
    ("families/daemon/life.rs", 'let token_file = s.home.join("daemon.token");'), ("families/daemon/life.rs", "remove_file"),
    ("families/fed.rs", 'let tok_file = home.join("daemon.token");'), ("families/fed.rs", "owner_host::token(s, "),
    ("families/daemon/life.rs", "owner_host::token(s, "), ("families/daemon/life.rs", "owner_host::token_for_url("),
]
base = os.path.join(root, "crates/k5-cli/src")
for d, _, files in os.walk(base):
    for f in sorted(files):
        if not f.endswith(".rs") or f.endswith("tests.rs"):
            continue
        rel = os.path.relpath(os.path.join(d, f), base)
        text = open(os.path.join(d, f), encoding="utf-8").read().split("#[cfg(test)]")[0]
        for n, l in enumerate(text.split("\n"), 1):
            if l.lstrip().startswith("//") or not NAME.search(l):
                continue
            if not any(rel == a and b in l for a, b in RUST_OK):
                bad.append("crates/k5-cli/src/%s:%d: %s" % (rel, n, l.strip()))
if bad:
    print("FAIL: the owner token's files are read in one place only:\n  " + "\n  ".join(bad), file=sys.stderr)
    sys.exit(1)
print("  PASS: the owner token's two files are read in one place in each program")
PY
