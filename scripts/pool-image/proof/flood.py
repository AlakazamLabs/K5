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
Prints ok or FAIL a row, with the numbers before and during each flood."""
import json, os, re, subprocess, sys, tempfile, threading, time
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import ctdump, rootplay, testpins

HOST, IMAGE = sys.argv[1:3]
SECS = 15
sh = lambda c: subprocess.run(c, shell=True, capture_output=True, text=True).stdout
bad = 0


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
        """MB/s and the datagrams answered and asked, over that time."""
        t = [l.split()[2:] for at, l in self.lines if a <= at <= b and l.startswith('T ')]
        n = max(1, len(t))
        return round(sum(float(x[0]) for x in t) / n, 1), sum(int(x[1]) for x in t), sum(int(x[2]) for x in t)

    def said(self, w):
        return next((l for _, l in self.lines if l.startswith(w) and l != w + ' open'), None)


def vm(args, sink=None):
    """A VM of the class S running world.py with `args`, on a thread."""
    v = rootplay.Vm(rootplay.make_grant(testpins.key('grant'), HOST, IMAGE, network='public', max_secs=600))
    d = tempfile.mkdtemp()
    with open(d + '/world.py', 'w') as f:
        f.write(open(HERE + '/world.py').read())
    t = threading.Thread(target=lambda: v.job(['python3', '-u', 'world.py', *map(str, args)], timeout=500, src=d, sink=sink), daemon=True)
    t.start()
    while v.ready is None and t.is_alive():
        time.sleep(0.02)
    v.thread = t
    v.tap = rootplay.tap_name(v.key)
    gw = re.search(r'inet (10\.[0-9.]+)/30', sh(f'ip -4 addr show dev {v.tap}'))[1].split('.')
    v.ip = '.'.join(gw[:3] + [str(int(gw[3]) + 1)])
    return v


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
    sent = said.said('SENT') or 'nothing sent?'
    v.release()
    print(f'     {name}: {sent}; failed reassemblies +{snmp("ReasmFails") - f0}, reassembly memory up to {peak >> 10} KiB; conntrack {count0} -> {count1}')
    for n in clients:
        (b, bg, ba), (d, dg, da) = base[n], during[n]
        row(d >= b * 0.5 and dg >= da * 0.95, f'{name}: {n}: {b} MB/s before, {d} during; fragmented datagrams answered {bg}/{ba} before, {dg}/{da} during')
    return neigh, fresh, peak


AGAIN = 60
clients = {'the other VM': Client(), 'the host': Client()}
cap = subprocess.Popen(['tcpdump', '-nn', '-S', '-l', '-i', 'k5up', 'tcp dst port 5002 and tcp[tcpflags] & tcp-push != 0'], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
victim = vm(['client', 40000, AGAIN], clients['the other VM'].sink)
hostc = subprocess.Popen(['python3', '-u', HERE + '/world.py', 'client', '41000', str(AGAIN)], stdout=subprocess.PIPE)


def pump():
    for l in hostc.stdout:
        clients['the host'].sink(1, l)


threading.Thread(target=pump, daemon=True).start()
try:
    time.sleep(6)
    # The quiet connections' next sequence numbers, which a reset must
    # carry: read off the uplink, where NAT changes neither them nor ports.
    seqs = {}
    cap.terminate()
    for l in cap.stdout:
        m = re.search(r'IP (\S+)\.(\d+) > 1\.2\.3\.4\.5002: .*seq \d+:(\d+)', l)
        if m:
            seqs[int(m[2])] = int(m[3])
    if 40002 not in seqs or 41002 not in seqs:
        row(False, 'the quiet connections were seen', str(seqs))
    for who, src, sport in (('the other VM', victim.ip, 40002), ('the host', '1.2.3.1', 41002)):
        s0 = entry(5002, sport)
        a = vm(['rst', src, sport, '1.2.3.4', 5002, seqs.get(sport, 0)])
        a.thread.join(20)
        time.sleep(0.3)
        s1 = entry(5002, sport)
        a.release()
        row(s0[0] == s1[0] == 'established', f"a reset from {who}'s address leaves {who}'s conntrack entry alone: {s0} -> {s1}")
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
    neigh, fresh, _ = attack('ARP requests', ['arp', SECS])
    row(neigh <= 2, f"ARP requests: the host remembers {neigh} neighbours on that VM's tap")
    row(fresh >= SECS - 1, f'ARP requests: the host reached {fresh} of {SECS} neighbours it had not met')
    end = time.time() + 40
    while time.time() < end and not (clients['the other VM'].said('QUIET') and clients['the host'].said('QUIET')):
        time.sleep(0.5)
    for n, c in clients.items():
        row(c.said('QUIET') == 'QUIET alive', f"{n}'s quiet connection still works after the reset", str(c.said('QUIET')))
finally:
    hostc.kill()
    victim.release()
print(f'== flood: {bad} FAIL')
sys.exit(bad > 0)
