#!/usr/bin/env python3
"""matrix.py: the proof's rows on a real host: each row starts one or more
microVMs through root's k2-node executor (rootplay.py), or shows that root
refuses to, and checks what came back and that nothing is left.

  matrix.py --host ID --image VER [--only NAME,...] [--skip NAME,...] [--site NAME]

The keys and the config are setup.sh's (testpins.py). The unpin_* rows change
the config, so they run only when named: by `setup.sh unpin`. Root only, on a
box with no tenants. --site (or $SITE) is the web site the network rows ask for
one page (example.com). Prints ok or FAIL a row; exits 1 on any FAIL. On TERM
or INT the row going on is cut off: what it started is stopped and released
on the way out (its `finally`), then it says FAIL and exits 1."""
import argparse, glob, hashlib, json, math, os, re, shutil, signal, socket, subprocess, sys, tempfile, threading, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import rootplay, testpins
from rootplay import Refused, Vm, make_grant, start_of

HERE = os.path.dirname(os.path.abspath(__file__))
ROWS, fails = [], []
o = None


def sh(*a):
    """Its output; a command that fails raises, so a check never reads
    nothing for "nothing there"."""
    r = subprocess.run(a, capture_output=True, text=True)
    if r.returncode:
        raise RuntimeError(f'{" ".join(a[:4])}: exit {r.returncode}: {r.stderr.strip()[:200]}')
    return r.stdout


def sh_maybe(*a):
    """Its output, whatever its exit: for a log, or a table that may be gone."""
    return subprocess.run(a, capture_output=True, text=True).stdout


def leases():
    """Root's VM leases. No file: root has leased nothing on this box."""
    try:
        with open('/var/lib/k2-node-admin/vm-leases.json') as f:
            return json.load(f).get('leases', {})
    except FileNotFoundError:
        return {}


def report(ok, name, saw):
    if not ok:
        fails.append(name)
    print('ok  ' if ok else 'FAIL', f'{name}: {saw}', flush=True)


def grp(f):
    ROWS.append((f.__name__, f))
    return f


def leftovers():
    """What a finished VM must not leave on the host. A look that fails is
    a leftover too: `cannot look: ...`."""
    d, left = testpins.data_dir(), []

    def look(what, f):
        try:
            f()
        except Exception as e:
            left.append(f'cannot look at {what}: {type(e).__name__}: {e}')

    def units():
        for l in sh('systemctl', 'list-units', '--all', '--plain', '--no-legend', 'k2vm-*', 'k2vmw-*').splitlines():
            left.append('unit ' + l.split()[0])

    def quotas():
        for kind in ('-u', '-p'):
            r = sh('xfs_quota', '-x', '-c', f'report -n -b -N {kind}', d).splitlines()
            if not any(l.split()[:1] == ['#0'] for l in r):
                raise RuntimeError(f'xfs_quota report {kind} lists no id 0: {r[:2]}')
            for l in r:
                f = l.split()
                if f and f[0].lstrip('#') != '0' and any(x != '0' for x in f[1:4]):
                    left.append(f'quota {kind} {l.strip()}')

    def procs():
        for p in glob.glob('/proc/[0-9]*/comm'):
            try:
                c = open(p).read().strip()
            except OSError:
                continue
            if c in ('firecracker', 'jailer') or c.startswith('fc_vcpu'):
                left.append(f'process {c} {p.split("/")[2]}')
    look('units', units)
    look('jails', lambda: left.extend('jail ' + p for p in glob.glob(f'{d}/jail/firecracker/*')))
    look('quotas', quotas)
    look('links', lambda: left.extend('link ' + n for n in os.listdir('/sys/class/net') if n.startswith('k2v')))
    look('tables', lambda: left.extend('table ' + l for l in sh('nft', 'list', 'tables').splitlines() if re.search(r' k2v[0-9a-f]{12}$', l)))
    look('processes', procs)
    look('leases', lambda: left.extend('lease ' + k for k, l in leases().items() if not l.get('released')))
    return left


def clean(name):
    l = leftovers()
    report(not l, f'{name}: nothing left', '; '.join(l) or 'no unit, jail, quota, tap, table, process or lease')


def active(unit):
    """Does it have a process? (The VM's unit stays loaded until released.)"""
    return sh('systemctl', 'show', '-P', 'TasksCurrent', unit).strip() not in ('', '0', '[not set]')


class Watch(threading.Thread):
    """The VM unit's memory on the host, while it lives."""

    def __init__(self, key):
        super().__init__(daemon=True)
        self.dir = f'/sys/fs/cgroup/k2vm.slice/k2vm-{key}.service'
        self.events, self.peak, self.max, self.on = {}, 0, 0, True

    def run(self):
        while self.on:
            try:
                self.events = dict((k, int(v)) for k, v in (l.split() for l in open(self.dir + '/memory.events')))
                self.peak = int(open(self.dir + '/memory.peak').read())
                self.max = int(open(self.dir + '/memory.max').read())
            except (OSError, ValueError):
                pass
            time.sleep(0.1)


def vm(argv, size='s', network='none', timeout=60, **kw):
    """One VM to its end and release. The Vm, with .watch."""
    # A grant's own limit is 60 s at least; the node's is the job's.
    v = Vm(make_grant(o.grant, o.host, o.image, size=size, network=network, max_secs=max(60, timeout)))
    v.watch = Watch(v.key)
    v.watch.start()
    try:
        v.job(argv, timeout=timeout, **kw)
    finally:
        v.watch.on = False
        v.release()
    return v


def has(v, **want):
    return v.end is not None and all(v.end.get(k) == x for k, x in want.items())


def src_dir(files):
    d = tempfile.mkdtemp(prefix='proofsrc-')
    for n, b in files.items():
        os.makedirs(os.path.dirname(f'{d}/{n}'), exist_ok=True)
        open(f'{d}/{n}', 'wb').write(b)
    return d


# ── A job ─────────────────────────────────────────────────────────────

@grp
def exits():
    v = vm(['/bin/sh', '-c', 'echo out; echo err >&2; exit 3'])
    report(has(v, kind='exit', code=3) and (v.out, v.err) == (b'out\n', b'err\n'), 'exit code, stdout, stderr', f'{v.end} {bytes(v.out)} {bytes(v.err)}')
    clean('exits')
    v = vm(['nope'])
    report(has(v, code=127), 'a missing program', f'{v.end} {bytes(v.err)}')


@grp
def source():
    d = src_dir({'a/f': b'hello\n'})
    os.symlink('f', f'{d}/a/l')
    v = vm(['/bin/sh', '-c', 'cat l; echo "$X"; pwd; echo "$HOME"'], src=d, cwd='a', env=[('X', "a b'c")])
    shutil.rmtree(d)
    report(has(v, code=0) and v.out == b"hello\na b'c\n/work/src/a\n/work/home\n", 'source, a symlink, cwd, env', bytes(v.out))
    clean('source')


@grp
def output():
    h, n = hashlib.sha256(), [0]

    def sink(stream, b):
        h.update(b)
        n[0] += len(b)
    v = vm(['/usr/bin/seq', '1', '5200000'], sink=sink)
    w = hashlib.sha256()
    for i in range(0, 5200000, 100000):
        w.update(''.join(f'{x}\n' for x in range(i + 1, i + 100001)).encode())
    report(has(v, code=0) and h.digest() == w.digest() and n[0] > 40e6, '40 MB of output, byte for byte', f'{n[0]} bytes, sha256 {h.hexdigest()[:16]} {"=" if h.digest() == w.digest() else "!="} {w.hexdigest()[:16]}, {v.t_end - v.t_ready:.1f}s')
    clean('output')


@grp
def oom():
    eat = 'my @a; while(1){push @a, "x" x 10000000}'
    v = vm(['/usr/bin/perl', '-e', eat])
    e = v.watch.events
    report(has(v, kind='exit', oom_in_guest=True), 'out of memory at S: the guest says so', f'{v.end} guest peak {(v.stats or {}).get("peak_rss_bytes", 0) >> 20} MiB')
    report(e.get('oom_kill') == 0 and e.get('oom') == 0 and v.watch.peak, 'out of memory at S: the host unit isn\'t', f'MemoryMax {v.watch.max >> 20} MiB, peak {v.watch.peak >> 20} MiB, {e}')
    clean('oom')
    v = vm(['/bin/sh', '-c', "perl -e '" + eat + "'; echo child $?; exit 0"])
    report(has(v, code=0, oom_in_guest=False) and v.out == b'child 137\n', 'a child runs out of memory, the command goes on', f'{v.end} {bytes(v.out)}')


@grp
def ram_and_disk():
    """The overhead: all of the guest's RAM touched while it writes to disk."""
    for s, gb in (('s', 3), ('l', 14)):
        v = vm(['/bin/sh', '-c', f'(dd if=/dev/zero of=/work/tmp/z bs=1M count=1500 oflag=direct 2>&1 | tail -1) & perl -e \'my $x = "y" x ({gb}<<30); print length $x, "\\n"; sleep 8\'; wait'], size=s, timeout=180)
        e = v.watch.events
        report(has(v, code=0) and e.get('oom_kill') == 0 and e.get('oom') == 0, f'{gb} GiB touched and 1.5 GB written at {s.upper()}', f'{v.end} host unit MemoryMax {v.watch.max >> 20} MiB, peak {v.watch.peak >> 20} MiB, {e}')
    clean('ram_and_disk')


@grp
def stops():
    v = vm(['/bin/sh', '-c', 'trap "" TERM; echo up; while :; do sleep 1; done'], timeout=3)
    report(has(v, timed_out=True, signal=9) and v.out == b'up\n', 'timeout, TERM ignored', f'{v.end} after {v.t_end - v.t_ready:.1f}s (3 s + 5 s grace)')
    clean('timeout')
    v = vm(['sleep', '60'], cancel=2)
    report(has(v, signal=15, timed_out=False) and v.t_end - v.t_ready < 6, 'cancel', f'{v.end} after {v.t_end - v.t_ready:.1f}s')
    clean('cancel')
    v = vm(['/bin/sh', '-c', 'setsid sh -c "sleep 100 & sleep 100" & echo bye'])
    report(has(v, code=0) and v.t_end - v.t_ready < 10, 'a daemonised leftover ends with the job', f'{v.end} after {v.t_end - v.t_ready:.1f}s')
    v = Vm(make_grant(o.grant, o.host, o.image))
    live = lambda: {p for p in ('k2vmw-', 'k2vm-') if active(f'{p}{v.key}.service')}
    before = set()

    def go():
        before.update(live())
        v.ch.shutdown(socket.SHUT_RDWR)
    threading.Timer(2, go).start()
    v.job(['sleep', '60'])
    t, gone = time.time(), {}
    while time.time() - t < 30 and len(gone) < 2:
        for p in {'k2vmw-', 'k2vm-'} - live() - set(gone):
            gone[p] = round(time.time() - t, 1)
        time.sleep(0.1)
    v.release()
    report(len(before) == 2 and len(gone) == 2, 'the node goes away mid-job: the worker and the VM end by themselves', f'before: {sorted(before)}; gone after {gone} s')
    clean('node gone')


@grp
def hostile():
    v = vm(['/bin/bash', '-c', 'f() { f | f & }; f; sleep 60'], timeout=5)
    report(has(v, timed_out=True), 'a fork bomb until its timeout', f'{v.end} after {v.t_end - v.t_ready:.1f}s')
    clean('fork bomb')
    v = vm(['/bin/sh', '-c', 'echo b > /proc/sysrq-trigger; sleep 5; echo alive'])
    report(v.end is None and b'alive' not in v.out, 'the guest reboots itself: the VM ends, the session has no end', f'{v.end} after {v.t_end - v.t_ready:.1f}s')
    clean('reboot')
    v = vm(['/bin/sh', '-c', 'echo c > /proc/sysrq-trigger; sleep 5; echo alive'])
    report(v.end is None and b'alive' not in v.out, 'the guest\'s kernel panics', f'{v.end} after {v.t_end - v.t_ready:.1f}s')
    clean('panic')


@grp
def sizes():
    for s, cpus, gib in (('s', 2, 4), ('m', 4, 8), ('l', 8, 16)):
        v = vm(['/bin/sh', '-c', "nproc; awk '/MemTotal/{print $2}' /proc/meminfo; df -BG --output=size /work | tail -1"], size=s)
        n, kb, disk = v.out.decode().split()
        ok = has(v, code=0) and int(n) == cpus and gib * 0.93 < int(kb) / (1 << 20) <= gib and abs(int(disk[:-1]) - cpus * 10) <= 2
        report(ok, f'size {s.upper()}', f'{n} CPUs, {int(kb) / (1 << 20):.2f} of {gib} GiB, scratch {disk}')
    clean('sizes')


@grp
def image():
    d = src_dir({'t.sh': open(f'{HERE}/../test-in-vm.sh', 'rb').read() if os.path.exists(f'{HERE}/../test-in-vm.sh') else open(f'{HERE}/test-in-vm.sh', 'rb').read()})
    v = vm(['/bin/bash', 't.sh'], size='m', timeout=600, src=d)
    shutil.rmtree(d)
    t = v.out.decode(errors='replace')
    bad = [l for l in t.splitlines() if l.startswith('FAIL')]
    print('   | ' + '\n   | '.join(t.splitlines()))
    report(has(v, code=0) and not bad and t.count('\nok ') > 45, "the image's test-in-vm.sh", f'{len(re.findall("^ok ", t, re.M))} ok, {len(bad)} FAIL, {v.end}')
    clean('image')


@grp
def two():
    r = {}
    def go(i):
        r[i] = vm(['/bin/sh', '-c', f'echo {i} > /work/tmp/me; sleep 6; cat /work/tmp/me; hostname'])
    ts = [threading.Thread(target=go, args=(i,)) for i in (1, 2)]
    t = time.time()
    [x.start() for x in ts]
    time.sleep(4)
    n = len(sh('systemctl', 'list-units', '--plain', '--no-legend', 'k2vm-*').splitlines())
    seen = {l.split()[0] for l in leftovers()}
    [x.join() for x in ts]
    ok = len(r) == 2 and all(r[i].out == f'{i}\nk5\n'.encode() for i in r)
    report(ok and n == 2, 'two VMs at once', f'{n} units side by side; each read its own file back; {time.time() - t:.1f}s in all')
    report({'unit', 'jail', 'quota', 'process', 'lease'} <= seen, 'the leftover check sees a live VM', sorted(seen))
    clean('two')


# ── What root refuses ─────────────────────────────────────────────────

def refused(name, want, grant, start=None):
    try:
        v = Vm(grant, start)
    except Refused as e:
        return report(e.code == want, name, e.answer)
    v.release()
    report(False, name, 'STARTED')


@grp
def refusals():
    g = make_grant(o.grant, o.host, o.image)
    v = Vm(g)
    refused('the same grant again, while its VM runs', 'grant_replayed', g)
    v.job(['true'])
    v.release()
    refused('the same grant again, after its VM', 'grant_replayed', g)
    for f, x in (('size', 'l'), ('network', 'public'), ('max_secs', 3600), ('account', 'acct-other'), ('ws_key', 'f' * 16), ('caches', ['cargo'])):
        g = make_grant(o.grant, o.host, o.image)
        want = 'vm_not_ready' if f == 'network' and not o.public else 'grant_mismatch'
        refused(f'the ask has another {f} than the grant', want, g, dict(start_of(g), **{f: x}))
        refused(f'the grant\'s {f} changed too (its signature is for the grant as made)', 'vm_not_ready' if want == 'vm_not_ready' else 'grant_bad_signature', dict(g, **{f: x}))
    g = make_grant(o.grant, o.host, o.image)
    refused('a grant with no word of public, its signature broken', 'grant_bad_signature', dict(g, network='none', sig=g['sig'][:-8] + 'AAAAAA=='))
    refused('an expired grant', 'grant_expired', make_grant(o.grant, o.host, o.image, issued_at=int(time.time()) - 301))
    refused('a grant from the future', 'grant_not_yet_valid', make_grant(o.grant, o.host, o.image, issued_at=int(time.time()) + 3600))
    refused('a grant that lives too long', 'grant_lifetime', make_grant(o.grant, o.host, o.image, lives=86400))
    refused("another host's grant", 'grant_wrong_host', make_grant(o.grant, 'another-host', o.image))
    refused('an unknown grant key', 'grant_key_unknown', make_grant(testpins.key('grant2'), o.host, o.image))
    refused("another key under this key's name", 'grant_bad_signature', make_grant(o.grant._replace(pem=testpins.key('grant2').pem), o.host, o.image))
    refused('an unknown image version', 'image_missing', make_grant(o.grant, o.host, '2026.01.01-1'))
    refused('an image version that is a path', 'bad_args', make_grant(o.grant, o.host, '../images/' + o.image))
    clean('refusals')


@grp
def bad_images():
    base, ver = f'{testpins.data_dir()}/images', '2000.01.01-1'
    d = f'{base}/{ver}'
    if os.path.exists(d):
        shutil.rmtree(d)
    os.mkdir(d, 0o755)
    try:
        for f in ('vmlinux', 'rootfs.ext4', 'toolchain.ext4'):
            subprocess.check_call(['cp', '--reflink=always', f'{base}/{o.image}/{f}', d])
            os.chmod(f'{d}/{f}', 0o644)
        good = json.load(open(f'{base}/{o.image}/manifest.json'))
        m = {k: v for k, v in good.items() if k not in ('kid', 'sig')}

        def manifest(x):
            json.dump(x, open(f'{d}/manifest.json', 'w'))
            os.chmod(f'{d}/manifest.json', 0o644)

        def flip(f, off):
            st = os.stat(f'{d}/{f}')
            with open(f'{d}/{f}', 'r+b') as h:
                h.seek(off)
                b = h.read(1)
                h.seek(off)
                h.write(bytes([b[0] ^ 1]))
            os.utime(f'{d}/{f}', ns=(st.st_atime_ns, st.st_mtime_ns))
        g = lambda: make_grant(o.grant, o.host, ver)
        manifest(good)
        refused("another version's manifest", 'image_bad', g())
        manifest(dict(good, ver=ver))
        refused('a manifest changed after signing', 'image_bad_signature', g())
        manifest(rootplay.sign_image(o.grant, dict(m, ver=ver)))
        refused('a manifest signed by the grant key', 'image_key_unknown', g())
        manifest(rootplay.sign_image(o.img, dict(m, ver=ver, cmdline=m['cmdline'] + ' init=/bin/sh')))
        refused('a signed manifest with another kernel command line', 'image_bad', g())
        manifest(rootplay.sign_image(o.img, dict(m, ver=ver)))
        v = Vm(g())
        v.job(['true'])
        v.release()
        report(has(v, code=0), 'the honest copy starts', f'{v.end}, {v.t_started:.1f}s with its hash')
        for f, off in (('vmlinux', 5_000_000), ('toolchain.ext4', 900_000_000), ('rootfs.ext4', 8_589_934_591)):
            flip(f, off)
            refused(f'one byte of {f} changed after it was checked, its time put back', 'image_bad', g())
            flip(f, off)
        v = Vm(g())
        v.job(['true'])
        v.release()
        report(has(v, code=0), 'the bytes put back, it starts again', str(v.end))
        os.chmod(f'{d}/vmlinux', 0o666)
        refused('a world-writable image file', 'image_bad', g())
    finally:
        shutil.rmtree(d)
    clean('bad_images')


# ── From inside ───────────────────────────────────────────────────────

def inside(*checks, **kw):
    d = src_dir({'inside.py': open(f'{HERE}/inside.py', 'rb').read()})
    try:
        return vm(['python3', 'inside.py', f'site={o.site}={o.site_ip}', *checks], src=d, **kw)
    finally:
        shutil.rmtree(d)


def inside_rows(v, n):
    lines = (v.out + v.err).decode(errors='replace').splitlines()
    for l in lines:
        m = re.match(r'(ok  |FAIL) ([^:]+): (.*)', l)
        if m:
            report(m[1] != 'FAIL', 'inside: ' + m[2], m[3])
    got = sum(l.startswith('ok  ') for l in lines)
    report(has(v, code=0) and got >= n, f'inside: every check ran', f'{got} ok, {v.end}' + ('' if has(v, code=0) else '; its last lines:' + ''.join('\n     ' + l for l in lines[-5:])))


def healthy(name, t=10):
    """Root still answers, hasn't grown, and the box has no new trouble."""
    t0 = time.time()
    r = rootplay.ask({'do': 'ready'})
    dt = time.time() - t0
    s = open('/sys/fs/cgroup/system.slice/k2-node-admin.service/memory.stat').read()
    m = int(re.search(r'^anon (\d+)', s, re.M).group(1)) >> 20
    load = os.getloadavg()[0]
    report(rootplay.find(r['microvm'] if 'microvm' in r else r, 'ready') is True and dt < t and m < 64, f'{name}: the host is healthy', f'Ready in {dt * 1000:.0f} ms, the executor holds {m} MiB, load {load:.1f}, restarts {sh("systemctl", "show", "-P", "NRestarts", "k2-node-admin.service").strip()}')


def marks_of(v):
    return ['marks-read=' + x for x in re.findall(r'^MARKS (\S+)$', v.out.decode(errors='replace'), re.M)]


@grp
def look():
    a = inside('devices', 'modules', 'marks-write', 'vsock', 'toolchain')
    inside_rows(a, 20)
    healthy('look')
    m = marks_of(a)
    report(len(m) == 2, 'a VM after it, on the same ids', m)
    inside_rows(inside(*m), 2)
    clean('look')


@grp
def look_beside():
    """Two at once: the second looks for the first's marks while it lives."""
    d = src_dir({'inside.py': open(f'{HERE}/inside.py', 'rb').read()})
    v = Vm(make_grant(o.grant, o.host, o.image))
    t = threading.Thread(target=lambda: v.job(['/bin/sh', '-c', 'python3 inside.py marks-write; sleep 15'], src=d))
    t.start()
    while not len(marks_of(v)) == 2 and t.is_alive():
        time.sleep(0.2)
    inside_rows(inside(*marks_of(v), 'vsock'), 6)
    report(t.is_alive(), 'the other VM ran beside it all along', f'{len(marks_of(v))} marks')
    t.join()
    v.release()
    shutil.rmtree(d)
    report(has(v, code=0), 'the other VM went on to its own end', str(v.end))
    clean('look_beside')


@grp
def frames():
    for what in ('garbage', 'oversize', 'endless', 'emptyout', 'hostkind', 'afterexit', 'half'):
        n = [0]

        def sink(stream, b):
            n[0] += len(b)
        since = time.strftime('%Y-%m-%d %H:%M:%S')
        v = inside('pour=' + what, sink=sink, timeout=8 if what == 'half' else 45)
        time.sleep(0.3)
        log = [l.split('service ended: ')[1] for l in sh_maybe('journalctl', '-u', 'k2-node-admin', '--since', since, '--no-pager', '-o', 'cat').splitlines() if v.key in l and 'service ended: ' in l]
        # Only an honest end may come through: afterexit's own frame is one.
        ok = (v.end is None or (what == 'afterexit' and has(v, code=0))) and v.t_release < 10
        report(ok, f'frames: {what}', f'the node saw end={v.end}, {n[0] >> 20} MiB of output, {v.t_end - v.t_ready:.1f}s; worker: {log}; host unit peak {v.watch.peak >> 20} MiB')
        clean(f'frames {what}')
        healthy(f'frames {what}')


# ── Network public ────────────────────────────────────────────────────

class Trace:
    """Root's rules' verdicts on what VMs send, while it is on: a table of
    the proof's own marks their packets, and `nft monitor trace` says which
    rule dropped each."""
    T = 'table inet k5proof { chain pre { type filter hook prerouting priority -500; policy accept; iifname "k2v*" meta nftrace set 1; }; }'

    def __enter__(self):
        subprocess.run(['nft', '-f', '-'], input=self.T, text=True, check=True)
        self.f = tempfile.TemporaryFile('w+')
        self.p = subprocess.Popen(['nft', 'monitor', 'trace'], stdout=self.f, stderr=subprocess.DEVNULL)
        time.sleep(0.3)
        if self.p.poll() is not None:
            subprocess.run(['nft', 'delete', 'table', 'inet', 'k5proof'])
            raise RuntimeError(f'nft monitor trace ended at once: exit {self.p.returncode}')
        return self

    def __exit__(self, *_):
        time.sleep(0.5)
        self.p.terminate()
        self.p.wait()
        subprocess.run(['nft', 'delete', 'table', 'inet', 'k5proof'])
        self.f.seek(0)
        ids, self.drops, self.rules, self.path, self.sport, self.passed = {}, {}, {}, {}, {}, set()
        for l in self.f:
            m = re.match(r'trace id (\S+) inet (\S+) (\S+) (.*)', l)
            if not m:
                continue
            i, table, chain, rest = m.groups()
            p = re.search(r'ip saddr (\S+) ip daddr (\S+) .*?(?:dport (\d+))?(?: tcp flags.*)?$', rest)
            if 'packet:' in rest and p:
                d = re.search(r'[tu][cd]p dport (\S+)', rest)
                ids[i] = (p[1], p[2], d[1] if d else '')
                sp = re.search(r'tcp sport (\d+)', rest)
                self.sport[i] = sp[1] if sp else ''
            if i in ids and 'packet:' not in rest:
                self.path.setdefault(ids[i][1:] + (self.sport.get(i, ''),), []).append(f'{table} {chain} {rest}')
            if 'drop' in rest and i in ids and 'packet:' not in rest:
                self.drops.setdefault(ids[i][1:], set()).add(f'{table} {chain}')
                self.rules.setdefault(ids[i][1:], set()).add(f'{table} {chain} {rest}')
                self.drops.setdefault(ids[i][0], set()).add(f'{table} {chain}')


def host_addresses():
    return [l.split()[3].split('/')[0] for l in sh('ip', '-o', '-4', 'addr', 'show', 'scope', 'global').splitlines() if ' k2v' not in l]


@grp
def public():
    if not o.public:
        return print('skip public: root offers only network none here (setup.sh net-on)')
    inside_rows(inside('net', network='public', timeout=150), 5)
    clean('public')
    net = re.search(r'\[microvm.net\].*', open('/etc/k2-node/jobs.toml').read(), re.S)[0]
    others = [f"the host's own address|{a}|22" for a in host_addresses()]
    others += [f'the pool home|{a}|443' for a in re.findall(r'"([0-9.]+)"', re.search(r'pool_home *= *(.*)', net)[1])]
    others += [f"a neighbour on the host's network|{sh('ip', '-4', 'route', 'show', 'default').split()[2]}|443"]
    # Another VM that listens, and is tried by the next one.
    b = Vm(make_grant(o.grant, o.host, o.image, network='public', max_secs=120))
    t = threading.Thread(target=lambda: b.job(['/bin/sh', '-c', "ip -o -4 addr show dev eth0 | awk '{print $4}'; exec python3 -m http.server 8000 --bind 0.0.0.0"], timeout=100))
    t.start()
    while b'/30' not in b.out and t.is_alive():
        time.sleep(0.1)
    addr = b.out.decode().split('/')[0]
    others.append(f'another VM, which listens|{addr}|8000')
    n = int(re.search(r'\d+', sh('cat', '/proc/sys/net/ipv4/ip_forward'))[0])
    with Trace() as tr:
        v = inside('refused=' + ';'.join(others), network='public', timeout=100)
    inside_rows(v, 14)
    tap = rootplay.tap_name(v.key)
    for a, p in re.findall(r'^TRIED (\S+) (\d+)$', v.out.decode(errors='replace'), re.M):
        w = {x for x in tr.drops.get((a, p), ()) if x.split()[0] in (tap, 'k2vm_host')}
        report(bool(w), f"root's rules dropped {a} port {p}", ', '.join(sorted(w)) or f'no drop seen ({tr.drops.get((a, p))})')
    w = tr.drops.get('9.9.9.99', ())
    report(any(x.startswith(tap) for x in w), "root's rules dropped the made-up source", ', '.join(w))
    report(b'GET' not in b.err and n == 0 and t.is_alive(), 'the listening VM saw nothing; ip_forward is still 0', bytes(b.err)[-200:])
    b.ch.shutdown(socket.SHUT_RDWR)
    t.join()
    b.release()
    clean('public, two VMs')


def net_cfg():
    return re.search(r'^\[microvm\.net\]\n(.*?)(?=^\[|\Z)', open('/etc/k2-node/jobs.toml').read(), re.S | re.M)


class Dump:
    """tcpdump on the uplink while it is on: what left the host."""

    def __init__(self, flt):
        self.flt, self.lines = flt, []

    def __enter__(self):
        up = re.search(r'uplink *= *"([^"]+)"', net_cfg()[1])[1]
        self.f, self.e = tempfile.TemporaryFile('w+'), tempfile.TemporaryFile('w+')
        self.p = subprocess.Popen(['tcpdump', '-ni', up, '-l', '-Q', 'out', self.flt], stdout=self.f, stderr=self.e)
        time.sleep(1)
        self.e.seek(0)
        if self.p.poll() is not None or 'listening on' not in self.e.read():
            self.p.kill()
            self.p.wait()
            self.e.seek(0)
            raise RuntimeError(f'tcpdump on {up} ({self.flt}) isn\'t capturing: {self.e.read().strip()[:200]}')
        return self

    def __exit__(self, *_):
        time.sleep(1)
        self.p.terminate()
        self.p.wait()
        self.f.seek(0)
        self.lines = self.f.read().splitlines()


def tried(v, tr, tap, what):
    """Each TRIED dst port line of the guest: dropped by the VM's own table."""
    for a, p in re.findall(r'^TRIED (\S+) (\d*)$', v.out.decode(errors='replace'), re.M):
        w = {x for x in tr.drops.get((a, p), ()) if x.split()[0] in (tap, 'k2vm_host')}
        report(bool(w), f"{what}: root's rules dropped {'ICMP' if not p else 'UDP'} to {a}" + (f' port {p}' if p else ''), ', '.join(sorted(w)) or f'no drop seen ({tr.drops.get((a, p))})')


@grp
def public_more():
    """UDP and ICMP to blocked ranges, a TCP ACK and RST with no flow,
    IPv6, a spoofed MAC with its own and another VM's address."""
    if not o.public:
        return print('skip public_more: root offers only network none here')
    vr = re.search(r'vm_range *= *"([^"]+)"', net_cfg()[1])[1]
    saw, live = {}, [True]

    def watch():  # the VM's own table as loaded, with its rule handles
        while live[0] and 'table' not in saw:
            t = [l.split()[-1] for l in sh('nft', 'list', 'tables').splitlines() if re.search(r' k2v[0-9a-f]{12}$', l)]
            if t:
                time.sleep(0.5)
                saw['table'] = sh_maybe('nft', '-a', 'list', 'table', 'inet', t[0])
            time.sleep(0.1)
    w = threading.Thread(target=watch, daemon=True)
    w.start()
    with Trace() as tr, Dump(f'src net {vr} or ip6') as dump, Dump(f'host {o.site_ip} and tcp port 443') as raw:
        v = inside('more=', network='public', timeout=150)
    live[0] = False
    inside_rows(v, 8)
    tap = rootplay.tap_name(v.key)
    tried(v, tr, tap, 'more')
    # A TCP ACK or RST of no flow is dropped and never leaves.
    # Conntrack calls it invalid, or (nf_conntrack_tcp_loose=1, the
    # kernel's default) takes an ACK up as a new flow, which from_vm drops
    # for not starting with a bare SYN.
    loose = sh('sysctl', '-n', 'net.netfilter.nf_conntrack_tcp_loose').strip()
    rules = {h: r for r, h in re.findall(r'^\s*(.*?) # handle (\d+)$', saw.get('table', ''), re.M)}
    for a, p, kind, sport in re.findall(r'^TRIEDRAW (\S+) (\d+) (\S+) (\d+)', v.out.decode(errors='replace'), re.M):
        out = sorted({l.split(' IP ')[1] for l in dump.lines + raw.lines if f'.{sport} > {a}.{p}:' in l})
        path = [re.sub(r'rule handle (\d+)', lambda h: f'rule {rules.get(h[1], "handle " + h[1])}', x).replace('unknown ', '') for x in tr.path.get((a, p, sport), [])]
        dropped = [x for x in path if x.startswith(tap) and 'verdict drop' in x]
        private = [l for l in out if l.startswith(f'{vr.split(".")[0]}.{vr.split(".")[1]}.')]
        report(not private, f'a TCP {kind} with no flow never leaves with a VM address', f'tcp_loose={loose}; its path: {path}; on the uplink: {out or "nothing"}')
        why = [x.split(' rule ', 1)[1].rsplit(' (verdict', 1)[0] for x in dropped if ' rule ' in x]
        report(bool(dropped) and not out, f'a TCP {kind} with no flow is dropped by the VM\'s table, whatever tcp_loose says', f'tcp_loose={loose}: {why or path}')
    leak = [l for l in dump.lines if f' {vr.split(".")[0]}.{vr.split(".")[1]}.' in l or 'IP6' in l and '2606:4700:4700::1111' in l]
    report(not leak, 'nothing left the uplink from a VM address or by IPv6', f'{len(dump.lines)} packets out matched src net {vr} or ip6 (the host\'s own IPv6 included); from the VMs or to the IPv6 target: {leak[:3] or "none"}')
    clean('public_more')
    # One ordinary GET: it leaves with the host's address, never the VM's.
    host = host_addresses()
    with Dump(f'host {o.site_ip} and tcp port 443') as dump:
        g = vm(['curl', '-sS', '-o', '/dev/null', '-w', '%{http_code}', '--resolve', f'{o.site}:443:{o.site_ip}', f'https://{o.site}'], network='public')
    srcs = {'.'.join(m.split('.')[:4]) for m in re.findall(r' IP (\S+) > ', '\n'.join(dump.lines))}
    report(has(g, code=0) and g.out == b'200' and srcs and srcs <= set(host), 'one GET leaves with the uplink address', f'http {bytes(g.out)}; sources on the wire: {sorted(srcs)}')
    clean('public GET')


def dmesg_since(t, pat):
    return [l for l in sh_maybe('journalctl', '-k', '--since', t, '--no-pager', '-o', 'cat').splitlines() if pat in l]


@grp
def public_rate():
    """New flows: 50 a second, a burst of 100 (the config's defaults)."""
    if not o.public:
        return print('skip public_rate: root offers only network none here')
    since = time.strftime('%Y-%m-%d %H:%M:%S')
    with Dump('udp and dst port 33434') as d:
        v = inside('burst=300:33434', network='public', timeout=60)
    n = len([l for l in d.lines if '.33434:' in l])
    tap = rootplay.tap_name(v.key)
    log = dmesg_since(since, f'k2vm {tap} new flows over')
    report(has(v, code=0) and 90 <= n < 200 and log, '300 new flows at once: the burst and the rate pass, the rest are dropped', f'{n} of 300 left the uplink (a burst of 100, its DNS lookup took one, 50 a second after); kernel log: {log[:1]}')
    clean('public_rate')


def with_cfg(edit, f):
    """Run f with jobs.toml changed by edit (text -> text); put it back."""
    p = '/etc/k2-node/jobs.toml'
    was = open(p).read()
    try:
        testpins.put(edit(was))
        return f()
    finally:
        testpins.put(was)


@grp
def public_flows():
    """Live flows a VM: a VM started with max_flows 16 (and a rate it won't
    reach) gets 16 of 40 out."""
    if not o.public:
        return print('skip public_flows: root offers only network none here')
    since = time.strftime('%Y-%m-%d %H:%M:%S')
    caps = lambda t: t.replace('[microvm.net]\n', '[microvm.net]\nmax_flows = 16\nnew_per_sec = 1000\nnew_burst = 10000\n', 1)

    def run_it():
        with Dump('udp and dst port 33435') as d:
            v = inside('burst=40:33435:0.02', network='public', timeout=60)
        return v, d
    v, d = with_cfg(caps, run_it)
    n = len([l for l in d.lines if '.33435:' in l])
    log = dmesg_since(since, f'k2vm {rootplay.tap_name(v.key)} flows over')
    report(has(v, code=0) and 10 <= n <= 16 and log, '40 live flows at max_flows 16', f'{n} of 40 left (its DNS lookup takes a flow too); kernel log: {log[:1]}')
    clean('public_flows')


@grp
def not_yours():
    v = Vm(make_grant(o.grant, o.host, o.image))
    for who in ({'account': 'acct-other'}, {'ws_key': 'f' * 16}):
        for op in ('vm_stop', 'vm_release'):
            r = rootplay.ask({'do': op, **v.own, **who})
            report(rootplay.find(r, 'code') == 'vm_not_yours', f'{op} by another {list(who)[0]}', r)
    v.job(['true'])
    v.release()
    report(has(v, code=0), 'the VM went on to its own end', v.end)
    clean('not_yours')


@grp
def quota():
    """The VM's project quota: its disks' size and 1 GiB. The guest can't
    write past its disks (each is a fixed size), so it can't reach the limit:
    the limit is for the VMM (the root quota test shows it). Shown here: the
    limit is set while the VM runs, its usage counts what the guest writes,
    and the guest stops at its own disk's end."""
    seen = {}

    def look():
        time.sleep(4)
        for l in sh('xfs_quota', '-x', '-c', 'report -p -n -b -N', testpins.data_dir()).splitlines():
            f = l.split()
            if f and f[0].lstrip('#') not in ('0',) and f[3] != '0':
                seen['p'] = f
    t = threading.Thread(target=look)
    t.start()
    v = vm(['/bin/sh', '-c', 'dd if=/dev/zero of=/work/tmp/f bs=1M count=1024 oflag=direct status=none; sync; sleep 4; df -B1M --output=avail /work | tail -1'], timeout=120)
    t.join()
    p = seen.get('p')
    ok = p and int(p[3]) > (20 + 8 + 1) << 20 and int(p[1]) > 1 << 20
    report(has(v, code=0) and ok, "a VM's project quota while it runs", f'project {p[0] if p else "?"}: used {int(p[1]) >> 10 if p else "?"} MiB, hard limit {int(p[3]) >> 20 if p else "?"} GiB; the guest has {bytes(v.out).strip().decode()} MiB left on its 20 GiB scratch')
    clean('quota')


def ext4_state(f):
    """The superblock's state and whether its journal needs recovery, and
    e2fsck -fn's exit (0: nothing found), of a disk file no VM has open."""
    h = sh('dumpe2fs', '-h', f)
    state = re.search(r'^Filesystem state:\s*(.*)$', h, re.M)
    feats = re.search(r'^Filesystem features:\s*(.*)$', h, re.M)
    r = subprocess.run(['e2fsck', '-fn', f], capture_output=True, text=True)
    return state[1].strip() if state else '?', 'needs_recovery' in (feats[1] if feats else ''), r.returncode, (r.stdout + r.stderr).strip().splitlines()[-1:]


@grp
def caches():
    """A kept cache: what a VM wrote to it, the next VM reads, and after each
    VM has powered off, its ext4 is clean (unmounted before the guest's
    reboot), no journal to recover and e2fsck -n finding nothing. Only the
    proof's own account's cache, made here and deleted at the end."""
    g = make_grant(o.grant, o.host, o.image, caches=('cargo',))
    d = f'{testpins.data_dir()}/caches/{g["account"]}'
    f = f'{d}/{g["ws_key"]}/cargo.ext4'
    if os.path.lexists(d):
        return report(False, 'caches', f'{d} is there already: left alone')
    try:
        for i, argv in enumerate((['/bin/sh', '-c', 'echo k5-mark > /cache/0/mark && sync && cat /cache/0/mark'], ['cat', '/cache/0/mark'])):
            v = Vm(g if i == 0 else make_grant(o.grant, o.host, o.image, caches=('cargo',)))
            try:
                v.job(argv)
            finally:
                v.release()
            report(has(v, code=0) and v.out == b'k5-mark\n', f'caches: VM {i + 1} {"wrote" if i == 0 else "read"} the kept cache', f'{v.end} {bytes(v.out)} {bytes(v.err)[-200:]}')
            st, rec, rc, last = ext4_state(f)
            report(st == 'clean' and not rec and rc == 0, f'caches: after VM {i + 1} powered off, its cache\'s ext4 is clean', f'state {st!r}, journal to recover: {rec}, e2fsck -fn exit {rc}: {last}')
    finally:
        shutil.rmtree(d, ignore_errors=True)
    clean('caches')


@grp
def docker_oom():
    inside_rows(inside('dockeroom', timeout=400), 3)
    clean('docker_oom')


@grp
def max_vms():
    """[microvm] max_vms is the limit on VMs at once."""
    def go():
        a, b = Vm(make_grant(o.grant, o.host, o.image)), Vm(make_grant(o.grant, o.host, o.image))
        refused('the third VM at max_vms 2', 'vm_host_full', make_grant(o.grant, o.host, o.image))
        for v in (a, b):
            v.release()
    with_cfg(lambda t: t.replace('[microvm]\n', '[microvm]\nmax_vms = 2\n', 1), go)
    clean('max_vms')


# ── Numbers ───────────────────────────────────────────────────────────

def dialled(key):
    """Seconds from the VM unit's start to its frame worker's, which root
    starts on the guest's dial: from systemd's own journal lines."""
    t = {}
    for l in sh_maybe('journalctl', '-u', f'k2vm-{key}.service', '-u', f'k2vmw-{key}.service', '-o', 'json', '--no-pager').splitlines():
        j = json.loads(l)
        if str(j.get('MESSAGE', '')).startswith('Started '):
            t.setdefault(j.get('UNIT', '').split('-')[0], int(j['__REALTIME_TIMESTAMP']))
    return (t['k2vmw'] - t['k2vm']) / 1e6


@grp
def measure():
    for net in ['none'] + ['public'] * (o.public and 'public' not in o.skip.split(',')):
        vm(['true'], network=net)  # the image's hash is warm
        a = []
        for _ in range(o.starts):
            v = vm(['true'], network=net)
            assert has(v, code=0), v.end
            a.append((v.t_started, dialled(v.key), v.t_ready, v.t_end, v.t_release))
        for i, n in enumerate(('VmStart answered (grant, disks, unit)', "boot to the guest's dial", 'ask to Ready', 'ask to the end of `true`', 'release')):
            x = sorted(r[i] * 1000 for r in a)
            q = lambda p: x[max(0, math.ceil(p * len(x)) - 1)]
            print(f'     S, network {net}, {n}: p50 {q(.5):.0f} ms, p95 {q(.95):.0f} ms, min {x[0]:.0f}, max {x[-1]:.0f} (n={len(x)})', flush=True)
    clean('measure')


@grp
def files_same():
    """After all of it, root's own copies are what was signed."""
    d = f'{testpins.data_dir()}/images/{o.image}'
    m = json.load(open(d + '/manifest.json'))
    for k, f in (('kernel', 'vmlinux'), ('toolchain', 'toolchain.ext4'), ('rootfs', 'rootfs.ext4')):
        h = sh('sha256sum', f'{d}/{f}').split()[0]
        report(h == m[k]['sha256'], f'{f} on the host is still the signed one', h)


# ── Without its pin, a test key is worth nothing ──────────────────────
# Run by `setup.sh unpin`, in this order. Root is never restarted between
# them: what it refuses, it refuses without forgetting anything it verified.

def pinned(*roles):
    """Pin only these; root must still be ready (the refusal is the key's)."""
    testpins.pin(o.host, *roles)
    r = rootplay.ask({'do': 'ready'})
    kids = [testpins.key(x).kid for x in roles]
    report(rootplay.find(r, 'ready') is True and rootplay.find(r, 'grant_kids') == [k for k in kids if '-grant' in k], 'root is ready with other keys pinned', ', '.join(kids))


def runs(name, key):
    v = Vm(make_grant(key, o.host, o.image))
    v.job(['true'])
    v.release()
    report(has(v, code=0), name, v.end)


def executor():
    return sh('systemctl', 'show', '-P', 'MainPID', 'k2-node-admin.service').strip()


@grp
def unpin_image():
    testpins.pin(o.host, 'grant', 'image')
    pid = executor()
    runs('the image starts while its key is pinned', o.grant)
    pinned('grant', 'image2')
    refused('(a) its key unpinned, straight after it ran: the same image', 'image_key_unknown', make_grant(o.grant, o.host, o.image))
    testpins.pin(o.host, 'grant', 'image')
    runs('the pin back, it starts again: only the pin decided', o.grant)
    v = Vm(make_grant(o.grant, o.host, o.image))
    pinned('grant', 'image2')
    refused('(a) its key unpinned while a VM of it runs: another VM', 'image_key_unknown', make_grant(o.grant, o.host, o.image))
    v.job(['true'])
    v.release()
    report(executor() == pid, 'root was not restarted in between', f'pid {pid}')


@grp
def unpin_grant():
    unused = make_grant(o.grant, o.host, o.image)
    pinned('grant2', 'image')
    refused('(b) a grant of the unpinned key, signed before', 'grant_key_unknown', unused)
    refused('(b) a grant of the unpinned key, signed now', 'grant_key_unknown', make_grant(o.grant, o.host, o.image))
    runs("the pinned key's own grant starts it", testpins.key('grant2'))
    clean('unpin')


@grp
def unpin_all():
    testpins.restore()
    r = rootplay.ask({'do': 'ready'})
    report(rootplay.find(r, 'ready') is not True, "(c) the box's own jobs.toml back: root is not ready", rootplay.find(r, 'why') or r)
    try:
        Vm(make_grant(o.grant, o.host, o.image)).release()
        report(False, '(c) a start', 'STARTED')
    except Refused as e:
        report(e.code in ('vm_not_ready', 'not_configured'), '(c) a start is refused', e.answer)


class Cut(BaseException):
    """TERM or INT: not an Exception, so no row takes it for its own
    failure and it unwinds every row's `finally`."""


def cut(n, _frame):
    # Once: the releases on the way out aren't cut off in turn.
    signal.signal(signal.SIGTERM, signal.SIG_IGN)
    signal.signal(signal.SIGINT, signal.SIG_IGN)
    raise Cut(signal.Signals(n).name)


def main():
    global o
    # Not where the caller ignores them (setup.sh unpin's rows).
    for n in (signal.SIGTERM, signal.SIGINT):
        if signal.getsignal(n) is not signal.SIG_IGN:
            signal.signal(n, cut)
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    a.add_argument('--host', required=True)
    a.add_argument('--image', required=True)
    a.add_argument('--only')
    a.add_argument('--skip', default='')
    a.add_argument('--starts', type=int, default=20)
    a.add_argument('--site', default=os.environ.get('SITE', 'example.com'))
    o = a.parse_args()
    o.grant, o.img = testpins.key('grant'), testpins.key('image')
    r = rootplay.ask({'do': 'ready'})
    o.public = 'public' in json.dumps(rootplay.find(r, 'networks'))
    # Asked once: what the VM sends there and what is watched for are the same.
    o.site_ip = socket.gethostbyname(o.site) if o.public else ''
    print(f'== {time.strftime("%FT%TZ", time.gmtime())} {os.uname().nodename} kernel {os.uname().release} k2-node sha256 {hashlib.sha256(open("/usr/local/libexec/k2-node", "rb").read()).hexdigest()} image {o.image}; networks {rootplay.find(r, "networks")}', flush=True)
    n = 'before'
    try:
        clean(n)
        for n, f in ROWS:
            if (n not in o.only.split(',') if o.only else n.startswith('unpin_')) or n in o.skip.split(','):
                continue
            print(f'-- {n}', flush=True)
            try:
                f()
            except Exception as e:
                report(False, n, f'{type(e).__name__}: {e}')
    except Cut as e:
        report(False, 'cut off', f'{e} in row {n}')
    print(f'== {len(fails)} FAIL' + (': ' + ', '.join(fails) if fails else ''))
    return 1 if fails else 0


if __name__ == '__main__':
    sys.exit(main())
