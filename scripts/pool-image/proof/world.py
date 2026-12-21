#!/usr/bin/env python3
"""world.py: both ends of the traffic for flood.py, on the box, in a VM and
in the namespace world.sh makes. Everything goes to 1.2.3.4, which exists only
there.

  serve                 5001 streams bytes, 5002 echoes, 5004/udp answers any
                        datagram with one of 4,000 bytes (so it comes in
                        fragments)
  client BASE AGAIN     the measured side, until killed: a stream (from port
                        BASE), a quiet connection (BASE+2) that says something
                        again AGAIN s in, and 20 datagrams a second (BASE+4).
                        A line a second: `T <s> <MB/s> <answers> <asked>`
  rst SRC SPORT DST DPORT SEQ     one TCP reset with that source
  spoof SECS SRC...     packets from other addresses, as fast as it can
  frag SECS SRC...      first fragments of packets that never complete
  arp SECS              ARP requests to the gateway, each from another address
"""
import os, random, socket, struct, sys, threading, time

W = '1.2.3.4'


def serve():
    def lsn(port):
        s = socket.socket()
        s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        s.bind(('', port))
        s.listen(64)
        return s

    def stream(c):
        b = b'x' * 65536
        try:
            while True:
                c.sendall(b)
        except OSError:
            c.close()

    def echo(c):
        try:
            while d := c.recv(4096):
                c.sendall(d)
        except OSError:
            pass
        c.close()

    def accept(s, f):
        while True:
            threading.Thread(target=f, args=(s.accept()[0],), daemon=True).start()
    for port, f in ((5001, stream), (5002, echo)):
        threading.Thread(target=accept, args=(lsn(port), f), daemon=True).start()
    u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    u.bind((W, 5004))
    print('serving', flush=True)
    while True:
        d, a = u.recvfrom(100)
        u.sendto(d + b'y' * (4000 - len(d)), a)


def client(base, again):
    n = {'bytes': 0, 'got': 0, 'asked': 0}

    def conn(sport, port):
        s = socket.socket()
        s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        s.bind(('', sport))
        s.settimeout(10)
        s.connect((W, port))
        return s

    def stream():
        s = conn(base, 5001)
        try:
            while d := s.recv(1 << 16):
                n['bytes'] += len(d)
            print('STREAM closed', flush=True)
        except OSError as e:
            print('STREAM', type(e).__name__, flush=True)

    def quiet():
        time.sleep(3)  # so a capture started after the client sees it whole
        s = conn(base + 2, 5002)
        s.sendall(b'hello')
        s.recv(100)
        print('QUIET open', flush=True)
        time.sleep(again)
        try:
            s.sendall(b'again')
            print('QUIET', 'alive' if s.recv(100) == b'again' else 'closed', flush=True)
        except OSError as e:
            print('QUIET lost:', type(e).__name__, flush=True)

    def dgrams():
        u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        u.bind(('', base + 4))
        u.settimeout(0.5)

        def rx():
            while True:
                try:
                    n['got'] += len(u.recv(8192)) == 4000
                except OSError:
                    pass
        threading.Thread(target=rx, daemon=True).start()
        while True:
            u.sendto(b'?', (W, 5004))
            n['asked'] += 1
            time.sleep(0.05)
    for f in (stream, quiet, dgrams):
        threading.Thread(target=f, daemon=True).start()
    t0, was = time.time(), dict(n)
    while True:
        time.sleep(1)
        now = dict(n)
        print('T', round(time.time() - t0), round((now['bytes'] - was['bytes']) / 1e6, 1), now['got'] - was['got'], now['asked'] - was['asked'], flush=True)
        was = now


def csum(b):
    b += b'\0' * (len(b) % 2)
    s = sum(struct.unpack(f'>{len(b) // 2}H', b))
    while s >> 16:
        s = (s & 0xffff) + (s >> 16)
    return ~s & 0xffff


def ip(src, dst, proto, body, ident=0, off=0):
    return struct.pack('>BBHHHBBH4s4s', 0x45, 0, 20 + len(body), ident, off, 64, proto, 0, socket.inet_aton(src), socket.inet_aton(dst)) + body


def tcp(src, sport, dst, dport, seq, flags):
    h = struct.pack('>HHIIBBHHH', sport, dport, seq & 0xffffffff, 0, 5 << 4, flags, 0, 0, 0)
    c = csum(socket.inet_aton(src) + socket.inet_aton(dst) + struct.pack('>BBH', 0, 6, 20) + h)
    return h[:16] + struct.pack('>H', c) + h[18:]


def raw():
    s = socket.socket(socket.AF_INET, socket.SOCK_RAW, socket.IPPROTO_RAW)
    s.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 1 << 20)
    return s


def flood(secs, packets):
    """`packets`: a few thousand ready ones, sent round and round."""
    def one():
        s, end, k = raw(), time.time() + secs, 0
        while time.time() < end:
            for p in packets:
                try:
                    s.sendto(p, (W, 0))
                    k += 1
                except OSError:
                    time.sleep(0.0005)
        total.append(k)
    total = []
    ts = [threading.Thread(target=one) for _ in range(2)]
    [t.start() for t in ts]
    [t.join() for t in ts]
    print('SENT', sum(total), 'in', secs, 's', flush=True)


def main(a):
    if a[0] == 'serve':
        serve()
    elif a[0] == 'client':
        client(int(a[1]), float(a[2]))
    elif a[0] == 'rst':
        src, sport, dst, dport, seq = a[1], int(a[2]), a[3], int(a[4]), int(a[5])
        s = raw()
        for _ in range(3):
            s.sendto(ip(src, dst, 6, tcp(src, sport, dst, dport, seq, 4)), (W, 0))
        print('SENT 3', flush=True)
    elif a[0] == 'spoof':
        r = random.Random(1)
        ps = []
        for src in a[2:]:
            for base in (40000, 41000):
                ps += [ip(src, W, 6, tcp(src, base + o, W, p, r.getrandbits(32), f)) for o, p in ((0, 5001), (2, 5002)) for f in (4, 16, 17, 2) for _ in range(40)]
                ps += [ip(src, W, 17, struct.pack('>HHHH', base + 4, 5004, 9, 0) + b'?')] * 40
            ps += [ip(src, W, 17, struct.pack('>HHHH', r.randrange(1024, 65535), r.randrange(1, 65535), 9, 0) + b'?') for _ in range(400)]
        flood(float(a[1]), ps)
    elif a[0] == 'frag':
        ps = [ip(src, W, 17, struct.pack('>HHHH', 5000, 5000, 60000, 0) + b'z' * 1400, i, 0x2000) for src in a[2:] for i in range(1, 8000)]
        flood(float(a[1]), ps)
    elif a[0] == 'arp':
        s = socket.socket(socket.AF_PACKET, socket.SOCK_RAW)
        s.bind(('eth0', 0))
        mac = open('/sys/class/net/eth0/address').read().strip()
        m = bytes.fromhex(mac.replace(':', ''))
        me = socket.inet_ntoa(m[2:])
        gw = socket.inet_aton('.'.join(me.split('.')[:3] + [str(int(me.split('.')[3]) - 1)]))
        end, k = time.time() + float(a[1]), 0
        while time.time() < end:
            for i in range(1, 4000):
                s.send(b'\xff' * 6 + m + struct.pack('>HHHBBH', 0x0806, 1, 0x0800, 6, 4, 1) + m + struct.pack('>I', (11 << 24) + i) + b'\0' * 6 + gw)
                k += 1
        print('SENT', k, 'in', a[1], 's', flush=True)
    else:
        sys.exit(__doc__)


if __name__ == '__main__':
    main(sys.argv[1:])
