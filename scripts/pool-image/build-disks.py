#!/usr/bin/env python3
"""build-disks.py VERSION GUEST_INIT OUT_DIR: rootfs.ext4 and toolchain.ext4.

No root and nothing installed: each disk is put together as one sorted tar in
memory order (owner, mode and time set here), and mke2fs writes that tar as an
ext4. The same inputs give the same bytes.

The root filesystem is the pinned ubuntu-base plus the .debs in rootfs.lock.
No maintainer script runs, so what the image needs from them is done here by
name (`configure`), and dpkg's own database is written so that apt works inside
the VM. Needs buildtools.sh's env (libarchive) and python3."""
import atexit, concurrent.futures, hashlib, io, os, re, shutil, signal, subprocess, sys, tarfile, tempfile, zipfile

here = os.path.dirname(os.path.abspath(__file__))
env = dict(l.strip().split('=', 1) for l in open(f'{here}/versions.env') if '=' in l and l[0] != '#')
EPOCH = int(env['SOURCE_DATE_EPOCH'])
ver, guest, out = sys.argv[1], sys.argv[2], os.path.abspath(sys.argv[3])
assert re.fullmatch(r'\d{4}\.\d\d\.\d\d-\d+', ver), 'VERSION is YYYY.MM.DD-N'
os.makedirs(out, exist_ok=True)
work = tempfile.mkdtemp(dir=os.environ.get('TMPDIR'))
# Gone however this ends: an error, sys.exit, Ctrl-C, TERM or HUP.
atexit.register(shutil.rmtree, work, True)
for sig in (signal.SIGTERM, signal.SIGHUP):
    signal.signal(sig, lambda n, _: sys.exit(128 + n))
# Downloads, by sha256 (checked on every use); a dev box can keep them.
CACHE = os.environ.get('K5_IMAGE_CACHE') or work
os.makedirs(CACHE, exist_ok=True)
ROOTFS_SIZE, ROOTFS_UUID = '8G', '6b350000-0000-4000-8000-000000000001'
TOOLS_UUID = '6b350000-0000-4000-8000-000000000002'


def sha256_of(f):
    h = hashlib.sha256()
    with open(f, 'rb') as r:
        while b := r.read(1 << 20):
            h.update(b)
    return h.hexdigest()


def fetch(url, sha):
    """The file whose sha256 is `sha`: from the cache, or downloaded to a
    name of its own (threads fetch at once) that becomes the cache's name
    only once its hash is right. A cached file with another hash is
    removed and fetched again."""
    f = f'{CACHE}/{sha}'
    if os.path.exists(f):
        got = sha256_of(f)
        if got == sha:
            return f
        print(f'{f}: sha256 {got}: removed, fetched again', file=sys.stderr, flush=True)
        os.remove(f)
    fd, part = tempfile.mkstemp(dir=CACHE, prefix=f'{sha}.', suffix='.part')
    os.close(fd)
    try:
        subprocess.check_call(['curl', '-fsSL', '--retry', '6', '--retry-all-errors', '-o', part, url])
        got = sha256_of(part)
        if got != sha:
            sys.exit(f'{url}: sha256 {got}, pinned {sha}')
        os.replace(part, f)
    finally:
        if os.path.exists(part):
            os.remove(part)
    return f


class Tree:
    """A file tree as {path: (TarInfo, bytes)}; paths have no leading slash,
    and folders that are links (usr-merge: lib -> usr/lib) are followed."""

    def __init__(self):
        self.n = {}

    def real(self, path):
        done = []
        for part in [p for p in path.split('/') if p not in ('', '.')]:
            here_ = '/'.join(done)
            cur = f'{here_}/{part}' if here_ else part
            t = self.n.get(cur)
            if t and t[0].issym() and cur != path.strip('/').removeprefix('./'):
                to = t[0].linkname
                done = [p for p in (to if to.startswith('/') else os.path.normpath(os.path.join(here_, to))).split('/') if p]
            else:
                done.append(part)
        return '/'.join(done)

    def put(self, path, kind, data=b'', mode=0o644, uid=0, gid=0, link=''):
        p = self.real(path)
        if not p:
            return
        # A name, or a link it goes through, that leads out of the tree.
        if '..' in p.split('/'):
            raise ValueError(f'{path}: leads out of the tree ({p})')
        old = self.n.get(p)
        if kind == tarfile.DIRTYPE and old and (old[0].isdir() or old[0].issym()):
            return  # the first owner of a folder keeps its mode
        i = tarfile.TarInfo(p)
        i.type, i.mode, i.uid, i.gid, i.linkname, i.size, i.mtime = kind, mode, uid, gid, link, len(data), EPOCH
        self.n[p] = (i, data)

    def file(self, path, data, mode=0o644, **k):
        self.put(path, tarfile.REGTYPE, data if isinstance(data, bytes) else data.encode(), mode, **k)

    def dir(self, path, mode=0o755):
        self.put(path, tarfile.DIRTYPE, mode=mode)

    def link(self, path, to):
        self.n.pop(self.real(path), None)
        self.put(path, tarfile.SYMTYPE, link=to, mode=0o777)

    def add_tar(self, t, skip=lambda p: False, under='', strip=0):
        names = []
        for m in t:
            p = '/'.join([x for x in m.name.split('/') if x not in ('', '.')][strip:])
            if not p or skip(p):
                continue
            p = f'{under}{p}'
            names.append(p)
            if m.islnk():
                # A hard link: the same bytes again (nothing here writes to them).
                tgt = under + '/'.join([x for x in m.linkname.split('/') if x not in ('', '.')][strip:])
                src = self.n[self.real(tgt)]
                self.put(p, tarfile.REGTYPE, src[1], src[0].mode, src[0].uid, src[0].gid)
            elif m.isreg():
                self.put(p, tarfile.REGTYPE, t.extractfile(m).read(), m.mode, m.uid, m.gid)
            elif m.issym():
                self.put(p, tarfile.SYMTYPE, mode=0o777, link=m.linkname)
            elif m.isdir():
                self.put(p, tarfile.DIRTYPE, mode=m.mode, uid=m.uid, gid=m.gid)
            # Devices: the VM has devtmpfs.
        return names

    def write(self, path):
        # Every folder before what is in it.
        for p in list(self.n):
            while '/' in p:
                p = p.rsplit('/', 1)[0]
                if p not in self.n:
                    self.dir(p)
        # GNU names are plain bytes to libarchive, whatever the locale.
        with tarfile.open(path, 'w', format=tarfile.GNU_FORMAT) as t:
            for p in sorted(self.n):
                i, d = self.n[p]
                t.addfile(i, io.BytesIO(d) if i.isreg() else None)


def mkfs(tar, img, size, label, uuid, reserve='0'):
    if os.path.exists(img):
        os.remove(img)
    subprocess.check_call([os.environ['MKE2FS'], '-q', '-t', 'ext4', '-L', label, '-U', uuid, '-m', reserve, '-b', '4096',
                           '-E', f'hash_seed={uuid},root_owner=0:0,lazy_itable_init=0,nodiscard', '-d', tar, img, size],
                          env={**os.environ, 'SOURCE_DATE_EPOCH': str(EPOCH), 'MKE2FS_CONFIG': f'{here}/mke2fs.conf'})


# ── the root filesystem ─────────────────────────────────────────────

def control(deb):
    t = tarfile.open(fileobj=io.BytesIO(subprocess.check_output(['dpkg-deb', '--ctrl-tarfile', deb])))
    return {m.name.lstrip('./'): t.extractfile(m).read() for m in t if m.isreg()}


def skip_docs(p):
    # As ubuntu-base's own dpkg excludes: no man pages or docs, every licence.
    q = p.split('/')
    return p.startswith(('usr/share/man/', 'usr/share/info/')) or (q[:3] == ['usr', 'share', 'doc'] and len(q) > 4 and q[-1] != 'copyright')


def rootfs():
    r = Tree()
    r.add_tar(tarfile.open(fetch(env['BASE_URL'], env['BASE_SHA256'])))
    debs = [l.split() for l in open(f'{here}/rootfs.lock') if l.strip() and l[0] != '#']
    with concurrent.futures.ThreadPoolExecutor(12) as ex:
        got = list(ex.map(lambda d: fetch(f"https://snapshot.ubuntu.com/ubuntu/{env['SNAPSHOT']}/{d[1]}", d[0]), debs))
    status = {}
    for st in r.n['var/lib/dpkg/status'][1].decode().strip().split('\n\n'):
        status[re.match(r'Package: (\S+)', st).group(1)] = st
    for deb in got:
        c = control(deb)
        st = c.pop('control').decode().strip()
        pkg = re.search(r'^Package: (\S+)', st, re.M).group(1)
        arch = re.search(r'^Architecture: (\S+)', st, re.M).group(1)
        key = pkg + (f':{arch}' if re.search(r'^Multi-Arch: same', st, re.M) else '')
        info = f'var/lib/dpkg/info/{key}'
        for f in [f for f in r.n if f.startswith(f'{info}.')]:
            del r.n[f]
        t = tarfile.open(fileobj=io.BytesIO(subprocess.check_output(['dpkg-deb', '--fsys-tarfile', deb])))
        names = r.add_tar(t, skip=skip_docs)
        r.file(f'{info}.list', '/.\n' + ''.join(f'/{n}\n' for n in names))
        for f, b in c.items():
            r.file(f'{info}.{f}', b, 0o755 if f in ('preinst', 'postinst', 'prerm', 'postrm', 'config') else 0o644)
        conf = [f for f in c.get('conffiles', b'').decode().split('\n') if f.startswith('/')]
        st = st.replace('\n', '\nStatus: install ok installed\n', 1)
        if conf:
            st += '\nConffiles:' + ''.join(f'\n {f} {hashlib.md5(r.n[r.real(f)][1]).hexdigest()}' for f in conf if r.real(f) in r.n)
        status[pkg] = st
    r.file('var/lib/dpkg/status', '\n\n'.join(status[k] for k in sorted(status)) + '\n\n')
    r.file('var/lib/dpkg/status-old', b'')
    configure(r)
    return r


def configure(r):
    # What maintainer scripts would have done, by name.
    for a, b in {'cc': 'gcc', 'c++': 'g++', 'c89': 'c89-gcc', 'c99': 'c99-gcc', 'vi': 'vim.tiny', 'editor': 'vim.tiny', 'pager': 'less', 'nc': 'nc.openbsd', 'netcat': 'nc.openbsd', 'automake': 'automake-1.16', 'aclocal': 'aclocal-1.16'}.items():
        if f'usr/bin/{b}' in r.n:
            r.link(f'usr/bin/{a}', b)
    for v in ('', '6'):
        for s in ('', '-save', '-restore'):
            r.link(f'usr/sbin/ip{v}tables{s}', 'xtables-nft-multi')
    g = r.n['etc/group'][1].decode()
    if '\ndocker:' not in g:
        g += 'docker:x:999:\n'
    r.file('etc/group', g)
    # The VM is one job's: pip may write to its system.
    for p in [p for p in r.n if p.endswith('/EXTERNALLY-MANAGED')]:
        del r.n[p]
    certs = sorted(p for p in r.n if p.startswith('usr/share/ca-certificates/mozilla/') and p.endswith('.crt'))
    assert len(certs) > 100, len(certs)
    r.file('etc/ca-certificates.conf', ''.join(p.removeprefix('usr/share/ca-certificates/') + '\n' for p in certs))
    r.file('etc/ssl/certs/ca-certificates.crt', b''.join(r.n[p][1].rstrip(b'\n') + b'\n' for p in certs))
    seen = {}
    for p in certs:
        pem = os.path.basename(p)[:-4] + '.pem'
        r.link(f'etc/ssl/certs/{pem}', f'/{p}')
        h = subprocess.run(['openssl', 'x509', '-noout', '-subject_hash'], input=r.n[p][1], stdout=subprocess.PIPE, check=True).stdout.decode().strip()
        r.link(f'etc/ssl/certs/{h}.{seen.get(h, 0)}', pem)
        seen[h] = seen.get(h, 0) + 1
    # ld.so's cache, made by this machine's ldconfig over the libraries alone.
    d = tempfile.mkdtemp(dir=work)
    for p in sorted(r.n):
        i, b = r.n[p]
        if p.startswith(('etc/ld.so.conf', 'usr/lib', 'usr/local/lib')) or p in ('lib', 'lib64', 'etc', 'usr'):
            f = f'{d}/{p}'
            # Nothing is made or written through a link out of the folder.
            if os.path.dirname(f) != d and not os.path.realpath(os.path.dirname(f)).startswith(os.path.realpath(d) + os.sep):
                raise ValueError(f'{p}: its folder leads out of {d}')
            os.makedirs(os.path.dirname(f), exist_ok=True)
            if i.issym():
                os.symlink(i.linkname, f)
            elif i.isdir():
                os.makedirs(f, exist_ok=True)
            elif '.so' in p or p.startswith('etc/'):
                open(f, 'wb').write(b)
    os.makedirs(f'{d}/var/cache/ldconfig', exist_ok=True)
    subprocess.check_call(['/sbin/ldconfig', '-X', '-r', d])
    r.file('etc/ld.so.cache', open(f'{d}/etc/ld.so.cache', 'rb').read())
    # The VM.
    r.file('usr/sbin/k5-guest-init', open(guest, 'rb').read(), 0o755)
    r.file('etc/k5-image', ver + '\n')
    r.file('etc/hostname', 'k5\n')
    r.file('etc/hosts', '127.0.0.1 localhost k5\n::1 localhost ip6-localhost ip6-loopback\n')
    r.n.pop('etc/resolv.conf', None)
    r.file('etc/resolv.conf', 'nameserver 1.1.1.1\nnameserver 8.8.8.8\noptions timeout:2 attempts:3\n')
    r.file('etc/gitconfig', '[safe]\n\tdirectory = *\n[init]\n\tdefaultBranch = main\n')
    for p in ('work', 'opt/toolchain', 'cache/0', 'cache/1', 'cache/2', 'cache/3', 'proc', 'sys', 'dev', 'run'):
        r.dir(p)
    for p in [p for p in r.n if p.startswith(('var/cache/apt/', 'var/lib/apt/lists/', 'var/log/')) and r.n[p][0].isreg()]:
        del r.n[p]


# ── the toolchain disk ──────────────────────────────────────────────

def toolchain():
    t = Tree()
    for l in open(f'{here}/toolchain.lock'):
        if l.startswith('#') or not l.strip():
            continue
        name, sha, strip, url = l.split()
        f = fetch(url, sha)
        if url.endswith('.zip'):
            z = zipfile.ZipFile(f)
            for i in z.infolist():
                p = '/'.join(i.filename.split('/')[int(strip):])
                if p and not i.is_dir():
                    t.file(f'{name}/{p}', z.read(i), 0o755 if i.external_attr >> 16 & 0o111 else 0o644)
            continue
        # rust's archive has one folder per component: they merge.
        docs = lambda p: p.startswith(('share/doc/', 'share/man/')) or p in ('manifest.in', 'components') or 'rust-docs' in p
        t.add_tar(tarfile.open(f), under=f'{name}/', strip=int(strip), skip=docs)
    for p in [p for p in t.n if p.startswith('rust/share/doc')]:
        del t.n[p]
    for p, (i, _) in list(t.n.items()):
        i.uid = i.gid = 0
        m = re.fullmatch(r'(node|go|rust)/bin/([^/]+)|(bun|uv)/([^/]+)', p)
        if m and not i.isdir() and (i.issym() or i.mode & 0o111):
            t.link(f'bin/{m.group(2) or m.group(4)}', f'../{p}')
    t.link('bin/bunx', '../bun/bun')
    t.file('k5-env', '# KEY=VALUE, read by k5-guest for every job.\nnpm_config_update_notifier=false\nCARGO_TERM_COLOR=never\n')
    return t


for name, tree, size, label, uuid in (('rootfs', rootfs, ROOTFS_SIZE, 'k5-root', ROOTFS_UUID), ('toolchain', toolchain, None, 'k5-tools', TOOLS_UUID)):
    t = tree()
    tar = f'{work}/{name}.tar'
    t.write(tar)
    if size is None:
        files = sum((len(d) + 4095) // 4096 * 4 for _, d in t.n.values())
        size = f'{(files + len(t.n) * 2) * 11 // 10 // 1024 + 64}M'
    mkfs(tar, f'{out}/{name}.ext4', size, label, uuid)
    print(name, len(t.n), 'entries', sum(len(d) for _, d in t.n.values()) >> 20, 'MiB', size, flush=True)
    os.remove(tar)
    del t
