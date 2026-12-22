#!/usr/bin/env python3
"""testpins.py: the proof's throwaway keys and where they are pinned. The one
place for both: setup.sh, rootplay.py and matrix.py take every key from here.

A key's id says what it is and when it was made (`test-only-2026-12-17-grant`)
and is its file's name too. Everything secret is in $STATE (/root/k5-proof,
0700, root's), beside `jobs.toml`: the box's own, saved once before anything
is pinned and put back byte for byte at the end. (/etc/k2-node itself is
writable by a group, so the save isn't kept there.)

  check HOST       may the proof run here at all? Says why not, exits 1
  config HOST      save the box's jobs.toml, make the keys, pin `grant` and `image`
  restore          the box's own jobs.toml back
  put FILE         FILE's text as jobs.toml (read whole first)
  release          stop and release VMs a cut-off run left (the proof's own account only)
  forget           delete the keys, and every manifest.json they signed
  left             one line a check: nothing of the proof's keys is left
"""
import glob, json, os, re, subprocess, sys, time, tomllib
from collections import namedtuple

PRE = 'test-only-'
CFG = '/etc/k2-node/jobs.toml'
NODE_STATE = '/var/lib/k2node/state'
HERE = os.path.dirname(os.path.abspath(__file__))
STATE = os.environ.get('STATE', '/root/k5-proof')
KEYS, SAVE = STATE + '/keys', STATE + '/jobs.toml'
# grant and image are pinned for the run; each other one takes its place
# when setup.sh unpin shows that an unpinned key is worth nothing.
ROLES = ('grant', 'image', 'grant2', 'image2')
VM = '''
[microvm]
firecracker = "/usr/local/libexec/k2-vm/firecracker"
jailer = "/usr/local/libexec/k2-vm/jailer"
data_dir = "/srv/jailer"
'''
Key = namedtuple('Key', 'kid pem pub')


class No(Exception):
    pass


def read(p):
    with open(p) as f:
        return f.read()


def key(role):
    """The box's test key for `role`."""
    f = glob.glob(f'{KEYS}/{PRE}*-{role}.pem')
    if len(f) != 1:
        raise No(f'{len(f)} {role} keys in {KEYS}, not 1')
    return Key(os.path.basename(f[0])[:-4], f[0], f[0][:-4] + '.pub')


def make_keys():
    os.umask(0o077)
    os.makedirs(KEYS, exist_ok=True)
    for r in ROLES:
        if glob.glob(f'{KEYS}/{PRE}*-{r}.pem'):
            continue
        p = f'{KEYS}/{PRE}{time.strftime("%Y-%m-%d", time.gmtime())}-{r}'
        ec = subprocess.check_output(['openssl', 'ecparam', '-name', 'prime256v1', '-genkey', '-noout'])
        subprocess.run(['openssl', 'pkcs8', '-topk8', '-nocrypt', '-out', p + '.new'], input=ec, check=True)
        subprocess.check_call(['openssl', 'pkey', '-in', p + '.new', '-pubout', '-out', p + '.pub'])
        os.rename(p + '.new', p + '.pem')


def vm_of(text):
    return tomllib.loads(text).get('microvm', {})


def pins(text):
    v = vm_of(text)
    return [k.get('kid', '?') for k in v.get('grant_keys', []) + v.get('image_keys', [])]


def data_dir():
    for p in (SAVE, CFG):
        if os.path.exists(p) and 'data_dir' in vm_of(read(p)):
            return vm_of(read(p))['data_dir']
    return vm_of(VM)['data_dir']


def pinned(own, host, roles):
    """The box's own jobs.toml with the test keys for `roles` pinned and
    nothing else of it changed."""
    t = own.rstrip('\n') + '\n'
    if 'microvm' not in tomllib.loads(own):
        t += VM
    # The installer writes the empty lists out; a [[table]] can't follow one.
    t = re.sub(r'^(grant|image)_keys *= *\[ *\]\n', '', t, flags=re.M)
    if not vm_of(t).get('host'):
        t = re.sub(r'^host *= *""\n', '', t, flags=re.M)
        t = re.sub(r'^\[microvm\][^\n]*\n', lambda m: m[0] + f'host = {json.dumps(host)}\n', t, count=1, flags=re.M)
    for r in roles:
        k = key(r)
        t += f"\n[[microvm.{r.rstrip('2')}_keys]]\nkid = \"{k.kid}\"\npublic_key = '''\n{read(k.pub)}'''\n"
    was, now = tomllib.loads(own), tomllib.loads(t)
    want = {**vm_of(own or VM), **({} if 'microvm' in was else vm_of(VM)), 'host': host}
    got = dict(now.pop('microvm'))
    was.pop('microvm', None)
    lists = [[k['kid'] for k in got.pop(f'{n}_keys', [])] for n in ('grant', 'image')]
    want.pop('grant_keys', None), want.pop('image_keys', None)
    if (now, got, sorted(sum(lists, []))) != (was, want, sorted(key(r).kid for r in roles)):
        raise No(f'{CFG} has a form this script can\'t add keys to; nothing was changed')
    return t


def put(text):
    """In place: the file keeps its owner, mode and ACL."""
    with open(CFG, 'r+') as f:
        f.seek(0)
        f.write(text)
        f.truncate()
        f.flush()
        os.fsync(f.fileno())


def pin(host, *roles):
    """Pin exactly these, on top of the box's own file. Root reads it anew
    for every ask: no restart."""
    put(pinned(read(SAVE), host, roles))


def restore():
    put(read(SAVE))


def nested():
    """Why the host's nested virtualisation isn't known to be off (k2-node
    starts no VM then), or None. Nothing here changes it."""
    here = [m for m in ('kvm_intel', 'kvm_amd') if os.path.lexists(f'/sys/module/{m}')]
    if not here:
        return 'neither kvm_intel nor kvm_amd is loaded, so nothing says that nested virtualisation is off'
    for m in here:
        p = f'/sys/module/{m}/parameters/nested'
        try:
            v = read(p).strip()
        except OSError as e:
            return f'nested virtualisation: {p}: {e.strerror}'
        if v not in ('N', '0'):
            return (f'nested virtualisation is on ({p} is {v!r}): put `options {m} nested=0` in /etc/modprobe.d/{m}.conf '
                    f'and reload the module with no VM running (modprobe -r {m} && modprobe {m}), or reboot')


def check(host):
    why = []
    if os.geteuid() != 0:
        raise No('root only')
    own = read(CFG)
    real = [k for k in pins(own) if not k.startswith(PRE)]
    if real:
        why.append(f'{CFG} has keys that are not this proof\'s: {", ".join(real)}')
    if pins(own) and not real and not os.path.exists(SAVE):
        why.append(f'{CFG} has test pins but the box\'s own file isn\'t saved in {SAVE}')
    if not pins(own) and os.path.exists(SAVE) and read(SAVE) != own:
        why.append(f'{SAVE} is left from another run and differs from {CFG}: look at both, then remove it')
    for n in (STATE + '/net', STATE + '/net.new'):
        if os.path.lexists(n):
            why.append(f'{n} is left from another run with the network on: setup.sh unpin HOST VER puts it back')
    if os.path.exists(SAVE) and pins(read(SAVE)):
        why.append(f'{SAVE} itself has pinned keys')
    if vm_of(own).get('host') not in (None, '', host):
        why.append(f'this host is {vm_of(own)["host"]!r} in {CFG}, not {host!r}')
    for p in [NODE_STATE + '/controller.json', *glob.glob(NODE_STATE + '/servers/*')]:
        if os.path.exists(p):
            why.append(f'the node is enrolled with a server ({p})')
    r = subprocess.run(['k2-node', 'status'], capture_output=True, text=True)
    s = re.search(r'^state: *(.*)$', r.stdout, re.M)
    if not s or s[1] != 'unenrolled':
        why.append(f'the node doesn\'t say it is unenrolled: {s[1] if s else (r.stdout + r.stderr).strip()!r}')
    r = subprocess.run(['systemctl', 'list-units', '--all', '--plain', '--no-legend', 'k2vm-*', 'k2vmw-*'], capture_output=True, text=True)
    if r.returncode or r.stdout.strip():
        why.append(f'VM units are loaded: {r.stdout.split()[:1] or r.stderr}')
    if os.path.lexists(STATE) and (os.path.islink(STATE) or os.stat(STATE).st_uid or os.stat(STATE).st_mode & 0o77):
        why.append(f'{STATE} is not a folder only root can open')
    if n := nested():
        why.append(n)
    if why:
        raise No('; '.join(why))


def config(host):
    check(host)
    os.makedirs(STATE, mode=0o700, exist_ok=True)
    if not os.path.exists(SAVE):
        fd = os.open(SAVE + '.new', os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        with open(fd, 'w') as f:
            f.write(read(CFG))
            f.flush()
            os.fsync(f.fileno())
        os.rename(SAVE + '.new', SAVE)
    make_keys()
    pin(host, 'grant', 'image')
    print(f'pinned {", ".join(pins(read(CFG)))}; the box\'s own {CFG} is saved in {SAVE}')


def release():
    """VMs a cut-off run left: VmStop, then VmRelease until root says each is
    released (XFS frees a VM's blocks in the background, so this can take a
    while). Only leases of the account rootplay's grants name."""
    import rootplay
    acct, ws = (rootplay.make_grant.__defaults__[i] for i in (3, 4))
    try:
        leases = json.loads(read('/var/lib/k2-node-admin/vm-leases.json')).get('leases', {})
    except FileNotFoundError:
        return 0  # no lease file: root has leased nothing here
    bad = 0
    for l in (l for l in leases.values() if not l.get('released')):
        if (l.get('account'), l.get('ws_key')) != (acct, ws):
            print(f'FAIL VM {l["key"]} is not the proof\'s (account {l.get("account")!r}): left alone')
            bad += 1
            continue
        own = {'key': l['key'], 'account': acct, 'ws_key': ws}
        rootplay.ask({'do': 'vm_stop', **own})
        t = time.time()
        while 'released' not in json.dumps(r := rootplay.ask({'do': 'vm_release', **own})) and time.time() - t < 120:
            time.sleep(0.5)
        ok = '"released"' in json.dumps(r)
        bad += not ok
        print('ok  ' if ok else 'FAIL', f'a VM the cut-off run left, {l["key"]}: {r.get("state")} after {time.time() - t:.1f}s')
    return bad


def test_signed(manifest):
    try:
        return json.loads(read(manifest)).get('kid', '').startswith(PRE)
    except (OSError, ValueError):
        return False


def forget():
    for m in glob.glob(data_dir() + '/images/*/manifest.json'):
        if test_signed(m):
            os.remove(m)
            print(f'deleted {m}')
    for f in glob.glob(KEYS + '/*'):
        os.remove(f)
        print(f'deleted {f}')
    if os.path.isdir(KEYS):
        os.rmdir(KEYS)


def named(d, text):
    """What under `d` has PRE in its name or (`text`) in a file of up to 1 MiB,
    or is a private key."""
    def stop(e):
        raise e
    hits = []
    for at, dirs, files in os.walk(d, onerror=stop):
        for n in dirs + files:
            p = f'{at}/{n}'
            if PRE in n:
                hits.append(p)
            elif n in files and os.path.isfile(p) and os.stat(p).st_size <= 1 << 20:
                b = open(p, 'rb').read()
                if (text and PRE.encode() in b) or b'-----BEGIN ' in b and b'PRIVATE' + b' KEY-----' in b:
                    hits.append(p)
    return hits


def left():
    """The scripts and logs in the proof folder speak of the keys, so there
    only names and private keys count."""
    bad = 0

    def row(ok, what, saw):
        nonlocal bad
        bad += not ok
        print('ok  ' if ok else 'FAIL', f'{what}: {saw}', flush=True)
    for d, text in (('/etc/k2-node', True), (data_dir(), True), (HERE, False), (STATE, True)):
        if d == STATE and not os.path.exists(d):
            row(True, f'nothing named {PRE} in {d}', 'the folder is gone')
            continue
        try:
            h = named(d, text)
        except OSError as e:
            h = [str(e)]
        row(not h, f'nothing named {PRE} in {d}', ', '.join(h) or 'none')
    return bad


if __name__ == '__main__':
    try:
        f = {'check': check, 'config': config, 'restore': restore, 'put': lambda p: put(read(p)), 'release': release, 'forget': forget, 'left': left}[sys.argv[1]]
        sys.exit(1 if f(*sys.argv[2:]) else 0)
    except No as e:
        print(f'FAIL refused: {e}')
        sys.exit(1)
