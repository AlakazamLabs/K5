#!/usr/bin/env python3
"""A stand-in for rootplay.py in selftest.sh's copy of the proof: root's
executor as a log ($FAKE_LOG), the lease file as $FAKE_LEASES, Ready from
$FAKE_CFG (ready while it pins a test key; networks from $FAKE_NETWORKS).
A job sleeps $FAKE_JOB_SECS, then ends with code 0."""
import json, os, secrets, sys, time

LOG, CFG, LEASES = os.environ['FAKE_LOG'], os.environ['FAKE_CFG'], os.environ['FAKE_LEASES']


def log(*a):
    with open(LOG, 'a') as f:
        f.write(' '.join(map(str, a)) + '\n')


def find(v, name):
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


class Refused(Exception):
    def __init__(self, answer):
        super().__init__(json.dumps(answer))
        self.answer, self.code = answer, find(answer, 'code')


def tap_name(key):
    return 'k2v000000000000'


def make_grant(key, host, image, size='s', network='none', max_secs=60, account='acct-k5c-test', ws_key='0123456789abcdef', caches=(), issued_at=None, lives=300):
    return {'key': secrets.token_hex(16) + '-g1', 'host': host, 'account': account, 'ws_key': ws_key, 'caches': list(caches), 'size': size,
            'image': image, 'network': network, 'max_secs': max_secs, 'kid': key.kid}


def start_of(g):
    return dict(g)


def ask(job, fds=()):
    log('ask', job['do'], job.get('key', ''))
    if job['do'] == 'ready':
        pinned = 'test-only-' in open(CFG).read()
        return {'microvm': {'ready': pinned, 'networks': os.environ.get('FAKE_NETWORKS', 'none').split(','), 'why': None if pinned else 'no keys pinned'}}
    if job['do'] == 'vm_stop':
        return {'stopping': 'k2vm-' + job['key'] + '.service'}
    if job['do'] == 'vm_release':
        try:
            d = json.load(open(LEASES))
        except FileNotFoundError:
            d = {'leases': {}}
        for l in d['leases'].values():
            if l['key'] == job['key']:
                l['released'] = True
        with open(LEASES, 'w') as f:
            json.dump(d, f)
        return {'released': {'notes': []}}
    return {'error': {'code': 'bad_args'}}


class Vm:
    def __init__(self, grant, start=None):
        self.grant, self.key = grant, grant['key']
        self.own = {'key': self.key, 'account': grant['account'], 'ws_key': grant['ws_key']}
        self.ready = self.end = self.stats = None
        self.out, self.err = bytearray(), bytearray()
        self.t_started = self.t_ready = self.t_end = self.t_release = 0.0
        log('start', self.key)

    def job(self, argv, env=(), cwd='', timeout=60, src=None, cancel=None, sink=None, run=True):
        self.ready = {'up': True}
        log('job', self.key, *argv)
        time.sleep(float(os.environ.get('FAKE_JOB_SECS', '0')))
        self.end = {'kind': 'exit', 'code': 0}
        return self.end

    def release(self, stop=True):
        log('release', self.key)
        self.released = {'released': {}}
        return 0.0


def sign_image(key, m):
    return dict(m, kid=key.kid, sig='x')


if __name__ == '__main__':
    a = sys.argv[1:]
    if a[:1] == ['ready']:
        print(json.dumps(ask({'do': 'ready'}), indent=1))
    elif a[:1] == ['sign-image']:
        print(json.dumps(dict(json.load(open(a[1])), kid='test-only-selftest-image', sig='x')))
    else:
        sys.exit('selftest rootplay: ready or sign-image')
