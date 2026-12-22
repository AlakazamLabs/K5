#!/usr/bin/env bash
# selftest.sh: the proof scripts' own checks, with no root and no test box
# (Linux; GNU sed). Every script parses (bash -n, python3 -I py_compile);
# then the cleanup paths run in a copy of the scripts whose host paths point
# into a temporary folder, with stand-ins for systemctl, nft, ip, xfs_quota,
# k2-node, journalctl, install and chown, and for root's executor and the
# rows (selftest/rootplay.py, selftest/matrix-stub.py). It changes nothing
# outside that folder. Prints ok or FAIL a check; exits 1 on any FAIL.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
[ "$(uname -s)" = Linux ] || { echo "selftest.sh: Linux only (/proc, GNU sed)"; exit 2; }
[ "$(id -u)" != 0 ] || { echo "selftest.sh: not as root: it must show the scripts refuse without it"; exit 2; }
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
bad=0
row() { if [ "$1" = 0 ]; then echo "ok   $2"; else echo "FAIL $2"; bad=1; fi; [ -z "${3:-}" ] || echo "     $3"; }
sha() { sha256sum < "$1" | cut -c1-64; }

# ── Every script parses ─────────────────────────────────────────────────
for f in "$here"/*.sh "$here"/../*.sh; do
  o=$(bash -n "$f" 2>&1); row $? "bash -n $(basename "$f")" "$o"
done
for f in "$here"/*.py "$here"/e2e/*.py "$here"/selftest/*.py; do
  o=$(python3 -I -c 'import py_compile, sys; py_compile.compile(sys.argv[1], cfile=sys.argv[2], doraise=True)' "$f" "$T/pyc" 2>&1); row $? "py_compile $(basename "$f")" "$o"
done

# ── The copy ────────────────────────────────────────────────────────────
P=$T/p F=$T/fake; mkdir -p "$P" "$F" "$T/bin" "$T/etc" "$T/sys/module/kvm_intel/parameters" "$T/data/templates" "$T/img"
cp "$here"/*.sh "$here"/*.py "$P/"; cp "$here/selftest/rootplay.py" "$P/rootplay.py"; mv "$P/matrix.py" "$P/matrix.real.py"; cp "$here/selftest/matrix-stub.py" "$P/matrix.py"
sed -i -e "s|/etc/k2-node|$T/etc|g" -e "s|/run/k5-proof.lock|$T/lock|g" -e "s|/var/lib/k2-node-admin/vm-leases.json|$T/leases.json|g" \
  -e "s|/root/k5-proof|$T/state|g" -e "s|/var/lib/k2node/state|$T/nodestate|g" -e "s|/sys/module/|$T/sys/module/|g" \
  -e "s|/usr/local/libexec/k2-node\"|$T/k2-node\"|g" -e "s|NODE=/usr/local/libexec/k2-node |NODE=$T/k2-node |" -e "s|/etc/modprobe.d/k5proof.conf|$T/modprobe.d/k5proof.conf|g" \
  -e "s|/run/systemd/system/|$T/systemd/|g" -e "s|/usr/local/libexec/k2-vm/proof-nft|$T/proof-nft|g" -e "s|/usr/local/libexec/k2-vm/jailer-stall|$T/jailer-stall|g" "$P"/*.sh "$P"/*.py
# Root's own checks, as a user: the copy takes this user for root.
sed -i -e 's/os.geteuid() != 0/os.geteuid() != os.getuid()/' "$P/testpins.py"
echo N > "$T/sys/module/kvm_intel/parameters/nested"; echo node > "$T/k2-node"
export FAKE=$F FAKE_T=$T FAKE_LOG=$T/log FAKE_CFG=$T/etc/jobs.toml FAKE_LEASES=$T/leases.json STATE=$T/state PATH="$T/bin:$PATH"
CFG=$T/etc/jobs.toml
cat > "$T/bin/systemctl" <<'EOF'
#!/bin/bash
echo "systemctl $*" >> "$FAKE_LOG"
if [ "$1" = start ]; then
  # What a start finds: the proof's module rule still there; a k2-node changed meanwhile.
  [ ! -e "$FAKE_T/modprobe.d/k5proof.conf" ] || echo "systemctl start with the proof's module rule there" >> "$FAKE_LOG"
  [ ! -f "$FAKE/node-swap" ] || echo other > "$FAKE_T/k2-node"
fi
case "$1" in
  show) case "$*" in *MainPID*) echo 4242;; *TasksCurrent*) echo 0;; *) echo 0;; esac;;
  list-units) [ ! -f "$FAKE/list-fails" ] || { echo "Failed to connect to bus" >&2; exit 1; }; [ ! -f "$FAKE/units" ] || cat "$FAKE/units";;
esac
exit 0
EOF
cat > "$T/bin/nft" <<'EOF'
#!/bin/bash
a="$*"; echo "nft $a" >> "$FAKE_LOG"
case "$a" in
  "-s list ruleset") cat "$FAKE/ruleset";;
  "list tables") cat "$FAKE/tables";;
  "list table "*) grep -qx "table ${a#list table }" "$FAKE/tables";;
  "delete table "*) [ ! -f "$FAKE/nft-delete-fails" ] || exit 1; grep -vx "table ${a#delete table }" "$FAKE/tables" > "$FAKE/tables.n"; mv "$FAKE/tables.n" "$FAKE/tables";;
esac
EOF
cat > "$T/bin/ip" <<'EOF'
#!/bin/bash
echo "ip $*" >> "$FAKE_LOG"
case "$*" in
  "-4 route") [ ! -f "$FAKE/route-fails" ] || exit 1; cat "$FAKE/route";;
  "-4 route get "*) cat "$FAKE/routeget";;
  "-d link show dev k5up") [ -f "$FAKE/k5up" ] && cat "$FAKE/k5up";;
  "link show "*) exit 1;;
esac
EOF
cat > "$T/bin/xfs_quota" <<'EOF'
#!/bin/bash
echo "xfs_quota $*" >> "$FAKE_LOG"
[ ! -f "$FAKE/xfs-fails" ] || { echo "xfs_quota: cannot open the volume" >&2; exit 1; }
echo "#0       0       0       0  00 [--------]"
EOF
printf '#!/bin/bash\necho "state: unenrolled"\n' > "$T/bin/k2-node"
printf '#!/bin/bash\ncase "$*" in *--show-cursor*) [ -z "${FAKE_CURSOR:-}" ] || echo "-- cursor: $FAKE_CURSOR";; esac\nexit 0\n' > "$T/bin/journalctl"
printf '#!/bin/bash\necho "chown $*" >> "$FAKE_LOG"\n' > "$T/bin/chown"
cat > "$T/bin/install" <<'EOF'
#!/bin/bash
d=; while [ $# -gt 0 ]; do case $1 in -d) d=1; shift;; -o|-g|-m) shift 2;; *) break;; esac; done
# install-fails: a file can't be installed (folders still can).
if [ -n "$d" ]; then mkdir -p "$@"; else [ ! -f "$FAKE/install-fails" ] || exit 1; cp "$@"; fi
EOF
chmod 755 "$T"/bin/*
printf 'table inet k2_host_fw\n' > "$F/tables"; printf 'table inet k2_host_fw { }\n' > "$F/ruleset"
printf 'default via 192.0.2.1 dev eth0\n' > "$F/route"
OWN='[microvm]
firecracker = "/usr/local/libexec/k2-vm/firecracker"
jailer = "/usr/local/libexec/k2-vm/jailer"
data_dir = "'$T/data'"
'
fresh() { # the box as it was: its own jobs.toml, no state, no leases, an empty log
  rm -rf "$T/state" "$T/leases.json" "$F"/*-fails; printf '%s' "$OWN" > "$CFG"; : > "$FAKE_LOG"; }
fresh; own=$(sha "$CFG")
touch "$T/data/templates/cache.ext4"; for f in vmlinux rootfs.ext4 toolchain.ext4; do echo "$f" > "$T/img/$f"; done; echo '{"ver": "2026.01.01-1"}' > "$T/img/manifest.unsigned.json"

# ── net-on and net-off ──────────────────────────────────────────────────
mkdir -m 0700 "$T/state"; cp "$CFG" "$T/state/jobs.toml"
touch "$F/route-fails"; o=$("$P/setup.sh" net-on k5up 203.0.113.10 2>&1); rc=$?
row $([ $rc != 0 ] && [ ! -e "$T/state/net" ] && [ ! -e "$T/state/net.new" ] && [ "$(sha "$CFG")" = "$own" ]; echo $?) "net-on that fails before its notes are whole leaves no notes and jobs.toml as it was" "rc $rc; $(ls -A "$T/state" | tr '\n' ' ')"
o=$("$P/setup.sh" net-off 2>&1); rc=$?
row $([ $rc = 1 ] && grep -q '^FAIL net-off: nothing to put back' <<<"$o" && [ -s "$CFG" ] && [ "$(sha "$CFG")" = "$own" ]; echo $?) "net-off with no notes: FAIL, jobs.toml not emptied, byte for byte" "rc $rc: $(head -n1 <<<"$o")"
rm -f "$F/route-fails"; mkdir -m 0700 "$T/state/net"
o=$("$P/setup.sh" net-off 2>&1); rc=$?
row $([ $rc = 1 ] && [ "$(sha "$CFG")" = "$own" ]; echo $?) "net-off with notes but no noted jobs.toml: FAIL, jobs.toml as it was" "rc $rc: $(head -n1 <<<"$o")"
rmdir "$T/state/net"
printf '%s[microvm.net]\nuplink = "k5up"\n' "$OWN" > "$CFG"; on=$(sha "$CFG")
o=$("$P/setup.sh" net-on k5up 203.0.113.10 2>&1); rc=$?
row $([ $rc = 1 ] && grep -q 'on already' <<<"$o" && [ ! -e "$T/state/net" ] && [ "$(sha "$CFG")" = "$on" ]; echo $?) "net-on with [microvm.net] there already: refused, nothing noted or changed" "rc $rc: $o"
o=$("$P/setup.sh" net-off 2>&1); rc=$?
row $([ $rc = 1 ] && [ "$(sha "$CFG")" = "$on" ]; echo $?) "and net-off after it leaves that jobs.toml as it is" "rc $rc: $(head -n1 <<<"$o")"
printf '%s' "$OWN" > "$CFG"
o=$("$P/setup.sh" net-on k5up 203.0.113.10 2>&1); rc=$?
t=$(python3 -I -c 'import sys, tomllib; print(tomllib.load(open(sys.argv[1], "rb"))["microvm"]["net"]["infra"])' "$CFG" 2>&1)
row $([ $rc = 0 ] && [ "$t" = "['203.0.113.10/32']" ]; echo $?) "net-on with no INFRA: jobs.toml reads as TOML, infra is the pool home alone" "rc $rc; infra $t"
o=$("$P/setup.sh" net-on k5up 203.0.113.10 2>&1); rc=$?
row $([ $rc = 1 ] && [ -f "$T/state/net/jobs.toml" ]; echo $?) "net-on again: refused, its first notes kept" "rc $rc: $o"
row $([ "$(sha "$T/state/net/jobs.toml")" = "$own" ]; echo $?) "the notes' jobs.toml is the one before net-on, byte for byte"
echo 'table ip extra { }' >> "$F/ruleset"
o=$("$P/setup.sh" net-off 2>&1); rc=$?
row $([ $rc = 1 ] && grep -q "^FAIL the host's ruleset isn't the one noted" <<<"$o" && grep -q '^ok   its routes' <<<"$o" && [ ! -e "$T/state/net" ] && [ "$(sha "$CFG")" = "$own" ]; echo $?) "net-off with another ruleset: FAIL for it, the other checks still run, the notes go, jobs.toml back byte for byte" "rc $rc: $(grep -cE '^(ok|FAIL)' <<<"$o") rows: $(grep -E '^FAIL' <<<"$o" | tr '\n' ' ')"
sed -i '$d' "$F/ruleset"
"$P/setup.sh" net-on k5up 203.0.113.10 203.0.113.0/24 198.51.100.0/24 > /dev/null 2>&1
t=$(python3 -I -c 'import sys, tomllib; print(tomllib.load(open(sys.argv[1], "rb"))["microvm"]["net"]["infra"])' "$CFG" 2>&1)
o=$("$P/setup.sh" net-off 2>&1); rc=$?
row $([ $rc = 0 ] && ! grep -q '^FAIL' <<<"$o" && [ "$(sha "$CFG")" = "$own" ]; echo $?) "net-on with two INFRA ($t), net-off: all ok, jobs.toml back byte for byte" "rc $rc; $(grep -c '^ok' <<<"$o") ok"
rm -rf "$T/state"

# ── setup.sh clear ──────────────────────────────────────────────────────
fresh; printf 'table inet k2_host_fw\ntable inet k5proof\ntable arp k2v0123456789ab\n' > "$F/tables"
echo '{"leases": {"a": {"key": "aa-g1", "account": "acct-k5c-test", "ws_key": "0123456789abcdef", "released": false}, "b": {"key": "bb-g1", "account": "acct-other", "ws_key": "x", "released": false}}}' > "$T/leases.json"
o=$("$P/setup.sh" clear 2>&1); rc=$?
row $([ $rc = 1 ] && grep -q 'ask vm_release aa-g1' "$FAKE_LOG" && ! grep -q 'bb-g1' "$FAKE_LOG" && grep -q "^FAIL VM bb-g1 is not the proof's" <<<"$o" && [ "$(cat "$F/tables")" = 'table inet k2_host_fw' ]; echo $?) \
  "clear: the proof's VM released, another account's left alone (FAIL), the proof's tables deleted, the host's kept" "rc $rc: $(tr '\n' ';' <<<"$o")"
printf 'table inet k5proofraw\n' >> "$F/tables"; touch "$F/nft-delete-fails"; rm "$T/leases.json"
o=$("$P/setup.sh" clear 2>&1); rc=$?
row $([ $rc = 1 ] && grep -q '^FAIL the proof.s table inet k5proofraw stays' <<<"$o"; echo $?) "clear: a table that can't be deleted is a FAIL; no lease file is no lease" "rc $rc: $o"
rm -f "$F/nft-delete-fails"; printf 'table inet k2_host_fw\n' > "$F/tables"
o=$(cd "$P" && python3 -B testpins.py release 2>&1); rc=$?
row $([ $rc = 0 ] && [ -z "$o" ]; echo $?) "testpins.py release with no lease file: nothing to release" "rc $rc $o"

# ── ctdump.py changes nothing without a filter ──────────────────────────
for a in "--remark 0x1" "--delete" "--remark 0x1 --delete --src 10.0.0.1"; do
  o=$(python3 -B "$P/ctdump.py" $a 2>&1); rc=$?
  row $([ $rc = 2 ] && grep -q 'error:' <<<"$o"; echo $?) "ctdump.py $a: refused before it reads the table" "rc $rc: $(tail -n1 <<<"$o")"
done

# ── livevm.py and matrix.py release what they have when cut off ─────────
mkdir -p -m 0700 "$T/state/keys"; for r in grant image grant2 image2; do : > "$T/state/keys/test-only-2026-01-01-$r.pem"; : > "$T/state/keys/test-only-2026-01-01-$r.pub"; done
printf '%s[[microvm.grant_keys]]\nkid = "test-only-2026-01-01-grant"\n' "$OWN" > "$CFG"
for sig in TERM INT; do
  : > "$FAKE_LOG"
  # Started from Python, so INT isn't ignored as bash's & would have it.
  o=$(FAKE_JOB_SECS=60 LIVE_HOST=h LIVE_IMAGE=v python3 -I - "$P/livevm.py" "$sig" <<'PY' 2>&1
import signal, subprocess, sys, time
p = subprocess.Popen([sys.executable, '-B', sys.argv[1], 'none', '60', '--', 'sleep', '60'], stdout=subprocess.PIPE, text=True)
assert p.stdout.readline().startswith('KEY')
time.sleep(1)
p.send_signal(getattr(signal, 'SIG' + sys.argv[2]))
t = time.time()
out = p.stdout.read()
print(out.strip().replace('\n', '; '), '| exit', p.wait(), '| in', round(time.time() - t, 1), 's')
PY
)
  k=$(sed -n 's/^start //p' "$FAKE_LOG")
  row $([ -n "$k" ] && grep -q "^release $k" "$FAKE_LOG" && grep -q "CUT SIG$sig; RELEASED | exit 1" <<<"$o"; echo $?) "livevm.py on $sig: stops and releases its VM, exits 1" "$o"
done
: > "$FAKE_LOG"
FAKE_JOB_SECS=60 python3 -B "$P/matrix.real.py" --host h --image v --only exits > "$T/m.out" 2>&1 & mp=$!
for _ in $(seq 100); do grep -q '^job ' "$FAKE_LOG" && break; sleep 0.1; done
kill -TERM "$mp"; t0=$(date +%s); wait "$mp"; rc=$?
k=$(sed -n 's/^start //p' "$FAKE_LOG")
row $([ $rc = 1 ] && [ -n "$k" ] && grep -q "^release $k" "$FAKE_LOG" && grep -q '^FAIL cut off: SIGTERM in row exits' "$T/m.out" && [ $(( $(date +%s) - t0 )) -lt 10 ]; echo $?) "matrix.py on TERM: the row's VM released on the way out, FAIL cut off, exit 1" "rc $rc; $(grep -E '^(FAIL|==)' "$T/m.out" | tr '\n' ';')"
: > "$FAKE_LOG"; touch "$F/xfs-fails"
python3 -B "$P/matrix.real.py" --host h --image v --only none > "$T/m.out" 2>&1; rc=$?
row $([ $rc = 1 ] && grep -q '^FAIL before: nothing left: cannot look at quotas: RuntimeError: xfs_quota' "$T/m.out"; echo $?) "matrix.py: xfs_quota failing is a leftover, not \"nothing left\"" "rc $rc; $(grep -m1 '^FAIL' "$T/m.out" | cut -c1-200)"
rm -f "$F/xfs-fails"
python3 -B "$P/matrix.real.py" --host h --image v --only none > "$T/m.out" 2>&1; rc=$?
row $([ $rc = 0 ] && grep -q '^ok   before: nothing left' "$T/m.out"; echo $?) "matrix.py: with no lease file and every look working, nothing left" "rc $rc; $(grep -m1 'before' "$T/m.out" | cut -c1-200)"
rm -rf "$T/state"

# ── flood.py refuses a box not set up for it ────────────────────────────
fresh
o=$(python3 -B "$P/flood.py" h v 2>&1); rc=$?
row $([ $rc = 1 ] && [ "$o" = 'FAIL refused: root only' ] && ! grep -q '^start' "$FAKE_LOG"; echo $?) "flood.py as a user: refused, no VM started" "rc $rc: $o"
sed 's/os.geteuid() != 0/os.geteuid() != os.getuid()/' "$P/flood.py" > "$P/flood_asroot.py"
why() { (cd "$P" && python3 -B -c 'import sys, flood_asroot as f; print("; ".join(f.why_not("h")))'); }
mkdir -m 0700 "$T/state"; cp "$CFG" "$T/state/jobs.toml"; echo Y > "$T/sys/module/kvm_intel/parameters/nested"
printf '%s' "$OWN" | sed 's/^\[microvm\]$/[microvm]\nhost = "h"/' > "$CFG"; printf '[microvm.net]\nuplink = "eno1"\n' >> "$CFG"
printf 'default via 192.0.2.1 dev eth0 src 192.0.2.10\n' > "$F/routeget"; rm -f "$F/k5up"
o=$(why)
for w in 'nested virtualisation is on' 'must pin test keys only' "uplink is 'eno1', not k5up" "k5up isn't a veth into the k5world" "route to 1.2.3.4 isn't by k5up"; do
  row $(grep -qF "$w" <<<"$o"; echo $?) "flood.py refuses where $w"
done
echo N > "$T/sys/module/kvm_intel/parameters/nested"
printf '%s' "$OWN" | sed 's/^\[microvm\]$/[microvm]\nhost = "h"/' > "$CFG"
printf '[microvm.net]\nuplink = "k5up"\n[[microvm.grant_keys]]\nkid = "test-only-2026-01-01-grant"\npublic_key = "x"\n' >> "$CFG"
printf '1.2.3.4 dev k5up src 1.2.3.1 uid 1000\n' > "$F/routeget"
printf '9: k5up@if2: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500 link-netns k5world\n    veth\n' > "$F/k5up"
o=$(FAKE_NETWORKS=none why)
row $([ "$o" = "root doesn't offer public: None" ]; echo $?) "flood.py: all set up but public: refused for that alone" "$o"
o=$(FAKE_NETWORKS=none,public why)
row $([ -z "$o" ]; echo $?) "flood.py: all set up: nothing in the way" "${o:-none}"
o=$(flock "$T/lock" bash -c "cd '$P' && FAKE_NETWORKS=none,public python3 -B -c 'import flood_asroot as f; print(f.why_not(\"h\"))'")
row $(grep -q 'another proof holds' <<<"$o"; echo $?) "flood.py: the lock held by another: refused" "$o"
o=$(cd "$P" && exec 9> "$T/lock" && flock -n 9 && FAKE_NETWORKS=none,public python3 -B -c 'import flood_asroot as f; print(f.why_not("h"))')
row $([ "$o" = '[]' ]; echo $?) "flood.py: the lock held by its caller on fd 9: its own" "$o"
rm -rf "$T/state"

# ── flood.py's VMs: the reader noted before it starts, released once root says so
o=$(cd "$P" && python3 -B - <<'PY' 2>&1
import flood as f
class V:
    def __init__(self, grant):
        self.key, self.ready, self.end, self.tries = 'k-g1', None, None, 0
    def job(self, *a, **k):
        self.noted = getattr(self, 'thread', None) is not None
        self.ready = {'up': True}
    def release(self):
        self.tries += 1
        if self.tries == 1:
            raise RuntimeError('not released: stopping')
f.rootplay.Vm, f.rootplay.make_grant, f.testpins.key = V, lambda *a, **k: {}, lambda r: None
f.sh = lambda c: 'inet 10.213.0.1/30'
v = f.vm([])
v.thread.join(5)
print('noted before it ran', v.noted)
try:
    f.release(v)
except RuntimeError:
    pass
print('released after a failed release', v.key in f.released)
f.release(v)
print('released after one that works', v.key in f.released, v.tries)
PY
)
row $(grep -qx 'noted before it ran True' <<<"$o" && grep -qx 'released after a failed release False' <<<"$o" && grep -qx 'released after one that works True 2' <<<"$o"; echo $?) "flood.py: a VM's reader is noted before it starts; a VM counts as released once its release works, and is tried again until then" "$(tr '\n' ';' <<<"$o")"

# ── run-all.sh cut off, and with a net-on that fails ────────────────────
fresh; printf 'table inet k2_host_fw\n' > "$F/tables"
A=(h "$T/img" 2026.01.01-1 k5up 203.0.113.10 203.0.113.0/24)
runall() { LOG=$T/run.log "$P/run-all.sh" "${A[@]}" > /dev/null 2>&1; }
# run-all.sh itself in the background, so the PID recorded is its own.
LOG=$T/run.log "$P/run-all.sh" "${A[@]}" > /dev/null 2>&1 & rp=$!
for _ in $(seq 300); do grep -q '^matrix: running' "$T/run.log" 2>/dev/null && break; sleep 0.1; done
echo '{"leases": {"a": {"key": "cc-g1", "account": "acct-k5c-test", "ws_key": "0123456789abcdef", "released": false}}}' > "$T/leases.json"
kill -TERM "$rp"; wait "$rp"; rc=$?
at() { grep -n -m1 -- "$1" "$T/run.log" | cut -d: -f1; }
a=$(at '^matrix: TERM') b=$(at '^#### clear') c=$(at "a VM the cut-off run left, cc-g1") d=$(at '^#### net-off') e=$(at '^#### unpin')
row $([ $rc = 1 ] && [ -n "$a" ] && [ -n "$e" ] && [ "$a" -lt "$b" ] && [ "$b" -lt "$c" ] && [ "$c" -lt "$d" ] && [ "$d" -lt "$e" ]; echo $?) "run-all on TERM: the rows end and release first, then clear releases what is left, then net-off, then unpin" "rc $rc; lines $a < $b < $c < $d < $e"
f=$(grep '^FAIL' "$T/run.log" | sort -u | tr '\n' ';')
row $([ "$f" = 'FAIL cut off;' ] && [ "$(sha "$CFG")" = "$own" ] && [ ! -e "$T/state" ] && grep -q '"released": true' "$T/leases.json"; echo $?) "and the box is back: no FAIL but the cut, jobs.toml byte for byte, no state or keys, the lease released" "FAIL lines: $f $(tail -n1 "$T/run.log")"
fresh; FAKE_MATRIX_RULE='table ip left { }' runall; rc=$?; sed -i '$d' "$F/ruleset"
f=$(grep '^FAIL' "$T/run.log" | tr '\n' ';')
row $([ $rc = 1 ] && [ "$f" = "FAIL the host's ruleset isn't the one noted at net-on (the difference above);FAIL net-off;" ] && [ "$(sha "$CFG")" = "$own" ]; echo $?) "run-all whose rows pass but whose put-back says FAIL: exit 1" "rc $rc; $f $(tail -n1 "$T/run.log")"
fresh; touch "$F/route-fails"; runall; rc=$?
row $([ $rc = 1 ] && [ "$(sha "$CFG")" = "$own" ] && [ ! -e "$T/state" ] && ! grep -q '^#### net-off' "$T/run.log" && grep -q '^#### unpin' "$T/run.log"; echo $?) "run-all whose net-on fails early: no net-off, unpin, jobs.toml byte for byte" "rc $rc; $(grep -E '^(FAIL|####)' "$T/run.log" | tr '\n' ';')"
fresh; mkdir -m 0700 "$T/state"; mkdir "$T/state/net"
runall; rc=$?
row $([ $rc = 1 ] && grep -q "net is left from another run" "$T/run.log" && [ "$(sha "$CFG")" = "$own" ] && ! grep -q '^#### config' "$T/run.log"; echo $?) "run-all with another run's network notes left: refused before it changes anything" "rc $rc; $(grep -m1 '^FAIL' "$T/run.log" | cut -c1-160)"
rm -rf "$T/state"

# ── live.sh and change-live.sh: refused, set up, put back ───────────────
mkdir -p "$T/tmp" "$T/modprobe.d"; printf '9: k5up@if2: <UP> mtu 1500 link-netns k5world\n    veth\n' > "$F/k5up"; printf '1.2.3.4 dev k5up src 1.2.3.1\n' > "$F/routeget"
LA=(h "$T/img" 2026.01.01-1 /bin/true k5up 203.0.113.10 203.0.113.0/24) CA=(h "$T/img" 2026.01.01-1 /bin/true "$T/k2-node")
live() { (export TMPDIR=$T/tmp LIVE_ONLY=${LIVE_ONLY-none}; "$P/live.sh" "${LA[@]}" > "$T/l.out" 2>&1); }
chg() { (export TMPDIR=$T/tmp ONLY=${ONLY-none}; "$P/change-live.sh" "${CA[@]}" > "$T/l.out" 2>&1); }
tmp() { ls -A "$T/tmp" | tr '\n' ' '; }
back() { [ "$(sha "$CFG")" = "$own" ] && [ ! -e "$T/state" ] && [ -z "$(tmp)" ]; }
for s in live chg; do
  fresh; exec 8> "$T/lock"; flock -n 8; $s; rc=$?; exec 8>&-
  row $([ $rc = 1 ] && grep -q '^FAIL refused: another proof' "$T/l.out" && back; echo $?) "$s: the proof lock held by another: refused, exit 1, no folder left, nothing changed" "rc $rc; left: $(tmp)"
  fresh; echo Y > "$T/sys/module/kvm_intel/parameters/nested"; $s; rc=$?; echo N > "$T/sys/module/kvm_intel/parameters/nested"
  row $([ $rc = 1 ] && grep -q 'nested virtualisation is on' "$T/l.out" && back; echo $?) "$s: refused by the box's checks: exit 1, no folder left, nothing changed" "rc $rc; left: $(tmp)"
  fresh; mv "$F/k5up" "$F/k5up.off"; $s; rc=$?; mv "$F/k5up.off" "$F/k5up"
  row $([ $rc = 1 ] && grep -q '^FAIL refused: .*k5up' "$T/l.out" && back; echo $?) "$s: no k5up into k5world: refused, exit 1, no folder left, nothing changed" "rc $rc; left: $(tmp)"
  fresh; touch "$F/route-fails"; $s; rc=$?
  row $([ $rc = 1 ] && grep -q '^FAIL net-on' "$T/l.out" && back; echo $?) "$s: net-on fails early: exit 1, and all put back" "rc $rc; $(grep -E '^(FAIL|==)' "$T/l.out" | tr '\n' ';') left: $(tmp)"
  fresh; FAKE_NETWORKS=none,public $s; rc=$?
  row $([ $rc = 0 ] && back; echo $?) "$s: set up with no section to run: exit 0, and all put back" "rc $rc; $(grep -E '^(FAIL|==)' "$T/l.out" | tr '\n' ';') left: $(tmp)"
done
fresh; : > "$T/modprobe.d/k5proof.conf"; FAKE_NETWORKS=none,public chg; rc=$?
row $([ $rc = 0 ] && [ ! -e "$T/modprobe.d/k5proof.conf" ] && grep -q '^systemctl start k2-node-admin' "$FAKE_LOG" && ! grep -q "with the proof's module rule there" "$FAKE_LOG"; echo $?) "change-live.sh: the proof's module rule is gone before root starts again" "rc $rc; $(grep -c "module rule there" "$FAKE_LOG") starts with it there"
fresh; touch "$F/node-swap"; FAKE_NETWORKS=none,public chg; rc=$?
row $([ $rc = 0 ] && [ "$(cat "$T/k2-node")" = node ] && back; echo $?) "change-live.sh: a k2-node changed under it is put back" "rc $rc; $(grep -E '^(FAIL|==)' "$T/l.out" | tr '\n' ';')"
fresh; touch "$F/install-fails"; FAKE_NETWORKS=none,public chg; rc=$?; rm -f "$F/node-swap" "$F/install-fails"
row $([ $rc = 1 ] && grep -q "^FAIL .*k2-node isn't put back as it was" "$T/l.out" && [ "$(sha "$CFG")" = "$own" ]; echo $?) "change-live.sh: a k2-node it can't put back: FAIL, exit 1" "rc $rc; $(grep -E '^(FAIL|==)' "$T/l.out" | tr '\n' ';')"
echo node > "$T/k2-node"
fresh; FAKE_NETWORKS=none,public FAKE_JOB_SECS=0.2 STARTS=4 LIVE_ONLY=starts live; rc=$?
row $(grep -q '^FAIL 4 starts and releases' "$T/l.out" && grep -q 'no journal cursor before the starts' "$T/l.out" && back; echo $?) "live.sh starts: with no journal cursor, no closing seen is a FAIL" "rc $rc; $(grep -A1 'starts and releases' "$T/l.out" | tr '\n' ';')"
fresh; FAKE_CURSOR=c1 FAKE_NETWORKS=none,public FAKE_JOB_SECS=0.2 STARTS=4 LIVE_ONLY=starts live; rc=$?
row $(grep -q '^ok   4 starts and releases' "$T/l.out" && grep -q '^ok   every one of them ran and was released' "$T/l.out" && back; echo $?) "live.sh starts: with a cursor, none closing is ok" "rc $rc; $(grep -E 'starts and releases|every one' "$T/l.out" | tr '\n' ';')"

# ── e2e/left.py: a unit list that fails is a FAIL ───────────────────────
cp -r "$here/e2e" "$P/"
gone() { (cd "$P" && python3 -B - <<'PY' 2>&1
import importlib.util, sys
s = importlib.util.spec_from_file_location('matrix', 'matrix.real.py')
m = importlib.util.module_from_spec(s)
sys.modules['matrix'] = m
s.loader.exec_module(m)
sys.path.insert(0, 'e2e')
import left
print('bad', left.gone())
PY
); }
fresh; o=$(gone)
row $(grep -q '^ok   no unit k5c-e2e: none' <<<"$o" && grep -qx 'bad 0' <<<"$o"; echo $?) "e2e/left.py gone: no unit listed is ok" "$(tr '\n' ';' <<<"$o")"
touch "$F/list-fails"; o=$(gone); rm -f "$F/list-fails"
row $(grep -q '^FAIL no unit k5c-e2e: systemctl list-units failed (1)' <<<"$o" && grep -qx 'bad 1' <<<"$o"; echo $?) "e2e/left.py gone: a unit list that fails is a FAIL, not none" "$(tr '\n' ';' <<<"$o")"

# ── unpin on its own, after a run cut off with the network on ───────────
fresh; "$P/setup.sh" config h > /dev/null 2>&1 && "$P/setup.sh" net-on k5up 203.0.113.10 > /dev/null 2>&1; pinned=$?
echo '{"leases": {"a": {"key": "dd-g1", "account": "acct-k5c-test", "ws_key": "0123456789abcdef", "released": false}}}' > "$T/leases.json"
o=$("$P/setup.sh" unpin h 2026.01.01-1 2>&1); rc=$?
r=$(grep -n -m1 'a VM the cut-off run left, dd-g1' <<<"$o" | cut -d: -f1) n=$(grep -n -m1 "is the one noted at net-on" <<<"$o" | cut -d: -f1)
row $([ $pinned = 0 ] && [ $rc = 0 ] && [ -n "$r" ] && [ -n "$n" ] && [ "$r" -lt "$n" ] && [ "$(sha "$CFG")" = "$own" ] && [ ! -e "$T/state" ]; echo $?) "unpin with the network left on: releases, then net-off, then the rest; jobs.toml byte for byte" "rc $rc; release at line $r, net-off at $n; $(grep '^FAIL' <<<"$o" | tr '\n' ';')"

# ── build-disks.py's tree takes no path that leads out ──────────────────
o=$(python3 -I - "$here/../build-disks.py" <<'PY' 2>&1
import ast, io, os, sys, tarfile
m = ast.parse(open(sys.argv[1]).read())
g = {'os': os, 'tarfile': tarfile, 'EPOCH': 0}
exec(compile(ast.Module([n for n in m.body if isinstance(n, ast.ClassDef) and n.name == 'Tree'], []), sys.argv[1], 'exec'), g)
def tar(*ms):
    b = io.BytesIO()
    with tarfile.open(fileobj=b, mode='w') as t:
        for name, kind, link in ms:
            i = tarfile.TarInfo(name)
            i.type, i.linkname = kind, link
            t.addfile(i, io.BytesIO(b'') if kind == tarfile.REGTYPE else None)
    b.seek(0)
    return tarfile.open(fileobj=b)
def refused(f):
    try:
        f()
    except ValueError:
        return 'refused'
    return 'TAKEN'
t = g['Tree']()
t.link('lib', 'usr/lib')
t.file('lib/x.so', b'x')
print('kept', sorted(t.n))
print('dotdot', refused(lambda: g['Tree']().file('usr/lib/../../etc/x', b'')))
print('member', refused(lambda: g['Tree']().add_tar(tar(('../evil', tarfile.REGTYPE, '')))))
print('link', refused(lambda: g['Tree']().add_tar(tar(('a', tarfile.SYMTYPE, '../../x'), ('a/b', tarfile.REGTYPE, '')))))
PY
)
row $(grep -qx "kept \['lib', 'usr/lib/x.so'\]" <<<"$o" && grep -qx 'dotdot refused' <<<"$o" && grep -qx 'member refused' <<<"$o" && grep -qx 'link refused' <<<"$o"; echo $?) "build-disks.py's tree: a name or a link out of it is refused; a link inside is followed" "$(tr '\n' ';' <<<"$o")"

# ── a finish stops only its own children that still run ────────────────
o=$(bash -c 'sleep 30 & a=$!; sleep 0.1 & b=$!; sleep 0.5; live=" $(jobs -p | tr "\n" " ") "; for p in $a $b; do [[ $live != *" $p "* ]] || { kill -TERM $p; echo "stopped $p"; }; done; wait; echo "a=$a b=$b"')
a=$(sed -n 's/.*a=\([0-9]*\).*/\1/p' <<<"$o") b=$(sed -n 's/.*b=\([0-9]*\) *$/\1/p' <<<"$o")
row $(grep -qx "stopped $a" <<<"$o" && ! grep -qx "stopped $b" <<<"$o"; echo $?) "jobs -p in a finish: the running child is stopped, the one that ended isn't touched" "$(tr '\n' ' ' <<<"$o")"

echo "== selftest: $bad"
exit $bad
