#!/usr/bin/env python3
"""left.py: svc.sh's checks. Root.

  left [SECS]   nothing of a VM left on the host (matrix.py's leftovers), waiting
                up to SECS for releases going on; one ok/FAIL line
  release       VMs of a stopped k5c-svc: VmStop and VmRelease for every lease
                not released whose account is one the service names (acct-...)
  gone          nothing of the service is left: unit, process, files, token
  ledger [RUN]  each run, its VM and its ledger rows, a JSON line a run
  vm kill RUN SIGNAL | vm stop RUN | vm squeeze RUN BYTES
                a signal to the VMM of a running run, a stop of its unit, or a
                memory limit under what it uses. Only a VM the service's own
                database names, and only the firecracker its unit runs
"""
import glob, json, os, pwd, signal, subprocess, sys, time
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(HERE))
import matrix, rootplay

CLIENT = 'k5compute'
ROOT, UNIT, TOKEN = '/opt/k5c-e2e', 'k5c-e2e', os.environ.get('TOKEN', '/opt/k5compute/e2e/token')


def by_hand(entry):
    """A firecracker another session runs by hand as the client's user
    (/opt/k5compute/guest-dev), not through root: not this service's."""
    f = entry.split()
    if f[0] != 'process':
        return False
    try:
        return os.stat(f'/proc/{f[-1]}').st_uid == pwd.getpwnam(CLIENT).pw_uid
    except (OSError, KeyError):
        return False


def left(secs='30'):
    t = time.time()
    while True:
        everything = matrix.leftovers()
        l = [x for x in everything if not by_hand(x)]
        if not l or time.time() - t >= float(secs):
            break
        time.sleep(0.25)
    other = [x for x in everything if by_hand(x)]
    note = f'; not counted, run by hand as {CLIENT}: {", ".join(other)}' if other else ''
    print('ok  ' if not l else 'FAIL', f'nothing left: {"; ".join(l) or "no unit, jail, quota, tap, table, process or lease"} ({time.time() - t:.1f}s){note}', flush=True)
    return bool(l)


def release():
    # No lease file: root has leased nothing here (matrix.leases).
    leases = matrix.leases()
    bad = 0
    for l in (l for l in leases.values() if not l.get('released')):
        # The service's accounts: acct_<hex> as root's acct-<hex>.
        if not l.get('account', '').startswith('acct-') or l.get('account') == 'acct-k5c-test':
            print(f'FAIL VM {l["key"]} is not the service\'s (account {l.get("account")!r}): left alone')
            bad += 1
            continue
        own = {'key': l['key'], 'account': l['account'], 'ws_key': l['ws_key']}
        rootplay.ask({'do': 'vm_stop', **own})
        t = time.time()
        while 'released' not in json.dumps(r := rootplay.ask({'do': 'vm_release', **own})) and time.time() - t < 120:
            time.sleep(0.5)
        ok = '"released"' in json.dumps(r)
        bad += not ok
        print('ok  ' if ok else 'FAIL', f'a VM the service left, {l["key"]}: {r.get("state")} after {time.time() - t:.1f}s')
    if not bad:
        print('ok   no VM of the service is left unreleased')
    return bad


def gone():
    bad = 0

    def row(ok, what, saw):
        nonlocal bad
        bad += not ok
        print('ok  ' if ok else 'FAIL', f'{what}: {saw}', flush=True)
    # A list that failed says nothing: that is a FAIL, not "none".
    u = subprocess.run(['systemctl', 'list-units', '--all', '--plain', '--no-legend', UNIT + '*'], capture_output=True, text=True)
    seen = u.stdout.strip() if u.returncode == 0 else f'systemctl list-units failed ({u.returncode}): {u.stderr.strip()}'
    row(u.returncode == 0 and not seen, f'no unit {UNIT}', seen or 'none')
    procs = []
    for p in glob.glob('/proc/[0-9]*/comm'):
        try:
            if open(p).read().strip() == 'k5c-svc':
                procs.append(p.split('/')[2])
        except OSError:
            pass
    row(not procs, 'no k5c-svc process', ', '.join(procs) or 'none')
    for f in (ROOT, TOKEN):
        row(not os.path.lexists(f), f'{f} is gone', 'gone' if not os.path.lexists(f) else 'STILL THERE')
    return bad


def runs(rid=None):
    """The service's records, read as its user (root would own the WAL's files)."""
    code = '''import json, sqlite3, sys
c = sqlite3.connect(sys.argv[1], timeout=20); c.row_factory = sqlite3.Row
c.execute("PRAGMA query_only = 1")
for r in c.execute("SELECT * FROM runs WHERE ?1 = '' OR id = ?1 ORDER BY n", (sys.argv[2],)).fetchall():
    rows = [dict(x) for x in c.execute("SELECT kind, at, ran_ms, billed_secs, cost_microusd, outcome, reason FROM ledger WHERE run_id = ? ORDER BY seq", (r["id"],))]
    print(json.dumps({k: r[k] for k in ("id", "state", "outcome", "reason", "created_at", "ready_at", "ended_at", "ran_ms", "billed_secs", "vm_key", "released")} | {"ledger": rows}))'''
    o = subprocess.run(['runuser', '-u', 'k2node', '--', 'python3', '-B', '-c', code, ROOT + '/data/k5c.sqlite', rid or ''], capture_output=True, text=True, check=True).stdout
    return [json.loads(l) for l in o.splitlines()]


def ledger(rid=None):
    for r in runs(rid):
        print(json.dumps(r))


def vm(verb, rid, arg=None):
    r = runs(rid)[0]
    if r['state'] not in ('starting', 'running') or not r['vm_key'] or r['released']:
        print(f'FAIL {rid} has no VM now: {r}')
        return True
    unit = f'k2vm-{r["vm_key"]}.service'
    pid = int(subprocess.check_output(['systemctl', 'show', '-P', 'MainPID', unit], text=True))
    comm = open(f'/proc/{pid}/comm').read().strip() if pid else None
    if comm != 'firecracker' or unit not in open(f'/proc/{pid}/cgroup').read():
        print(f'FAIL {unit}: pid {pid} is {comm!r}, not its VMM: left alone')
        return True
    if verb == 'kill':
        os.kill(pid, getattr(signal, 'SIG' + arg))
    elif verb == 'stop':
        subprocess.run(['systemctl', 'stop', unit], check=True)
    elif verb == 'squeeze':
        subprocess.run(['systemctl', 'set-property', '--runtime', unit, f'MemoryMax={arg}', 'MemorySwapMax=0'], check=True)
    print(f'ok   {verb} {arg or ""} {unit}, pid {pid} {comm}')
    return False


if __name__ == '__main__':
    f = {'left': left, 'release': release, 'gone': gone, 'ledger': ledger, 'vm': vm}[sys.argv[1]]
    sys.exit(1 if f(*sys.argv[2:]) else 0)
