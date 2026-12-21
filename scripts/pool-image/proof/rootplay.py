#!/usr/bin/env python3
"""rootplay.py: start one microVM through root's k2-node executor and play
the node's side of the job. Root only, on a test box with no
tenants. matrix.py imports this; by hand:

  sign-image MANIFEST             sign manifest.unsigned.json with the box's TEST image key, print manifest.json
  ready                           root's Ready
  run --host ID --image VER [options] -- argv...
                                  a signed grant, VmStart, the job, VmStop, VmRelease

The real pool signs grants in the pool home and images with k2sign. The keys
here are testpins.py's: made on this box, for its test config only.
"""
import argparse, base64, hashlib, io, json, os, secrets, socket, struct, subprocess, sys, tarfile, tempfile, threading, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import testpins

SOCK = '/run/k2-node-admin.sock'
# crates/k5-guest-proto: the frame kinds each way.
HELLO, START, SECRETS, SRC, SRC_END, RUN, CANCEL = range(1, 8)
READY, OUT, STATS, EXIT, FAIL = 0x41, 0x42, 0x43, 0x44, 0x49


def signed(key, domain, parts):
    """k2_node_proto::crypto::sign_domain: the domain, a NUL, then each part
    with its length."""
    b = domain.encode() + b'\0' + b''.join(struct.pack('>I', len(p)) + p for p in (str(x).encode() for x in parts))
    with tempfile.NamedTemporaryFile() as f:
        f.write(b)
        f.flush()
        return base64.b64encode(subprocess.check_output(['openssl', 'dgst', '-sha256', '-sign', key, f.name])).decode()


def recvn(s, n):
    b = b''
    while len(b) < n:
        c = s.recv(n - len(b))
        if not c:
            raise RuntimeError('the executor closed the socket')
        b += c
    return b


def ask(job, fds=()):
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(300)
        s.connect(SOCK)
        r = json.dumps({'op': 'job', 'job': job}).encode()
        s.sendall(struct.pack('>I', len(r)) + r)
        if fds:
            socket.send_fds(s, [b'\0'], list(fds))
        return json.loads(recvn(s, struct.unpack('>I', recvn(s, 4))[0]))


def frame(k, p=b''):
    return struct.pack('>IB', len(p), k) + p


def tap_name(key):
    return 'k2v' + hashlib.sha256(b'k2-vm-tap-v1\0' + key.encode()).hexdigest()[:12]


def make_grant(key, host, image, size='s', network='none', max_secs=60, account='acct-k5c-test', ws_key='0123456789abcdef', caches=(), issued_at=None, lives=300):
    g = {'key': secrets.token_hex(16) + '-g1', 'host': host, 'account': account, 'ws_key': ws_key, 'caches': list(caches), 'size': size, 'image': image,
         'network': network, 'max_secs': max_secs, 'issued_at': issued_at or int(time.time()), 'kid': key.kid}
    g['expires_at'] = g['issued_at'] + lives
    g['sig'] = signed(key.pem, 'k2-pool-grant-v1', [g['key'], host, account, ws_key, len(g['caches']), *g['caches'], size, image, network, max_secs, g['issued_at'], g['expires_at'], key.kid])
    return g


def start_of(g):
    return {k: g[k] for k in ('key', 'size', 'image', 'network', 'account', 'ws_key', 'caches', 'max_secs')}


class Refused(Exception):
    """Root said no: .code is its stable code."""

    def __init__(self, answer):
        super().__init__(json.dumps(answer))
        self.answer = answer
        self.code = find(answer, 'code')


def find(v, name):
    """The first value of field `name` anywhere in an answer."""
    if isinstance(v, dict):
        if name in v:
            return v[name]
        v = list(v.values())
    if isinstance(v, list):
        for x in v:
            r = find(x, name)
            if r is not None:
                return r
    return None


class Vm:
    """One VM, from its grant to its release."""

    def __init__(self, grant, start=None):
        self.grant, self.key = grant, grant['key']
        self.own = {'key': self.key, 'account': grant['account'], 'ws_key': grant['ws_key']}
        near, self.ch = socket.socketpair(socket.AF_UNIX)
        self.t0 = time.time()
        try:
            a = ask({'do': 'vm_start', 'start': start or start_of(grant), 'grant': grant}, [near.fileno()])
        finally:
            near.close()
        self.t_started, self.answer = time.time() - self.t0, a
        self.t_ready = self.t_end = self.ready = self.end = self.stats = None
        self.out, self.err = bytearray(), bytearray()
        if 'vm_started' not in json.dumps(a):
            self.ch.close()
            raise Refused(a)

    def job(self, argv, env=(), cwd='', timeout=60, src=None, cancel=None, sink=None, run=True):
        """The node's whole side: send the job, read to the end. `sink(stream,
        bytes)` takes the output instead of self.out and self.err."""
        s = self.ch
        s.settimeout(timeout + 90)
        start = {'argv': list(argv), 'env': [list(e) for e in env], 'cwd': cwd, 'timeout_secs': timeout, 'secrets': False}
        b = io.BytesIO()
        with tarfile.open(fileobj=b, mode='w', format=tarfile.GNU_FORMAT) as t:
            if src:
                t.add(src, arcname='.')
        d = b.getvalue()
        try:
            s.sendall(frame(HELLO, b'{"proto":1}') + frame(START, json.dumps(start).encode()))
            for i in range(0, len(d), 262144):
                s.sendall(frame(SRC, d[i:i + 262144]))
            s.sendall(frame(SRC_END) + (frame(RUN) if run else b''))
        except OSError:
            pass  # the VM went away: the read below says so
        if cancel is not None:
            def send_cancel():
                try:
                    s.sendall(frame(CANCEL))
                except OSError:
                    pass
            tm = threading.Timer(cancel, send_cancel)
            tm.daemon = True
            tm.start()
        buf = bytearray()
        while self.end is None:
            try:
                c = s.recv(1 << 16)
            except ConnectionError:
                break
            if not c:
                break
            buf += c
            while len(buf) >= 5 and self.end is None:
                n, k = struct.unpack('>IB', buf[:5])
                if len(buf) < 5 + n:
                    break
                p = bytes(buf[5:5 + n])
                del buf[:5 + n]
                if k == OUT:
                    if sink:
                        sink(p[0], p[1:])
                    else:
                        (self.out if p[0] == 1 else self.err).extend(p[1:])
                elif k == READY:
                    self.t_ready, self.ready = time.time() - self.t0, json.loads(p)
                elif k == STATS:
                    self.stats = json.loads(p)
                elif k in (EXIT, FAIL):
                    self.end = dict(json.loads(p), kind='exit' if k == EXIT else 'fail')
        self.t_end = time.time() - self.t0
        return self.end

    def release(self, stop=True):
        """Stop it and wait until root says it is gone. The seconds it took."""
        self.ch.close()
        if stop:
            ask({'do': 'vm_stop', **self.own})
        t = time.time()
        while True:
            r = ask({'do': 'vm_release', **self.own})
            if 'stopping' not in json.dumps(r) or time.time() - t > 90:
                break
            time.sleep(0.02)
        self.released, self.t_release = r, time.time() - t
        if '"released"' not in json.dumps(r):
            raise RuntimeError(f'not released: {r}')
        return self.t_release


def sign_image(key, m):
    m = dict(m, kid=key.kid)
    p = [m['ver'], m['cmdline']]
    for k in ('kernel', 'rootfs', 'toolchain'):
        p += [m[k]['size'], m[k]['sha256']]
    m['sig'] = signed(key.pem, 'k2-pool-image-v1', p + [key.kid])
    return m


def main(av):
    if av[:1] == ['sign-image']:
        return print(json.dumps(sign_image(testpins.key('image'), json.load(open(av[1])))))
    if av[:1] == ['ready']:
        return print(json.dumps(ask({'do': 'ready'}), indent=1))
    # argparse can't take options before a `--` list: split it by hand.
    i = av.index('--') if '--' in av else len(av)
    av, argv = av[:i], av[i + 1:]
    a = argparse.ArgumentParser(usage=__doc__)
    a.add_argument('cmd', choices=['run'])
    for f in ('host', 'image'):
        a.add_argument('--' + f, required=True)
    a.add_argument('--size', default='s')
    a.add_argument('--network', default='none')
    a.add_argument('--timeout', type=int, default=60)
    a.add_argument('--cancel', type=float)
    a.add_argument('--cache', action='append', default=[])
    a.add_argument('--src')
    a.add_argument('--cwd', default='')
    a.add_argument('--env', action='append', default=[])
    o = a.parse_args(av)
    say = lambda *x: print('[host]', *x, file=sys.stderr, flush=True)

    def sink(stream, b):
        f = (sys.stdout if stream == 1 else sys.stderr).buffer
        f.write(b)
        f.flush()
    try:
        v = Vm(make_grant(testpins.key('grant'), o.host, o.image, size=o.size, network=o.network, max_secs=o.timeout, caches=o.cache))
    except Refused as e:
        say('refused:', e)
        return 3
    say(f'started in {v.t_started:.2f}s', json.dumps(v.answer))
    try:
        end = v.job(argv, env=[e.split('=', 1) for e in o.env], cwd=o.cwd, timeout=o.timeout, src=o.src, cancel=o.cancel, sink=sink)
        say(f'guest ready after {v.t_ready}s: {v.ready}')
        say(f'end after {v.t_end:.2f}s: {end}; stats {v.stats}')
    finally:
        v.release()
        say(f'released in {v.t_release:.2f}s: {json.dumps(v.released)}')
    if not end or end['kind'] == 'fail':
        return 5
    return 128 if end.get('code') is None else end['code']


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
