#!/usr/bin/env python3
"""flood.py HOST IMAGE: what one VM's hostile packets do to another VM's and
the host's own connections (root; [microvm.net] with world.sh's k5up as its
uplink, and test keys pinned). Two measured clients, a VM and the host, each
with a stream, a quiet connection and fragmented datagrams from 1.2.3.4, while
a third VM sends:
  a reset with the exact sequence number, from the VM's and the host's address
  a flood of packets from their addresses
  a flood of fragments, from its own address and from theirs
  a flood of ARP requests from thousands of addresses
Prints ok or FAIL a row, with the numbers before and during each flood.

It refuses, and starts nothing, unless it is root, nested virtualisation is
off, the proof lock is this run's (the caller's fd 9, as live.sh holds it,
or its own), jobs.toml pins test keys only and names HOST, the box's own
jobs.toml is saved, [microvm.net]'s uplink is k5up, a veth into world.sh's
k5world namespace, the route to 1.2.3.4 is by k5up, and root offers public.
On TERM, INT or an error it stops its capture and its client and releases
every VM it started."""
import fcntl, json, os, re, shutil, signal, socket, subprocess, sys, tempfile, threading, time
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import ctdump, rootplay, testpins

LOCK = '/run/k5-proof.lock'
W = '1.2.3.4'
SECS = 15
sh = lambda c: subprocess.run(c, shell=True, capture_output=True, text=True).stdout
bad = 0
HOST = IMAGE = SRC = None
started, released = [], set()


def row(ok, what, more=''):
    global bad
    bad += not ok
    print(('ok   ' if ok else 'FAIL ') + what + (f'\n     {more}' if more else ''), flush=True)


class Client:
    """The measured side: its lines, by second."""

    def __init__(self):
        self.lines, self.buf = [], b''

    def sink(self, _s, b):
        self.buf += b
        *whole, self.buf = self.buf.split(b'\n')
        self.lines += [(time.time(), l.decode()) for l in whole]

    def mean(self, a, b):
        """MB/s and the datagrams answered and asked, over that time, and
        how many of its lines that is."""
        t = [l.split()[2:] for at, l in self.lines if a <= at <= b and l.startswith('T ')]
        n = max(1, len(t))
        return round(sum(float(x[0]) for x in t) / n, 1), sum(int(x[1]) for x in t), sum(int(x[2]) for x in t), len(t)

    def sent(self):
        """What a sender said it sent: (packets, its line); 0 when it said nothing."""
        l = self.said('SENT')
        return (int(l.split()[1]) if l else 0), l or 'nothing sent'

    def said(self, w):
        return next((l for _, l in self.lines if l.startswith(w) and l != w + ' open'), None)


def vm(args, sink=None):
    """A VM of the class S running world.py with `args`, on a thread."""
    v = rootplay.Vm(rootplay.make_grant(testpins.key('grant'), HOST, IMAGE, network='public', max_secs=600))
    started.append(v)
    t = threading.Thread(target=lambda: v.job(['python3', '-u', 'world.py', *map(str, args)], timeout=500, src=SRC, sink=sink), daemon=True)
    # Noted before it starts: a release during the boot ends its reader too.
    v.thread = t
    t.start()
    while v.ready is None and t.is_alive():
        time.sleep(0.02)
    if not v.ready:
        raise RuntimeError(f'VM {v.key} ({" ".join(map(str, args))}) never came up: {v.end}')
    v.tap = rootplay.tap_name(v.key)
    gw = re.search(r'inet (10\.[0-9.]+)/30', sh(f'ip -4 addr show dev {v.tap}'))[1].split('.')
    v.ip = '.'.join(gw[:3] + [str(int(gw[3]) + 1)])
    return v


def release(v):
    """Release `v` once: counted as released only when root says so, so a
    release that fails is tried again on the way out."""
    if v.key not in released:
        # Its reader ends first, on the node's end of the stream closing.
        t = getattr(v, 'thread', None)
        if t and t.is_alive():
            try:
                v.ch.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
            t.join(10)
        v.release()
        released.add(v.key)


def entry(port, sport):
    """The conntrack entry from `sport` to 1.2.3.4:port: (state, seconds left)."""
    for e in ctdump.dump():
        o = e.get('orig')
        if o and o[2] == '1.2.3.4' and o[3] == port and o[1] == sport:
            return e.get('tcp', 'udp'), e.get('left', 0)
    return 'none', 0


def snmp(name):
    k, v = [l.split() for l in open('/proc/net/snmp') if l.startswith('Ip:')]
    return int(v[k.index(name)])


frag_mem = lambda: int(re.search(r'FRAG: inuse \d+ memory (\d+)', open('/proc/net/sockstat').read())[1])


def attack(name, args, secs=SECS):
    """Run one attacker VM; what the two clients and the host saw meanwhile."""
    a0 = time.time()
    time.sleep(6)
    base = {n: c.mean(a0, time.time()) for n, c in clients.items()}
    f0, count0, peak, neigh = snmp('ReasmFails'), int(open('/proc/sys/net/netfilter/nf_conntrack_count').read()), 0, 0
    said = Client()
    v = vm(args, said.sink)
    t0 = time.time()
    fresh = 0
    for i in range(int(secs)):
        time.sleep(1)
        peak = max(peak, frag_mem())
        neigh = max(neigh, len(sh(f'ip neigh show dev {v.tap}').splitlines()))
        if name.startswith('ARP'):  # an address the host hasn't talked to yet
            fresh += subprocess.run(['ping', '-c1', '-W1', f'1.2.3.{10 + i}'], capture_output=True).returncode == 0
    t1 = time.time()
    v.thread.join(30)
    during = {n: c.mean(t0 + 0.5, t1) for n, c in clients.items()}
    count1 = int(open('/proc/sys/net/netfilter/nf_conntrack_count').read())
    k, sent = said.sent()
    release(v)
    # An attack that sent nothing, or a client that measured nothing, proves nothing.
    row(k > 0, f'{name}: the attacker sent', f'{sent}; failed reassemblies +{snmp("ReasmFails") - f0}, reassembly memory up to {peak >> 10} KiB; conntrack {count0} -> {count1}')
    for n in clients:
        (b, bg, ba, nb), (d, dg, da, nd) = base[n], during[n]
        row(nb > 0 and nd > 0 and b > 0 and ba > 0 and da > 0 and d >= b * 0.5 and dg >= da * 0.95,
            f'{name}: {n}: {b} MB/s before, {d} during; fragmented datagrams answered {bg}/{ba} before, {dg}/{da} during ({nb} and {nd} s measured)')
    return neigh, fresh, peak, k


class Cut(BaseException):
    pass


def cut(n, _frame):
    signal.signal(signal.SIGTERM, signal.SIG_IGN)
    signal.signal(signal.SIGINT, signal.SIG_IGN)
    raise Cut(signal.Signals(n).name)


def lock():
    """The proof lock: fd 9 when the caller has it open there (flock on the
    same open file is the caller's own lock), else a new one. Kept open."""
    try:
        a, b = os.fstat(9), os.stat(LOCK)
        fd = 9 if (a.st_dev, a.st_ino) == (b.st_dev, b.st_ino) else None
    except OSError:
        fd = None
    if fd is None:
        fd = os.open(LOCK, os.O_WRONLY | os.O_CREAT | os.O_CLOEXEC, 0o600)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        return f'another proof holds {LOCK}'


def why_not(host):
    """Why this box isn't set up for the flood, or []."""
    if os.geteuid() != 0:
        return ['root only']
    why = [w for w in (testpins.nested(), lock()) if w]
    try:
        cfg = testpins.read(testpins.CFG)
        v = testpins.vm_of(cfg)
    except (OSError, ValueError) as e:
        return why + [f'{testpins.CFG}: {e}']
    p = testpins.pins(cfg)
    if not p or any(not k.startswith(testpins.PRE) for k in p):
        why.append(f'{testpins.CFG} must pin test keys only (setup.sh config): it pins {p or "none"}')
    if not os.path.exists(testpins.SAVE):
        why.append(f'the box\'s own jobs.toml isn\'t saved in {testpins.SAVE}')
    if v.get('host') != host:
        why.append(f'{testpins.CFG} names host {v.get("host")!r}, not {host!r}')
    up = v.get('net', {}).get('uplink')
    if up != 'k5up':
        why.append(f'[microvm.net]\'s uplink is {up!r}, not k5up (world.sh up; setup.sh net-on k5up ...): the floods are for this box only')
    link = subprocess.run(['ip', '-d', 'link', 'show', 'dev', 'k5up'], capture_output=True, text=True).stdout
    if 'veth' not in link or 'link-netns k5world' not in link:
        why.append('k5up isn\'t a veth into the k5world namespace (world.sh up)')
    route = subprocess.run(['ip', '-4', 'route', 'get', W], capture_output=True, text=True).stdout
    if ' dev k5up ' not in route + ' ':
        why.append(f'the route to {W} isn\'t by k5up: {" ".join(route.split()) or "none"}')
    if not why:
        r = rootplay.ask({'do': 'ready'})
        if 'public' not in json.dumps(rootplay.find(r, 'networks')):
            why.append(f'root doesn\'t offer public: {rootplay.find(r, "net_why") or rootplay.find(r, "why")}')
    return why


AGAIN = 60
clients = {'the other VM': Client(), 'the host': Client()}


def flood():
    cap = hostc = None
    try:
        cap = subprocess.Popen(['tcpdump', '-nn', '-S', '-l', '-i', 'k5up', 'tcp dst port 5002 and tcp[tcpflags] & tcp-push != 0'], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        victim = vm(['client', 40000, AGAIN], clients['the other VM'].sink)
        hostc = subprocess.Popen(['python3', '-u', HERE + '/world.py', 'client', '41000', str(AGAIN)], stdout=subprocess.PIPE)

        def pump():
            for l in hostc.stdout:
                clients['the host'].sink(1, l)

        threading.Thread(target=pump, daemon=True).start()
        time.sleep(6)
        # The quiet connections' next sequence numbers, which a reset must
        # carry: read off the uplink, where NAT changes neither them nor ports.
        seqs = {}
        cap.terminate()
        for l in cap.stdout:
            m = re.search(r'IP (\S+)\.(\d+) > 1\.2\.3\.4\.5002: .*seq \d+:(\d+)', l)
            if m:
                seqs[int(m[2])] = int(m[3])
        for who, src, sport in (('the other VM', victim.ip, 40002), ('the host', '1.2.3.1', 41002)):
            # A reset with a guessed sequence number proves nothing.
            if sport not in seqs:
                row(False, f"a reset from {who}'s address: its quiet connection's sequence number was seen on the uplink", str(seqs))
                continue
            s0 = entry(5002, sport)
            said = Client()
            a = vm(['rst', src, sport, '1.2.3.4', 5002, seqs[sport]], said.sink)
            a.thread.join(20)
            time.sleep(0.3)
            s1 = entry(5002, sport)
            release(a)
            row(said.sent()[0] == 3 and s0[0] == s1[0] == 'established', f"a reset from {who}'s address leaves {who}'s conntrack entry alone: {s0} -> {s1}", said.sent()[1])
        both = [victim.ip, '1.2.3.1']
        u0 = entry(5004, 40004)
        attack('spoofed packets', ['spoof', SECS, *both])
        for who, base in (('the other VM', 40000), ('the host', 41000)):
            row(entry(5001, base)[0] == 'established' and clients[who].said('STREAM') is None, f"spoofed packets: {who}'s stream goes on, its entry {entry(5001, base)}")
        me = victim.ip.rsplit('.', 1)
        # The attacker's own address isn't known before it starts: `frag` from
        # the whole range of the next seats covers it.
        own = [f'{me[0]}.{int(me[1]) + 4 * k}' for k in range(-3, 6) if 0 < int(me[1]) + 4 * k < 255]
        attack('fragments', ['frag', SECS, *dict.fromkeys(own + both)])
        neigh, fresh, _, k = attack('ARP requests', ['arp', SECS])
        row(k > 0 and neigh <= 2, f"ARP requests: the host remembers {neigh} neighbours on that VM's tap, of {k} requests")
        row(fresh >= SECS - 1, f'ARP requests: the host reached {fresh} of {SECS} neighbours it had not met')
        end = time.time() + 40
        while time.time() < end and not (clients['the other VM'].said('QUIET') and clients['the host'].said('QUIET')):
            time.sleep(0.5)
        for n, c in clients.items():
            row(c.said('QUIET') == 'QUIET alive', f"{n}'s quiet connection still works after the reset", str(c.said('QUIET')))
    finally:
        for p in (cap, hostc):
            if p and p.poll() is None:
                p.terminate()
                try:
                    p.wait(5)
                except subprocess.TimeoutExpired:
                    p.kill()
                    p.wait()


def main():
    global HOST, IMAGE, SRC
    HOST, IMAGE = sys.argv[1:3]
    why = why_not(HOST)
    if why:
        print('FAIL refused: ' + '; '.join(why), flush=True)
        return 1
    for n in (signal.SIGTERM, signal.SIGINT):
        if signal.getsignal(n) is not signal.SIG_IGN:
            signal.signal(n, cut)
    # One source folder for every VM: world.py alone.
    SRC = tempfile.mkdtemp(prefix='flood-')
    try:
        shutil.copy(HERE + '/world.py', SRC + '/world.py')
        flood()
    except Cut as e:
        row(False, f'cut off by {e}')
    except Exception as e:
        row(False, f'the flood ended early: {type(e).__name__}: {e}')
    finally:
        signal.signal(signal.SIGTERM, signal.SIG_IGN)
        signal.signal(signal.SIGINT, signal.SIG_IGN)
        for v in started:
            try:
                release(v)
            except Exception as e:
                row(False, f'VM {v.key} released', f'{type(e).__name__}: {e}')
        shutil.rmtree(SRC, ignore_errors=True)
    print(f'== flood: {bad} FAIL; {len(started)} VMs started, {len(released)} released', flush=True)
    return 1 if bad else 0


if __name__ == '__main__':
    sys.exit(main())
