#!/usr/bin/env python3
"""cases.py: k5c against k5c-svc on this box: the real flows, through the
real API, in real microVMs. As the client's user (not root), after
`svc.sh up`, with K5C_URL (http://127.0.0.1:PORT) and K5C_TOKEN_FILE set.
Root's side (the kill switch, a killed service, what is left) goes through
svc.sh with the box's sudo rule.

  cases.py [--only NAME,...] [--skip NAME,...] [--measure N]

Prints ok or FAIL a check; after every case, that no VM unit, jail, lease,
quota or process is left. Exits 1 on any FAIL."""
import argparse, hashlib, json, os, re, signal, socket, statistics, subprocess, sys, threading, time

K5C = os.environ.get('K5C', '/opt/k5compute/e2e/bin/k5c')
SVC = os.path.join(os.path.dirname(os.path.abspath(__file__)), 'svc.sh')
WORK = os.environ.get('WORK', '/opt/k5compute/e2e/work')
NET = os.environ.get('NET', 'none')  # each run's network; public needs setup.sh net-on
VM = ['--no-push', '--network', NET, '--size', 's']
ROWS, fails = [], []
START = {}


def report(ok, name, saw):
    if not ok:
        fails.append(name)
    print('ok  ' if ok else 'FAIL', f'{name}: {saw}', flush=True)


def row(f):
    ROWS.append((f.__name__, f))
    return f


def root(*a):
    """svc.sh as root, through the box's sudo rule."""
    r = subprocess.run(['sudo', '-n', '/usr/bin/systemd-run', '--scope', '-p', 'CPUWeight=100', '--quiet', '/bin/bash', SVC, *a], capture_output=True, text=True)
    return r.returncode, (r.stdout + r.stderr).strip()


def clean(name, secs='60'):
    rc, out = root('left', secs)
    report(rc == 0, f'{name}: nothing left', out.removeprefix('ok   ').removeprefix('FAIL '))


class K:
    """One k5c, its output read as it comes, with the time of each line."""

    def __init__(self, *args, cwd=None, env=None):
        self.args = args
        self.t0 = time.time()
        self.p = subprocess.Popen([K5C, *args], cwd=cwd or WORK, env={**os.environ, **(env or {})}, stdout=subprocess.PIPE, stderr=subprocess.PIPE, stdin=subprocess.DEVNULL)
        self.lines = []  # (secs since start, 'out'|'err', bytes)
        self.cv = threading.Condition()
        self.ts = [threading.Thread(target=self.read, args=(s, n), daemon=True) for s, n in ((self.p.stdout, 'out'), (self.p.stderr, 'err'))]
        for t in self.ts:
            t.start()

    def read(self, f, name):
        for l in iter(f.readline, b''):
            with self.cv:
                self.lines.append((time.time() - self.t0, name, l))
                self.cv.notify_all()

    def raw(self, stream):
        return b''.join(l for _, s, l in self.lines if s == stream)

    def text(self, stream):
        return self.raw(stream).decode(errors='replace')

    @property
    def out(self):
        return self.text('out')

    @property
    def err(self):
        return self.text('err')

    def first(self, stream='out'):
        return next((t for t, s, _ in self.lines if s == stream), None)

    def wait_for(self, text, stream='out', timeout=120):
        with self.cv:
            return self.cv.wait_for(lambda: text in self.text(stream) or self.p.poll() is not None and text not in self.text(stream) and not any(t.is_alive() for t in self.ts), timeout) and text in self.text(stream)

    def end(self, timeout=300):
        try:
            self.rc = self.p.wait(timeout)
        except subprocess.TimeoutExpired:
            self.p.kill()  # our own child, by its handle
            self.rc = self.p.wait()
            report(False, f'k5c {" ".join(self.args)}', f'still going after {timeout}s: killed')
        for t in self.ts:
            t.join(10)
        self.secs = time.time() - self.t0
        return self.rc

    @property
    def id(self):
        m = re.search(r'r_[0-9a-f]{16}', self.out + self.err)
        return m[0] if m else None

    def show(self):
        """k5c's own lines, for the log."""
        return ' | '.join(l.rstrip() for l in self.err.splitlines() if l.startswith('[k5c]'))


def k5c(*args, timeout=300, **kw):
    k = K(*args, **kw)
    k.end(timeout)
    return k


def get(rid):
    k = k5c('get', rid, '--json', timeout=30)
    try:
        return json.loads(k.out)
    except ValueError:
        return {'_rc': k.rc, '_err': k.err.strip()}


def short(r):
    return {k: r.get(k) for k in ('state', 'outcome', 'exit_code', 'signal', 'reason', 'billed_secs', 'queue_position') if k in r} | ({'_err': r['_err']} if '_err' in r else {})


def until(f, secs, every=0.25):
    t = time.time()
    while time.time() - t < secs:
        if v := f():
            return v
        time.sleep(every)
    return None


# ── The cases ─────────────────────────────────────────────────────────


@row
def echo():
    k = k5c('run', *VM, '--', 'echo', 'hi')
    r = get(k.id)
    report(k.rc == 0 and k.out == 'hi\n' and r.get('outcome') == 'exit', 'k5c run -- echo hi', f'exit {k.rc}, stdout {k.out!r}, {k.secs:.2f}s, {short(r)}; {k.show()}')
    report(r.get('billed_secs') == 60 and r.get('ready_at') is not None, 'echo hi is billed the 60 s minimum, from ready', short(r) | {'created_at': r.get('created_at'), 'ready_at': r.get('ready_at'), 'ended_at': r.get('ended_at')})
    k = k5c('run', '--no-push', '--size', 's', '--', 'curl', '-sS', '-m', '20', '-o', '/dev/null', '-w', '%{http_code}\\n', 'https://example.com/')
    if NET == 'public':
        report(k.rc == 0 and k.out == '200\n', 'the default network is public: a web page from outside', f'exit {k.rc}, {k.out!r} {k.err.strip()!r}')
    else:
        report(k.rc == 125 and ('not_ready' in k.err or 'network' in k.err), 'the default network (public), which this host has not: refused', f'exit {k.rc}: {k.err.strip()}')
    k = k5c('run', '--no-push', '--network', NET, '--size', 'l', '--', 'echo', 'hi')
    report(k.rc == 125 and 'size_too_big' in k.err, 'size l, which never fits here: refused', f'exit {k.rc}: {k.err.strip()}')
    clean('echo')


def git(*a, cwd):
    subprocess.run(['git', '-c', 'user.email=e2e@example.invalid', '-c', 'user.name=e2e', *a], cwd=cwd, check=True, capture_output=True)


def put(d, files):
    for n, b in files.items():
        p = os.path.join(d, n)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, 'w') as f:
            f.write(b)


@row
def push():
    d = os.path.join(WORK, 'repo')
    subprocess.run(['rm', '-rf', d], check=True)
    os.makedirs(d)
    git('init', '-q', '-b', 'main', cwd=d)
    put(d, {
        'Cargo.toml': '[package]\nname = "tiny"\nversion = "0.1.0"\nedition = "2021"\n\n[lib]\npath = "src/lib.rs"\n',
        'src/lib.rs': 'pub fn add(a: u32, b: u32) -> u32 { a + b }\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn adds() { assert_eq!(super::add(2, 3), 5); }\n}\n',
        'package.json': '{"name": "tiny", "version": "1.0.0", "private": true, "scripts": {"test": "node test.js"}}\n',
        'test.js': 'const assert = require("assert");\nassert.strictEqual(2 + 3, 5);\nconsole.log("npm-test-ok");\n',
        '.gitignore': '/target\nsecret.txt\nbuild.log\n',
    })
    git('add', '-A', cwd=d)
    git('commit', '-q', '-m', 'tiny', cwd=d)
    put(d, {'secret.txt': 'ignored: must stay here\n', 'build.log': 'ignored too\n', 'notes.txt': 'untracked, not ignored: goes\n'})
    script = 'set -e; ls -A | tr "\\n" " "; echo; test ! -e secret.txt; test ! -e build.log; test -e notes.txt; echo files-ok; cargo test --offline 2>&1; npm test 2>&1'
    k = k5c('run', '--network', NET, '--size', 's', '--timeout', '10m', '--', 'bash', '-c', script, cwd=d, timeout=900)
    r = get(k.id)
    report(k.rc == 0 and 'files-ok' in k.out, 'a pushed git folder: tracked and untracked files, not the ignored ones', f'exit {k.rc}: {k.out.splitlines()[0] if k.out else k.err.strip()!r}')
    report('test result: ok. 1 passed' in k.out, 'cargo test of a tiny crate, in the VM', next((l for l in k.out.splitlines() if 'test result' in l), k.out[-400:]))
    report('npm-test-ok' in k.out, 'npm test of a tiny package, in the VM', f'{short(r)}, {k.secs:.1f}s; {k.show()}')
    k = k5c('run', '--network', NET, '--size', 's', '--', 'pwd', cwd=os.path.join(d, 'src'))
    report(k.rc == 0 and k.out.rstrip().endswith('/src'), 'the command starts in the folder k5c ran from, below the top', f'exit {k.rc}, pwd {k.out.strip()!r}')
    git('rm', '-q', 'test.js', cwd=d)
    put(d, {'test.js': 'process.exit(3)\n'})
    k = k5c('run', '--network', NET, '--size', 's', '--', 'npm', 'test', '--silent', cwd=d)
    report(k.rc == 3, 'a failing npm test: its code comes back', f'exit {k.rc}; {k.show()}')
    clean('push')


@row
def exits():
    for argv, want, out, err in [(['false'], 1, '', ''), (['sh', '-c', 'exit 3'], 3, '', ''), (['sh', '-c', 'kill -TERM $$'], 143, '', ''),
                                 (['sh', '-c', 'echo out; echo err >&2; printf no-newline >&2; exit 7'], 7, 'out\n', 'err\nno-newline\n')]:
        k = k5c('run', *VM, '--', *argv)
        # The job's stderr, less k5c's own lines (which start a line).
        e = ''.join(l for l in k.err.splitlines(keepends=True) if not l.startswith('[k5c]'))
        r = get(k.id)
        report(k.rc == want and k.out == out and e == err and r.get('exit_code') in (want, None), f'exit {want} passes through: {" ".join(argv)}', f'exit {k.rc}, stdout {k.out!r}, stderr {k.err.strip()!r}, {short(r)}')
    k = k5c('run', *VM, '--env', 'FOO=bar', '--env', 'SPACEY=a b=c', '--', 'sh', '-c', 'printf "%s|%s" "$FOO" "$SPACEY"')
    report(k.rc == 0 and k.out == 'bar|a b=c', '--env reaches the command', f'exit {k.rc}, stdout {k.out!r}')
    k = k5c('run', *VM, '--', 'sh', '-c', 'head -c 5000000 /dev/urandom > "$TMPDIR/x"; sha256sum < "$TMPDIR/x" >&2; cat "$TMPDIR/x"')
    got = hashlib.sha256(k.raw('out')).hexdigest()
    report(k.rc == 0 and got in k.err and len(k.raw('out')) == 5000000, '5 MB of random bytes on stdout come through byte for byte', f'exit {k.rc}, {len(k.raw("out"))} bytes, sha256 here {got[:16]}…, in the VM {"the same" if got in k.err else k.err[:200]!r}')
    clean('exits')


@row
def timeout():
    k = k5c('run', *VM, '--timeout', '5s', '--', 'sleep', '120', timeout=120)
    r = get(k.id)
    report(k.rc == 124 and r.get('outcome') == 'timeout' and k.secs < 40, 'a 5 s timeout: exit 124', f'exit {k.rc} after {k.secs:.1f}s, {short(r)}; {k.show()}')
    clean('timeout')


@row
def cancel():
    k = K('run', *VM, '--', 'sh', '-c', 'echo started; sleep 300')
    up = k.wait_for('started\n')
    t = time.time()
    k.p.send_signal(signal.SIGINT)  # our own child
    k.end(60)
    r = get(k.id)
    report(up and k.rc == 130 and r.get('outcome') == 'cancelled', 'Ctrl-C cancels the run: exit 130', f'exit {k.rc} {time.time() - t:.1f}s after the Ctrl-C, {short(r)}; {k.show()}')
    clean('cancel')


@row
def oom():
    k = k5c('run', *VM, '--', 'perl', '-e', 'my @a; while(1){push @a, "x" x 10000000}', timeout=180)
    r = get(k.id)
    report(k.rc == 137 and r.get('outcome') == 'oom', 'out of memory at size s: exit 137', f'exit {k.rc} after {k.secs:.1f}s, {short(r)}; {k.show()}')
    clean('oom')


@row
def queue():
    """5 runs, room for 3: 2 wait, and at most 3 VMs ever run at once."""
    ids, seen, most = [], {}, [0]
    for i in range(5):
        k = k5c('run', *VM, '--detach', '--label', f'queue-{i}', '--', 'sh', '-c', f'sleep 15; echo done-{i}', timeout=60)
        ids.append(k.out.strip())
    report(all(re.fullmatch(r'r_[0-9a-f]{16}', x) for x in ids), '5 runs asked for, detached', ' '.join(ids))
    stop = threading.Event()

    def watch():
        while not stop.is_set():
            k = k5c('list', '--json', timeout=30)
            try:
                rs = [r for r in json.loads(k.out)['runs'] if r['id'] in ids]
            except (ValueError, KeyError):
                continue
            n = sum(r['state'] in ('starting', 'running') for r in rs)
            most[0] = max(most[0], n)
            for r in rs:
                if r.get('queue_position'):
                    seen[r['id']] = max(seen.get(r['id'], 0), r['queue_position'])
            time.sleep(0.5)
    w = threading.Thread(target=watch, daemon=True)
    w.start()
    k = k5c('wait', *ids, timeout=300)
    stop.set()
    w.join(30)
    rs = [get(x) for x in ids]
    report(k.rc == 0 and all(r.get('outcome') == 'exit' and r.get('exit_code') == 0 for r in rs), 'k5c wait: all 5 end with 0', f'exit {k.rc} after {k.secs:.1f}s; {k.err.strip()!r}')
    # From the service's own times: how many were between ready and end at once.
    ev = sorted([(r['ready_at'], 1) for r in rs] + [(r['ended_at'], -1) for r in rs])
    n = top = 0
    for _, d in ev:
        n += d
        top = max(top, n)
    report(len(seen) >= 2 and most[0] <= 3 and top <= 3, 'room for 3: the 4th and 5th wait in the queue', f'queue positions seen {seen}; at most {most[0]} starting or running at once in k5c list, {top} by ready_at/ended_at')
    for x in ids:
        o = k5c('logs', x, timeout=30)
        if o.out != f'done-{ids.index(x)}\n':
            report(False, f'k5c logs {x}', repr(o.out))
    clean('queue')


def fill(n, secs, label):
    """n detached runs of `sleep secs`: their ids."""
    ids = []
    for i in range(n):
        k = k5c('run', *VM, '--detach', '--label', f'{label}-{i}', '--', 'sleep', str(secs), timeout=60)
        ids.append(k.out.strip())
    until(lambda: all(get(x).get('state') == 'running' for x in ids), 60)
    return ids


@row
def queue_cancel():
    """Ctrl-C, and k5c cancel, of a run that waits in the queue."""
    ids = fill(3, 20, 'busy')
    k = K('run', *VM, '--', 'echo', 'never')
    queued = k.wait_for('queued: number', stream='err', timeout=30)
    k.p.send_signal(signal.SIGINT)  # our own child
    k.end(30)
    r = get(k.id)
    report(queued and k.rc == 130 and r.get('outcome') == 'cancelled' and r.get('ready_at') is None and r.get('billed_secs') == 0 and k.out == '', 'Ctrl-C of a run that waits: cancelled, never started, not billed', f'exit {k.rc}, {short(r)}; {k.show()}')
    d = k5c('run', *VM, '--detach', '--', 'echo', 'never', timeout=60).out.strip()
    c = k5c('cancel', d, timeout=30)
    r = get(d)
    report(c.rc == 0 and r.get('outcome') == 'cancelled' and r.get('billed_secs') == 0, 'k5c cancel of a queued run', f'exit {c.rc}: {c.err.strip()!r}, {short(r)}')
    w = k5c('wait', *ids, timeout=120)
    report(w.rc == 0, 'the 3 running ones end as they would', w.err.strip().replace('\n', ' | '))
    clean('queue_cancel')


@row
def close_holds():
    """close (not --now): what runs goes on, what waits stays queued, open starts it."""
    ids = fill(3, 15, 'hold')
    q = k5c('run', *VM, '--detach', '--', 'echo', 'held', timeout=60).out.strip()
    rc, a = root('admin', 'close')
    w = k5c('wait', *ids, timeout=120)
    time.sleep(5)
    r = get(q)
    report(rc == 0 and w.rc == 0 and r.get('state') == 'queued', 'close: the running runs end with 0, the queued one waits', f'wait exit {w.rc}; the queued one 5 s later: {short(r)}')
    k = k5c('run', *VM, '--', 'echo', 'hi', timeout=60)
    report(k.rc == 125 and 'closed' in k.err, 'close: a new run is refused', k.err.strip().replace('\n', ' | '))
    rc, a = root('admin', 'open')
    f = k5c('logs', q, '--follow', timeout=60)
    report(rc == 0 and f.rc == 0 and f.out == 'held\n', 'open: the held run starts and ends', f'exit {f.rc}, {f.out!r}')
    clean('close_holds')


@row
def restart_queued():
    """kill -9 with 3 running and 1 waiting: all 4 end failed, every VM released."""
    ids = fill(3, 120, 'kill')
    ids.append(k5c('run', *VM, '--detach', '--', 'echo', 'waits', timeout=60).out.strip())
    st = get(ids[-1]).get('state')
    rc, a = root('kill9')
    time.sleep(2)
    rc2, b = root('start')
    rs = [until(lambda: (x := get(i)).get('state') == 'ended' and x, 30) or {} for i in ids]
    report(rc == 0 and rc2 == 0 and st == 'queued' and all(r.get('outcome') == 'failed' and r.get('reason') == 'service_restarted' and r.get('billed_secs') == 0 for r in rs),
           'kill -9 with 3 running and 1 queued, then start: all 4 failed, service_restarted, unbilled', '; '.join(str(short(r)) for r in rs))
    clean('restart_queued')
    rc, a = root('admin', 'status')
    report('VMs not released: 0' in a, 'the service holds no VM', a.replace('\n', ' | '))


@row
def edges():
    k = k5c('run', *VM, '--', 'no-such-command-here')
    r = get(k.id)
    report(k.rc in (125, 127) and r.get('state') == 'ended', 'a command that isn\'t there', f'exit {k.rc}, {short(r)}, message {r.get("message")!r}; {k.err.strip()!r}')
    k = k5c('run', *VM, '--', 'sh', '-c', '(sleep 30 &); echo done', timeout=120)
    r = get(k.id)
    report(k.rc == 0 and k.out == 'done\n', 'a command that leaves a child holding stdout', f'exit {k.rc} after {k.secs:.1f}s, {k.out!r}, {short(r)}')
    k = k5c('run', *VM, '--', 'sh', '-c', "head -c 70000000 /dev/zero | tr '\\0' a; echo; echo after-the-cap >&2", timeout=300)
    n = len(k.raw('out'))
    report(k.rc == 0 and 60 << 20 < n <= 64 << 20 and 'after-the-cap' not in k.err and '\n[k5c] the output was cut at the log limit' in k.err and '[k5c] [k5c]' not in k.err, '70 MB of output, over the 64 MiB log cap: cut once, and said once', f'exit {k.rc} after {k.secs:.1f}s, {n} bytes on stdout; k5c\'s lines and the cut: {[l for l in k.err.splitlines() if "after-the-cap" not in l]}')
    d = os.path.join(WORK, 'big')
    subprocess.run(['rm', '-rf', d], check=True)
    os.makedirs(d)
    with open(os.path.join(d, 'big.bin'), 'wb') as f:
        f.write(os.urandom(200 << 20))
    with open(os.path.join(d, 'big.bin'), 'rb') as f:
        h = hashlib.sha256(f.read()).hexdigest()
    k = k5c('run', '--network', NET, '--size', 's', '--', 'sha256sum', 'big.bin', cwd=d, timeout=600)
    push = next((t for t, st, l in k.lines if st == 'out'), None)
    report(k.rc == 0 and h in k.out, 'a 200 MiB folder pushed (no git): the same bytes in the VM', f'exit {k.rc}, {k.secs:.1f}s to the end ({push and f"{push:.1f}s to the hash"}), {k.show()}')
    subprocess.run(['rm', '-rf', d], check=True)
    k = K('run', *VM, '--', 'sh', '-c', 'trap "" INT TERM; echo started; sleep 300')
    k.wait_for('started\n')
    k.p.send_signal(signal.SIGINT)
    time.sleep(0.5)
    k.p.send_signal(signal.SIGINT)
    k.end(30)
    r = until(lambda: (x := get(k.id)).get('state') == 'ended' and x, 60) or {}
    report(k.rc == 130 and k.secs < 10 and r.get('outcome') == 'cancelled', 'Ctrl-C twice: k5c leaves at once, the run is still cancelled', f'exit {k.rc} after {k.secs:.1f}s; the run {short(r)}; {k.show()}')
    clean('edges')


# ── How a VM's end is billed ──────────────────────────────────────────

# In the VM (the job is root there): PID 1's live stream to the host.
STREAM = '''
import ctypes, json, os, socket, struct, sys, time
libc = ctypes.CDLL(None, use_errno=True)
def stream():
    p = libc.syscall(434, 1, 0)
    for fd in range(3, 64):
        g = libc.syscall(438, p, fd, 0)
        if g < 0: continue
        try:
            s = socket.socket(fileno=g)
            if s.family == socket.AF_VSOCK: return s
            s.detach()
        except OSError: pass
        os.close(g)
    sys.exit('no stream')
def send(kind, b): stream().sendall(struct.pack('>IB', len(b), kind) + b)
def freeze():
    libc.ptrace.argtypes = [ctypes.c_long] * 4
    for t in map(int, os.listdir('/proc/1/task')):
        for r in (0x4206, 0x4207):  # SEIZE, INTERRUPT
            if libc.ptrace(r, t, 0, 0): sys.exit(f'freeze {t}: {os.strerror(ctypes.get_errno())}')
'''


def record(rid):
    rc, out = root('ledger', rid)
    try:
        return json.loads(out)
    except ValueError:
        return {'ledger': [], '_err': out}


def ended(name, k, outcome, reason, billed, rc=125, secs=60, rid=None):
    """One run's end, everywhere it is told: k5c's exit code, the run's record,
    its ledger rows. `billed`: is it? Then `secs` at least, a few more at most."""
    rid = rid or k.id
    r = until(lambda: (x := get(rid)).get('state') == 'ended' and x, 60) or get(rid)
    d = record(rid)
    rows = d['ledger']
    e = next((x for x in rows if x['kind'] == 'end'), {})
    want = secs if billed else 0
    good = lambda x: want <= x.get('billed_secs', -1) <= want + (4 if billed and want > 60 else 0)
    ok = (k is None or k.rc == rc) and r.get('outcome') == outcome and r.get('reason') == reason and good(r) \
        and [x['kind'] for x in rows] == ['start', 'end'] and good(e) and (e.get('outcome'), e.get('reason')) == (outcome, reason) and e.get('billed_secs') == r.get('billed_secs')
    said = f'k5c exit {k.rc}; ' if k else ''
    report(ok, name, f'{said}{short(r)}, message {r.get("message")!r}; ledger: {len(rows)} rows, end {({x: e.get(x) for x in ("ran_ms", "billed_secs", "outcome", "reason")})}; {k.show() if k else ""}')
    return r


def going(script='echo started; sleep 300', *flags):
    k = K('run', *VM, *flags, '--', 'bash', '-c', script)
    if not k.wait_for('started\n', timeout=60):
        report(False, 'a run to act on', f'{k.out!r} {k.err!r}')
    return k


@row
def host_ends():
    """The host ends a VM under its run: free, whichever way."""
    # With its PID 1 frozen a guest doesn't power off when its stream closes:
    # its unit takes the whole stop limit to go.
    frozen = ['python3', '-u', '-c', STREAM + 's = stream()\nfreeze()\nsend(0x42, b"\\x01started\\n")\ntime.sleep(300)']
    for name, argv, how in (('SIGKILL', None, ['kill', 'KILL']), ('a stop of its unit', None, ['stop']), ('a stop of its unit, and the guest doesn\'t go', frozen, ['stop'])):
        k = going() if argv is None else K('run', *VM, '--', *argv)
        up = k.wait_for('started\n', timeout=60)
        rc, a = root('vm', how[0], k.id, *how[1:])
        k.end(60)
        report(up and rc == 0, f'on the host: {name}', a)
        ended(f'the VM ended by the host, {name}: free', k, 'failed', 'host_fault', False)
        clean(f'host, {name}')


@row
def vmm_ends():
    """Ends of the VM's process that a guest can work toward: billed."""
    k = going('echo started; sleep 3; head -c 1500M /dev/zero | tail; sleep 300')
    rc, a = root('vm', 'squeeze', k.id, '400M')
    k.end(90)
    report(rc == 0, 'on the host: a memory limit under what the VM uses', a)
    ended('the VM killed for the memory it uses: billed', k, 'failed', 'vm_out_of_memory', True)
    clean('vm out of memory')
    k = going()
    rc, a = root('vm', 'kill', k.id, 'SEGV')
    k.end(60)
    report(rc == 0, 'on the host: SIGSEGV, as a crash of the VMM', a)
    ended('the VMM crashed: billed', k, 'failed', 'vm_crashed', True)
    clean('vm crashed')


@row
def guest_ends():
    """The guest ends its own VM or its stream, or says why itself: billed."""
    k = k5c('run', *VM, '--', 'perl', '-e', 'my @a; while(1){push @a, "x" x 10000000}', timeout=180)
    ended('the command runs out of memory in the VM: billed', k, 'oom', None, True, rc=137)
    for what, script, secs in (('reboots itself', 'echo b > /proc/sysrq-trigger', 60), ('powers off', 'echo o > /proc/sysrq-trigger', 60), ('panics', 'echo c > /proc/sysrq-trigger', 60),
                               ('powers off after 65 s', 'sleep 65; echo o > /proc/sysrq-trigger', 65)):
        k = k5c('run', *VM, '--', 'bash', '-c', f'{script}; sleep 300', timeout=180)
        ended(f'the guest {what}: billed', k, 'failed', 'guest_lost', True, secs=secs)
        clean(f'guest {what}')
    py = lambda code: k5c('run', *VM, '--', 'python3', '-c', STREAM + code, timeout=120)
    k = py('import socket as s\nstream().shutdown(s.SHUT_RDWR)\ntime.sleep(300)')
    ended('the guest closes its stream: billed', k, 'failed', 'guest_lost', True)
    clean('stream closed')
    t = time.strftime('%F %T', time.localtime(time.time() - 1))
    k = py('s = stream()\nfreeze()\ns.shutdown(2)\ntime.sleep(300)')
    r = ended('the guest closes its stream and stays up (PID 1 frozen): billed', k, 'failed', 'guest_lost', True)
    j = [l for l in root('journal')[1].splitlines() if r.get('id', '-') in l and 'root didn' in l]
    report(bool(j) and 'still ran' in j[0], 'its VM was still up when root was last asked', j[0].split(': ', 1)[-1] if j else 'no such line in the service\'s log')
    clean('stream closed, guest up')
    for code in ('host_fault', 'service_closed', 'internal'):
        k = py(f'send(0x49, json.dumps(dict(code={code!r}, message="not me")).encode())\ntime.sleep(300)')
        ended(f'the guest gives {code} as its reason: guest_fail, billed', k, 'failed', 'guest_fail', True)
    clean('a reason of the service\'s')
    k = py('stream().sendall(os.urandom(65536))\ntime.sleep(300)')
    r = get(k.id)
    ended('the guest writes garbage: billed', k, 'failed', r.get('reason') if r.get('reason') in ('guest_protocol', 'guest_lost') else 'guest_protocol', True)
    clean('garbage')


@row
def frozen_timeout():
    """A guest that can't keep its own time limit (its PID 1 frozen): the service ends it, billed for its whole time."""
    k = K('run', *VM, '--timeout', '60s', '--', 'python3', '-u', '-c', STREAM + 's = stream()\nfreeze()\nsend(0x42, b"\\x01started\\n")\ntime.sleep(300)')
    up = k.wait_for('started\n', timeout=60)
    k.end(150)
    report(up and 60 <= k.secs < 100, 'the service ends it soon after its 60 s, before root\'s own limit', f'{k.secs:.1f}s')
    ended('the time limit of a guest with its PID 1 frozen: timeout, billed 60 s', k, 'timeout', None, True, rc=124)
    clean('time limit, PID 1 frozen')


@row
def root_stops():
    """Root's executor stopped under a run: the run goes on, and its end is told right."""
    k = going('echo started; sleep 12; echo finished')
    rc, a = root('root', 'stop')
    k.end(90)
    ended('root stopped during a run: it ends as it would', k, 'exit', None, True, rc=0)
    report(rc == 0 and k.out == 'started\nfinished\n', 'its output', f'{k.out!r}; {a}')
    clean('root stopped')
    k = going()
    rid = k.id
    rc, a = root('vm', 'kill', rid, 'KILL') if root('root', 'stop')[0] == 0 else (1, 'root not stopped')
    k.end(60)
    ended('root stopped, then the VM killed by the host: free', k, 'failed', 'host_fault', False)
    clean('root stopped, VM killed')


COUNT = 'for i in $(seq 1 20); do echo line $i; sleep 1; done'
WANT = ''.join(f'line {i}\n' for i in range(1, 21))


class Proxy(threading.Thread):
    """A TCP hop in front of the service whose connections can be cut."""

    def __init__(self, to):
        super().__init__(daemon=True)
        self.to, self.conns, self.lock = to, [], threading.Lock()
        self.s = socket.create_server(('127.0.0.1', 0))
        self.port = self.s.getsockname()[1]

    def run(self):
        while True:
            try:
                c, _ = self.s.accept()
            except OSError:
                return
            u = socket.create_connection(self.to)
            with self.lock:
                self.conns.append((c, u))
            for a, b in ((c, u), (u, c)):
                threading.Thread(target=self.pump, args=(a, b), daemon=True).start()

    @staticmethod
    def pump(a, b):
        try:
            while d := a.recv(65536):
                b.sendall(d)
        except OSError:
            pass
        for x in (a, b):
            try:
                x.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass

    def cut_all(self):
        with self.lock:
            cs, self.conns = self.conns, []
        for c, u in cs:
            for x in (c, u):
                try:
                    x.shutdown(socket.SHUT_RDWR)
                    x.close()
                except OSError:
                    pass
        return len(cs)


@row
def follow():
    # k5c killed mid-stream: the run goes on, and logs --follow has it all.
    k = K('run', *VM, '--', 'sh', '-c', COUNT)
    up = k.wait_for('line 4\n')
    rid = k.id
    k.p.kill()  # SIGKILL, our own child
    k.end(30)
    f = k5c('logs', rid, '--follow', timeout=120)
    report(up and f.rc == 0 and f.out == WANT, 'k5c run killed with SIGKILL at line 4; k5c logs --follow then', f'killed k5c exit {k.rc}; logs exit {f.rc}, {len(f.out.splitlines())} lines, all in order: {f.out == WANT}; {f.show()}')
    # The connection cut under k5c run: it goes on from its offset.
    url = os.environ['K5C_URL']
    m = re.fullmatch(r'http://127\.0\.0\.1:(\d+)', url)
    p = Proxy(('127.0.0.1', int(m[1])))
    p.start()
    k = K('run', *VM, '--', 'sh', '-c', COUNT, env={'K5C_URL': f'http://127.0.0.1:{p.port}'})
    up = k.wait_for('line 6\n')
    n = p.cut_all()
    up2 = k.wait_for('line 12\n')
    n += p.cut_all()
    k.end(120)
    report(up and up2 and k.rc == 0 and k.out == WANT, 'k5c run, its connection cut twice mid-stream: it goes on from the last offset', f'{n} connections cut; exit {k.rc}, {len(k.out.splitlines())} lines, each once and in order: {k.out == WANT}; {k.show()}')
    clean('follow')


@row
def usage():
    k = k5c('run', *VM, '--', 'sleep', '65', timeout=200)
    r = get(k.id)
    ran = (r.get('ended_at') or 0) - (r.get('ready_at') or 0)
    report(k.rc == 0 and 65 <= r.get('billed_secs', 0) <= 67 and abs(r['billed_secs'] - ran) <= 1, 'sleep 65 is billed its seconds from ready, rounded up', f'{short(r)}, ended_at - ready_at {ran}s')
    # From the service itself: k5c list ends after the newest 50.
    rs = [json.loads(l) for l in root('ledger')[1].splitlines()]
    month = time.strftime('%Y-%m', time.gmtime())
    # This run of cases.py's own: the ledger may hold older ones.
    mine = [x for x in rs if x['state'] == 'ended' and x['created_at'] >= START['t'] and time.strftime('%Y-%m', time.gmtime(x['ended_at'])) == month]
    bad = [short(x) | {'id': x['id']} for x in mine if (x['billed_secs'] and x['billed_secs'] < 60) or (x['reason'] in ('host_fault', 'service_closed', 'service_restarted', 'internal') and x['outcome'] == 'failed' and x['billed_secs']) or (x['ready_at'] is None and x['billed_secs'])]
    report(not bad, 'every billed run is at least 60 s; an end of the host\'s or the service\'s, or a run never ready, costs nothing', f'{len(mine)} ended runs; wrong: {bad or "none"}')
    u = k5c('usage', '--json', timeout=30)
    uj = json.loads(u.out)
    want = sum(x['billed_secs'] for x in mine)
    nb = sum(1 for x in mine if x['billed_secs'])
    was = START['usage']
    grew = {'s': uj['billed_secs']['s'] - was['billed_secs']['s'], 'runs': uj['runs'] - was['runs']}
    report(u.rc == 0 and grew == {'s': want, 'runs': nb}, 'k5c usage is the ledger: it grew by the sum of these runs\' billed seconds', f'usage {uj}, at the start {was}; grew {grew}; the runs say s {want} over {nb} billed runs ({len(mine)} of the service\'s {len(rs)} are this cases.py\'s)')
    rc, a = root('admin', 'usage')
    report(rc == 0 and f"s {uj['billed_secs']['s']} " in a and f"runs {uj['runs']} " in a, 'the admin usage agrees', a)
    print(f'     k5c usage: {u.err.strip() or u.out.strip()}', flush=True)
    clean('usage')


@row
def killswitch():
    k = K('run', *VM, '--', 'sh', '-c', 'echo started; sleep 120')
    up = k.wait_for('started\n')
    t = time.time()
    rc, a = root('admin', 'close', '--now')
    k.end(90)
    r = get(k.id)
    report(up and rc == 0 and k.rc == 125 and r.get('outcome') == 'failed' and r.get('reason') == 'service_closed' and r.get('billed_secs') == 0,
           'close --now with a run going: it stops, failed, not billed', f'k5c exit {k.rc} {time.time() - t:.1f}s after the close, {short(r)}; {k.show()}; admin: {a!r}')
    ended('close --now: free in the ledger', k, 'failed', 'service_closed', False)
    clean('killswitch, closed now')
    k = k5c('run', *VM, '--', 'echo', 'hi', timeout=60)
    report(k.rc == 125 and 'closed' in k.err, 'a run while closed: refused', f'exit {k.rc}: {k.err.strip()}')
    rc, a = root('admin', 'open')
    k = k5c('run', *VM, '--', 'echo', 'hi')
    report(rc == 0 and k.rc == 0 and k.out == 'hi\n', 'open again: echo hi runs', f'exit {k.rc}, {k.out!r}; admin: {a!r}')
    clean('killswitch')


@row
def restart():
    k = k5c('run', *VM, '--detach', '--', 'sh', '-c', 'echo started; sleep 120', timeout=60)
    rid = k.out.strip()
    running = until(lambda: get(rid).get('state') == 'running', 60)
    w = K('logs', rid, '--follow')
    w.wait_for('started\n', timeout=60)
    time.sleep(12)
    rc, a = root('kill9')
    report(running and rc == 0, 'kill -9 the service with a run going', a)
    g = k5c('get', rid, timeout=30)
    report(g.rc == 125, 'k5c get while the service is down: 125', g.err.strip())
    time.sleep(3)
    rc, a = root('start')
    report(rc == 0, 'the service started again', a)
    r = until(lambda: (x := get(rid)).get('state') == 'ended' and x, 30) or {}
    report(r.get('outcome') == 'failed' and r.get('reason') == 'service_restarted' and r.get('billed_secs') == 0, 'the run ends failed, service_restarted, unbilled', short(r))
    ended('the restart: free in the ledger, closed at its start', None, 'failed', 'service_restarted', False, rid=rid)
    ms = record(rid)['ledger'][-1].get('ran_ms') or 0
    report(5000 <= ms <= 15000, 'its time in the ledger: up to its last sign of life, within 10 s of the kill', f'{ms} ms of about 12000')
    w.end(120)
    report(w.rc == 125 and w.out == 'started\n', 'k5c logs --follow across the kill: it waits, then ends with the run (125)', f'exit {w.rc} after {w.secs:.1f}s, stdout {w.out!r}; {w.show()}')
    clean('restart')
    rc, a = root('admin', 'status')
    report(rc == 0 and 'VMs not released: 0' in a, 'the service: no VM it holds', a.replace('\n', ' | '))
    k = k5c('run', *VM, '--', 'echo', 'hi')
    report(k.rc == 0 and k.out == 'hi\n', 'after the restart, echo hi runs', f'exit {k.rc}; {k.show()}')
    clean('after restart')


@row
def books():
    """Every run of this cases.py: a start and an end in the ledger if it was
    ready, with what its record says, and no row if it never was."""
    rc, out = root('ledger')
    rs = [r for r in map(json.loads, out.splitlines()) if r['created_at'] >= START['t']]
    bad = []
    for r in rs:
        end = r['ledger'][-1] if r['ledger'] else {}
        want = ['start', 'end'] if r['ready_at'] else []
        same = not want or all(end[x] == r[x] for x in ('billed_secs', 'outcome', 'reason', 'ran_ms'))
        if r['state'] != 'ended' or [x['kind'] for x in r['ledger']] != want or not same or (r['vm_key'] and not r['released']):
            bad.append(r)
    free = sorted({r['reason'] for r in rs if r['ready_at'] and not r['billed_secs']})
    report(rs and not bad, 'the ledger agrees with every run', f'{len(rs)} runs, {sum(1 for r in rs if r["ledger"])} in the ledger; wrong: {bad or "none"}')
    report(set(free) <= {'host_fault', 'service_closed', 'service_restarted', 'internal'}, 'free after Ready: only ends of the host\'s or the service\'s', free)


def pct(xs, p):
    xs = sorted(xs)
    return xs[min(len(xs) - 1, max(0, round(p / 100 * len(xs) + 0.5) - 1))]


def measure(n):
    first, total, boot = [], [], []
    for i in range(n):
        k = k5c('run', *VM, '--', 'echo', 'hi', timeout=120)
        r = get(k.id)
        if k.rc != 0 or k.out != 'hi\n':
            report(False, f'measure {i}', f'exit {k.rc} {k.out!r} {k.err!r}')
            continue
        first.append(k.first('out'))
        total.append(k.secs)
        boot.append(r['ready_at'] - r['created_at'])
        print(f'     {i + 1:2}: first line {first[-1]:.3f}s, end {total[-1]:.3f}s ({k.id}, created to ready {boot[-1]}s)', flush=True)
    if first:
        line = lambda xs: f'p50 {statistics.median(xs):.3f}s, p95 {pct(xs, 95):.3f}s, min {min(xs):.3f}s, max {max(xs):.3f}s'
        report(len(first) == n, f'echo hi at S, {n} runs, k5c run to its first output line', line(first))
        report(len(total) == n, f'echo hi at S, {n} runs, k5c run to its exit', line(total))
    clean('measure')


def main():
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    a.add_argument('--only')
    a.add_argument('--skip', default='')
    a.add_argument('--measure', type=int, default=20)
    o = a.parse_args()
    os.makedirs(WORK, exist_ok=True)
    v = k5c('version', timeout=10)
    w = k5c('whoami', timeout=10)
    print(f'== {time.strftime("%FT%TZ", time.gmtime())} {os.uname().nodename} {K5C}: {v.out.strip() or v.err.strip()}; K5C_URL {os.environ.get("K5C_URL")}; network {NET}; whoami exit {w.rc}: {w.out.strip()}'.replace('\n', ' | '), flush=True)
    START['t'] = int(time.time())
    START['usage'] = json.loads(k5c('usage', '--json', timeout=30).out)
    clean('before')
    for n, f in ROWS:
        if (o.only and n not in o.only.split(',')) or n in o.skip.split(','):
            continue
        print(f'-- {n}', flush=True)
        try:
            f()
        except Exception as e:
            report(False, n, f'{type(e).__name__}: {e}')
    if o.measure and (not o.only or 'measure' in o.only.split(',')) and 'measure' not in o.skip.split(','):
        print('-- measure', flush=True)
        measure(o.measure)
    print(f'== {len(fails)} FAIL' + (': ' + ', '.join(fails) if fails else ''))
    return 1 if fails else 0


if __name__ == '__main__':
    sys.exit(main())
