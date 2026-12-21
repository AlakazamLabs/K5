#!/usr/bin/env python3
"""lock.py: write buildtools.lock and rootfs.lock: which .debs, by sha256.

Asks apt to resolve `packages.txt` on top of the pinned ubuntu-base, from the
archive snapshot in versions.env, with a private apt state (no root, nothing
installed). Run it on any Ubuntu 24.04 to move to a new snapshot; the builds
read only the lock files."""
import os, re, subprocess, sys, tarfile, tempfile, urllib.request
here = os.path.dirname(os.path.abspath(__file__))
env = dict(l.strip().split('=', 1) for l in open(f'{here}/versions.env') if '=' in l and l[0] != '#')
w = tempfile.mkdtemp()
for d in ('state/lists/partial', 'cache/archives/partial', 'etc/apt.conf.d', 'etc/preferences.d', 'log'):
    os.makedirs(f'{w}/{d}')
snap = f"https://snapshot.ubuntu.com/ubuntu/{env['SNAPSHOT']}"
open(f'{w}/etc/sources.list', 'w').write(''.join(
    f'deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] {snap} noble{s} main universe\n' for s in ('', '-updates', '-security')))

def apt(tool, status, *args):
    open(f'{w}/status', 'w').write(status)
    o = [f'Dir::State={w}/state', f'Dir::State::status={w}/status', f'Dir::Cache={w}/cache', f'Dir::Etc={w}/etc', f'Dir::Log={w}/log',
         'Dir::Etc::sourcelist=sources.list', 'Dir::Etc::sourceparts=/dev/null', 'APT::Architecture=amd64', 'APT::Architectures::=amd64',
         'APT::Install-Recommends=false', 'Acquire::Check-Valid-Until=false', 'APT::Sandbox::User=', 'Debug::NoLocking=1']
    return subprocess.run([tool] + [x for v in o for x in ('-o', v)] + list(args), check=True, stdout=subprocess.PIPE, text=True).stdout

def resolve(status, *args):
    out = apt('apt-get', status, '-y', '--print-uris', *args)
    names = [m.group(1) for m in re.finditer(r"^'[^']+/(?:pool/[^']+)' (\S+) \d+", out, re.M)]
    uris = re.findall(r"^'[^']+/(pool/[^']+)'", out, re.M)
    assert len(names) == len(uris)
    return uris

def shas():
    idx = {}
    for f in os.listdir(f'{w}/state/lists'):
        if f.endswith('_Packages') or '_Packages.' in f:
            t = subprocess.run(['/usr/lib/apt/apt-helper', 'cat-file', f'{w}/state/lists/{f}'], check=True, stdout=subprocess.PIPE, text=True).stdout
            for st in t.split('\n\n'):
                k = dict(l.split(': ', 1) for l in st.splitlines() if re.match(r'(Filename|SHA256): ', l))
                if len(k) == 2:
                    idx[k['Filename']] = k['SHA256']
    return idx

def write(name, uris, idx):
    with open(f'{here}/{name}', 'w') as f:
        f.write(f"# {name}: written by lock.py from snapshot {env['SNAPSHOT']}.\n")
        for u in sorted(set(uris)):
            f.write(f'{idx[urllib.request.unquote(u)]}  {u}\n')
    print(name, len(set(uris)), 'packages')

base = f'{w}/base.tar.gz'
urllib.request.urlretrieve(env['BASE_URL'], base)
got = subprocess.run(['sha256sum', base], stdout=subprocess.PIPE, text=True).stdout.split()[0]
assert got == env['BASE_SHA256'], got
status = tarfile.open(base).extractfile('./var/lib/dpkg/status' if './var/lib/dpkg/status' in tarfile.open(base).getnames() else 'var/lib/dpkg/status').read().decode()
apt('apt-get', status, 'update')
idx = shas()
pk = [l.split('#')[0].split() for l in open(f'{here}/packages.txt')]
pk = [p for l in pk for p in l]
write('rootfs.lock', resolve(status, 'dist-upgrade') + resolve(status, 'install', *pk), idx)
# The build tools: exactly these, on a node that has the rest.
bt = ['flex', 'bison', 'm4', 'libelf-dev', 'libelf1t64', 'libfl2', 'libzstd-dev', 'zlib1g-dev', 'libarchive-dev', 'libarchive13t64']
write('buildtools.lock', [u for u in resolve('', 'install', *bt) if re.sub(r'_.*', '', u.rsplit('/', 1)[1]) in bt], idx)
