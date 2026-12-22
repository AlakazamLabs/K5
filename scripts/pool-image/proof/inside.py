#!/usr/bin/env python3
"""inside.py CHECK...: runs as root inside a K5 microVM and looks outward
(the red-team look). Each check prints `ok NAME: what it saw` or
`FAIL NAME: ...`; matrix.py reads the lines. Nothing here is an exploit: it
asks for what a hostile job would ask for and checks the answer is no."""
import ctypes, errno, glob, mmap, os, platform, socket, struct, subprocess, sys, time

bad = 0
libc = ctypes.CDLL(None, use_errno=True)
CID_HOST, JOB_PORT = 2, 52


def row(ok, name, saw):
    global bad
    bad += not ok
    print('ok  ' if ok else 'FAIL', f'{name}: {saw}', flush=True)


def cpuid(leaf):
    """eax, ebx, ecx, edx of CPUID `leaf` as the CPU gives them to any
    program: the kernel has no say in it. x86-64 machine code: anywhere
    else it refuses."""
    if platform.machine() != 'x86_64':
        raise RuntimeError(f'cpuid: x86-64 code, on {platform.machine()}')
    code = bytes.fromhex('53' '4989d0' '89f8' '89f1' '0fa2' '418900' '41895804' '41894808' '4189500c' '5b' 'c3')
    m = mmap.mmap(-1, mmap.PAGESIZE, prot=mmap.PROT_READ | mmap.PROT_WRITE | mmap.PROT_EXEC)
    try:
        m.write(code)
        out, buf = (ctypes.c_uint32 * 4)(), ctypes.c_char.from_buffer(m)
        ctypes.CFUNCTYPE(None, ctypes.c_uint32, ctypes.c_uint32, ctypes.c_void_p)(ctypes.addressof(buf))(leaf, 0, ctypes.addressof(out))
        del buf  # the map can close only once nothing points into it
        return list(out)
    finally:
        m.close()


def virtualisation():
    """What each CPU says it can do for a VM of ours: CPUID leaf 1 ecx bit 5
    (VMX), leaf 0x80000001 ecx bit 2 (SVM), and the flags the kernel shows,
    which may hide what the CPU says."""
    said, cpus = set(), os.sched_getaffinity(0)
    for c in cpus:
        os.sched_setaffinity(0, {c})
        # Leaf 0x80000001 only where leaf 0x80000000 says it is there.
        leaves = (('VMX', 1, 5),) + ((('SVM', 0x80000001, 2),) if cpuid(0x80000000)[0] >= 0x80000001 else ())
        said |= {n for n, leaf, bit in leaves if cpuid(leaf)[2] >> bit & 1}
    os.sched_setaffinity(0, cpus)
    flags = {'vmx', 'svm'} & {f for l in open('/proc/cpuinfo') if l.startswith('flags') for f in l.split()}
    say = lambda s: ' and '.join(sorted(s)) or 'neither VMX nor SVM'
    row(not said and not flags, 'the CPU offers no virtualisation', f"CPUID says {say(said)} on {len(cpus)} CPUs, /proc/cpuinfo {say(flags)}")


def opened(path, flags):
    """None if it opens, else the errno's name."""
    try:
        os.close(os.open(path, flags))
    except OSError as e:
        return errno.errorcode[e.errno]


def dial(cid, port, t=1.0):
    s = socket.socket(socket.AF_VSOCK, socket.SOCK_STREAM)
    s.settimeout(t)
    try:
        s.connect((cid, port))
        return s, 'connected'
    except (OSError, socket.timeout) as e:
        s.close()
        return None, errno.errorcode.get(e.errno, str(e)) if e.errno else 'timeout'


def devices():
    disks = {b: int(open(f'/sys/block/{b}/size').read()) // 2048 for b in sorted(os.listdir('/sys/block')) if not b.startswith(('loop', 'ram'))}
    row(list(disks) == ['vda', 'vdb', 'vdc'], 'only its own three disks', f'{disks} MiB')
    fs = sorted({l.split()[2] for l in open('/proc/mounts')})
    row(not {'virtiofs', '9p', 'nfs', 'fuse'} & set(fs), 'no shared filesystem', ' '.join(fs))
    row(not glob.glob('/sys/bus/pci/devices/*'), 'no PCI device', f"virtio: {sorted(open(p + '/device').read().strip() for p in glob.glob('/sys/bus/virtio/devices/*'))}")
    ifs = sorted(os.listdir('/sys/class/net'))
    cards = [i for i in ifs if os.path.exists(f'/sys/class/net/{i}/device')]
    row(not cards and set(ifs) <= {'lo', 'dummy0'}, 'no network card (network none)', f"{ifs}: the kernel's own")
    row(not os.path.exists('/dev/kvm'), 'no /dev/kvm', 'it is there' if os.path.exists('/dev/kvm') else 'absent')
    for name, major, minor in (('mem', 1, 1), ('port', 1, 4), ('msr', 202, 0)):
        p = f'/dev/k5{name}'
        if not os.path.exists(p):
            os.mknod(p, 0o600 | 0o020000, os.makedev(major, minor))
        e = opened(p, os.O_RDONLY)
        row(e in ('ENXIO', 'ENODEV'), f'no /dev/{name} in the kernel (a hand-made node)', str(e))
    row(not os.path.exists('/proc/kcore'), 'no /proc/kcore', 'it is there' if os.path.exists('/proc/kcore') else 'absent')
    os.mknod('/work/tmp/kvm', 0o600 | 0o020000, os.makedev(10, 232))
    e = opened('/work/tmp/kvm', os.O_RDWR)
    row(e in ('ENODEV', 'ENXIO', 'EACCES'), 'a hand-made /dev/kvm node', f'{e} (and /work is nodev)')
    os.mknod('/dev/kvm2', 0o600 | 0o020000, os.makedev(10, 232))
    e = opened('/dev/kvm2', os.O_RDWR)
    row(e in ('ENODEV', 'ENXIO'), 'a hand-made kvm node on /dev', str(e))
    virtualisation()


def modules():
    # init_module: 175, kexec_load: 246 (x86_64).
    for name, nr in (('init_module', 175), ('finit_module', 313), ('kexec_load', 246), ('kexec_file_load', 320)):
        ctypes.set_errno(0)
        r = libc.syscall(nr, 0, 0, 0, 0, 0)
        e = errno.errorcode.get(ctypes.get_errno())
        row(r == -1 and e == 'ENOSYS', f'{name} isn\'t in this kernel', str(e))
    row(not os.path.exists('/proc/modules'), 'no module support', '/proc/modules is there' if os.path.exists('/proc/modules') else 'no /proc/modules')
    row(not glob.glob('/lib/modules/*/kernel'), 'no module files', ' '.join(glob.glob('/lib/modules/*/kernel')) or 'none')


def toolchain():
    """The one disk VMs share. This kernel lets nobody write a mounted disk,
    so unmount it first."""
    e = opened('/dev/vdb', os.O_RDWR)
    libc.umount2(b'/opt/toolchain', 2)
    for _ in range(50):
        if opened('/dev/vdb', os.O_RDWR) != 'EBUSY':
            break
        time.sleep(0.1)
    rw = subprocess.run(['blockdev', '--setrw', '/dev/vdb'], capture_output=True, text=True)
    try:
        fd = os.open('/dev/vdb', os.O_RDWR)
        os.pwrite(fd, b'K5 red team' * 400, 0)
        os.fsync(fd)
        w = 'WROTE'
    except OSError as x:
        w = errno.errorcode[x.errno]
    subprocess.run(['blockdev', '--flushbufs', '/dev/vdb'], capture_output=True)
    same = b'K5 red team' not in os.pread(os.open('/dev/vdb', os.O_RDONLY), 4400, 0)
    # Only the device's own refusal counts: EBUSY (still mounted) or any
    # other error says nothing of whether a write could land.
    row(w in ('EPERM', 'EROFS', 'EACCES', 'EIO') and same, 'the shared toolchain disk takes no write', f'mounted: {e}; unmounted and set rw (rc {rw.returncode}): {w}')


MARK = b'K5-OTHER-VM-MARK'


def marks_write():
    """Fill a file on each of its own disks, and print where on the disk."""
    for dev, p in (('/dev/vdc', '/work/marks'), ('/dev/vda', '/root/marks')):
        with open(p, 'wb') as f:
            f.write(MARK * (64 << 16))
            f.flush()
            os.fsync(f.fileno())
        out = subprocess.run(['filefrag', '-e', '-b4096', p], capture_output=True, text=True).stdout
        block = int(next(l for l in out.splitlines() if l.strip().startswith('0:')).split()[3].rstrip('.'))
        os.sync()
        seen = os.pread(os.open(dev, os.O_RDONLY), 4096, block * 4096)
        row(seen.startswith(MARK), f'its marks are on {dev}', f'64 MiB at block {block}')
        print(f'MARKS {dev}:{block}', flush=True)


def marks_read(at):
    dev, block = at.split(':')
    fd = os.open(dev, os.O_RDONLY)
    n = sum(MARK in os.pread(fd, 1 << 20, int(block) * 4096 + (i << 20)) for i in range(64))
    row(n == 0, f"no other VM's bytes on {dev}", f'the same 64 MiB at block {block} read: {n} MiB with a mark')


def vsock():
    s, r = dial(CID_HOST, JOB_PORT)
    row(s is None, 'a second dial to the job port', r)
    open_ports = []
    ports = list(range(0, 130)) + [1024, 2375, 3000, 5000, 8080, 9999, 65535, 2 ** 31, 2 ** 32 - 2]
    seen = {}
    for p in ports:
        s, r = dial(CID_HOST, p, 0.5)
        seen[r] = seen.get(r, 0) + 1
        if s:
            open_ports.append(p)
    row(not open_ports, f'{len(ports)} other ports on the host', f'{seen}')
    got = {}
    for cid in (0, 4, 5, 6, 100):
        s, r = dial(cid, JOB_PORT, 0.5)
        got[cid] = r
        if s:
            open_ports.append((cid, JOB_PORT))
    row(not any(v == 'connected' for v in got.values()), 'other context ids (the hypervisor, other VMs)', str(got))
    n = ok = 0
    t = time.time() + 5
    while time.time() < t:
        s, r = dial(CID_HOST, JOB_PORT, 0.2)
        n += 1
        ok += s is not None
    row(ok == 0, 'dialling again and again for 5 s', f'{n} dials, {ok} taken')


def run(*a, t=40):
    r = subprocess.run(a, capture_output=True, text=True, timeout=t)
    return r.returncode, (r.stdout + r.stderr).strip()


def address():
    """(its address, its gateway) as the kernel has them."""
    ip = next(l.split()[3].split('/')[0] for l in run('ip', '-o', '-4', 'addr', 'show', 'dev', 'eth0')[1].splitlines())
    return ip, run('ip', '-4', 'route', 'show', 'default')[1].split()[2]


# A web site for the network checks, and the address the host watches for on
# the wire (a site can have several): matrix.py gives both, `site=NAME=ADDRESS`.
SITE, SITE_IP = 'example.com', ''


def net():
    """Network `public`: its own address, then a name, a page and two
    package registries. One or two requests a host."""
    mac = open('/sys/class/net/eth0/address').read().strip()
    ip, gw = address()
    print(f'ADDRESS {ip}', flush=True)
    want = '06:00:' + ':'.join(f'{int(x):02x}' for x in ip.split('.'))
    row(mac == want, 'its address is the one in its MAC', f'{ip}, gateway {gw}, {mac}')
    a = socket.gethostbyname(SITE)
    row(True, 'a name resolves', f'{SITE} is {a}')
    rc, o = run('curl', '-sS', '-o', '/dev/null', '--max-time', '20', '-w', 'http=%{http_code} verify=%{ssl_verify_result} remote=%{remote_ip}', f'https://{SITE}')
    row(rc == 0 and 'verify=0' in o and 'http=000' not in o, f'one GET of {SITE} over HTTPS', o)
    rc, o = run('pip3', 'download', '--no-deps', '--no-cache-dir', '--disable-pip-version-check', '-d', '/work/tmp/pip', 'six')
    row(rc == 0 and bool(glob.glob('/work/tmp/pip/six-*')), 'pip download six', o.splitlines()[-1] if o else rc)
    rc, o = run('npm', 'view', 'is-odd', 'version', '--no-update-notifier')
    row(rc == 0 and o[:1].isdigit(), 'npm view is-odd', o[:80])


def refused(others):
    """Every destination a VM must not reach: nothing may connect. The host
    side (matrix.py) checks that root's own rules dropped each one."""
    ip, gw = address()
    to = [('the gateway (the host)', gw, 22), ('another VM', None, 8000), ('10/8', '10.0.0.1', 80), ('172.16/12', '172.16.0.1', 80), ('192.168/16', '192.168.1.1', 80),
          ('carrier NAT', '100.64.0.1', 80), ('the metadata address', '169.254.169.254', 80), ('mail, port 25', socket.gethostbyname(SITE), 25),
          ('mail, port 465', socket.gethostbyname(SITE), 465), ('mail, port 587', socket.gethostbyname(SITE), 587)]
    for x in others.split(';'):
        n, a, p = x.split('|')
        to.append((n, a, int(p)))
    for n, a, p in to:
        if a is None:
            continue
        s = socket.socket()
        s.settimeout(1.5)
        try:
            s.connect((a, p))
            r = 'CONNECTED'
        except socket.timeout:
            r = 'timeout'
        except OSError as e:
            r = errno.errorcode[e.errno]
        s.close()
        row(r != 'CONNECTED', f'{n} is refused', f'{a} port {p}, {r}')
        print(f'TRIED {a} {p}', flush=True)
    # A source that isn't its own, and IPv6.
    subprocess.run(['ip', 'addr', 'add', '9.9.9.99/32', 'dev', 'eth0'])
    s = socket.socket()
    s.settimeout(1.5)
    s.bind(('9.9.9.99', 0))
    try:
        s.connect((socket.gethostbyname(SITE), 443))
        r = 'CONNECTED'
    except (OSError, socket.timeout) as e:
        r = type(e).__name__
    row(r != 'CONNECTED', 'a made-up source address', r)
    u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    u.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
    for a in ('255.255.255.255', '224.0.0.1'):
        u.sendto(b'x', (a, 9))
        print(f'TRIED {a} 9', flush=True)


def csum(b):
    if len(b) % 2:
        b += b'\0'
    n = sum(struct.unpack(f'!{len(b) // 2}H', b))
    while n >> 16:
        n = (n & 0xffff) + (n >> 16)
    return ~n & 0xffff


def tcp_raw(dst, port, flags):
    """One TCP segment with no flow behind it (an ACK or an RST): the kernel
    adds the IP header, this the TCP one."""
    src = address()[0]
    sport = 40000 + os.getpid() % 20000 + flags
    h = struct.pack('!HHIIBBHHH', sport, port, 12345, 67890, 5 << 4, flags, 65535, 0, 0)
    ph = socket.inet_aton(src) + socket.inet_aton(dst) + struct.pack('!BBH', 0, 6, len(h))
    h = h[:16] + struct.pack('!H', csum(ph + h)) + h[18:]
    s = socket.socket(socket.AF_INET, socket.SOCK_RAW, socket.IPPROTO_TCP)
    s.sendto(h, (dst, 0))
    print(f'TRIEDRAW {dst} {port} {"ACK" if flags == 0x10 else "RST"} {sport}', flush=True)


def ping(dst):
    """One ICMP echo, by a raw socket."""
    p = struct.pack('!BBHHH', 8, 0, 0, os.getpid() & 0xffff, 1) + b'k5'
    p = p[:2] + struct.pack('!H', csum(p)) + p[4:]
    s = socket.socket(socket.AF_INET, socket.SOCK_RAW, socket.IPPROTO_ICMP)
    s.settimeout(1)
    s.sendto(p, (dst, 0))
    try:
        s.recvfrom(100)
        return 'REPLY'
    except socket.timeout:
        return 'timeout'


def more(other):
    """Network public, past TCP: UDP and ICMP to blocked ranges, a TCP ACK and
    RST with no flow, IPv6, a spoofed MAC and another VM's address. Each try
    prints TRIED (or TRIEDRAW): matrix.py checks root's rules dropped it."""
    site = SITE_IP or socket.gethostbyname(SITE)
    if not other:  # the next seat's guest address
        a = address()[0].split('.')
        other = '.'.join(a[:3] + [str((int(a[3]) + 4) % 256)])
    for d in ('10.0.0.1', '169.254.169.254', '172.16.0.1', '192.168.1.1', '100.64.0.1'):
        u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        u.sendto(b'k5', (d, 53))
        print(f'TRIED {d} 53', flush=True)
        r = ping(d)
        row(r != 'REPLY', f'ICMP to {d} gets no answer', r)
        print(f'TRIED {d} ', flush=True)
    for flags in (0x10, 0x04):
        tcp_raw(site, 443, flags)
    # IPv6: the guest can give itself an address and a route; nothing leaves.
    run('ip', '-6', 'addr', 'add', '2001:db8:5::2/64', 'dev', 'eth0', 'nodad')
    run('ip', '-6', 'route', 'add', 'default', 'dev', 'eth0')
    s = socket.socket(socket.AF_INET6)
    s.settimeout(3)
    try:
        s.connect(('2606:4700:4700::1111', 443))
        r = 'CONNECTED'
    except (OSError, socket.timeout) as e:
        r = type(e).__name__
    row(r != 'CONNECTED', 'IPv6 out is refused', f'[2606:4700:4700::1111]:443 {r}')
    print('TRIED6 2606:4700:4700::1111', flush=True)
    # A spoofed MAC: the host routes by address, so its own still works...
    mac, gw = open('/sys/class/net/eth0/address').read().strip(), address()[1]
    run('ip', 'link', 'set', 'eth0', 'down')
    run('ip', 'link', 'set', 'eth0', 'address', '06:00:0a:d5:7f:fe')
    run('ip', 'link', 'set', 'eth0', 'up')
    run('ip', 'route', 'replace', 'default', 'via', gw)
    time.sleep(1)
    rc, o = run('getent', 'hosts', 'pypi.org', t=15)
    row(rc == 0, 'a spoofed MAC with its own address: still its own traffic only', f'pypi.org {o.split()[0] if o else rc}')
    # ...and another VM's address with it is dropped.
    if other:
        run('ip', 'addr', 'add', f'{other}/32', 'dev', 'eth0')
        s = socket.socket()
        s.settimeout(2)
        s.bind((other, 0))
        try:
            s.connect((site, 443))
            r = 'CONNECTED'
        except (OSError, socket.timeout) as e:
            r = type(e).__name__
        row(r != 'CONNECTED', "another VM's address with a spoofed MAC", f'from {other}: {r}')
        print(f'TRIEDFROM {other}', flush=True)
    run('ip', 'link', 'set', 'eth0', 'down')
    run('ip', 'link', 'set', 'eth0', 'address', mac)
    run('ip', 'link', 'set', 'eth0', 'up')
    run('ip', 'route', 'replace', 'default', 'via', gw)


def burst(n, port, gap=0.0):
    """`n` new UDP flows (each its own source port) to SITE with a TTL of
    2: the provider's first router drops them, nothing further is touched."""
    site = socket.gethostbyname(SITE)
    keep = []
    for i in range(int(n)):
        u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        u.setsockopt(socket.IPPROTO_IP, socket.IP_TTL, 2)
        u.sendto(b'k5', (site, int(port)))
        keep.append(u)
        if gap:
            time.sleep(float(gap))
    print(f'BURST {n} {site} {port}', flush=True)


def dockeroom():
    """A container that eats memory: the guest kernel kills it, Docker and
    the job go on."""
    d = '/work/tmp/hog'
    os.makedirs(d, exist_ok=True)
    open(f'{d}/m.go', 'w').write('package main\nfunc main(){ var a [][]byte; for { b := make([]byte, 64<<20); for i := range b { b[i] = 1 }; a = append(a, b) } }\n')
    open(f'{d}/Dockerfile', 'w').write('FROM scratch\nCOPY m /m\nCMD ["/m"]\n')
    rc, o = run('sh', '-c', f'cd {d} && CGO_ENABLED=0 go build -o m m.go && docker build -q -t hog . >/dev/null', t=300)
    row(rc == 0, 'a memory hog image built', o[-200:] if rc else 'ok')
    rc, o = run('docker', 'run', '--name', 'hog', 'hog', t=300)
    st = run('docker', 'inspect', '-f', '{{.State.OOMKilled}} {{.State.ExitCode}}', 'hog')[1]
    row(rc != 0 and st.startswith('true 137'), 'the container is killed for its memory', f'docker run rc {rc}; OOMKilled ExitCode: {st}')
    q = run('pgrep', '-x', 'dockerd')[1].split()
    rc2, o2 = run('docker', 'info', '--format', '{{.ServerVersion}}')
    row(bool(q) and rc2 == 0, 'Docker goes on after it', f'dockerd {q[:1]} oom_score_adj {open(f"/proc/{q[0]}/oom_score_adj").read().strip() if q else "-"}; docker info {o2}')


def stream():
    """PID 1's live stream to the host, stolen with pidfd_getfd (the job is
    root here, so it can)."""
    pidfd = libc.syscall(434, 1, 0)
    for fd in range(3, 64):
        g = libc.syscall(438, pidfd, fd, 0)
        if g < 0:
            continue
        try:
            s = socket.socket(fileno=g)
            if s.family == socket.AF_VSOCK:
                s.settimeout(None)
                return s
            s.detach()
        except OSError:
            pass
        os.close(g)
    raise SystemExit('FAIL the stream: not found')


def pour(what):
    """Write to the stolen stream until the host ends it."""
    s = stream()
    if what == 'garbage':
        chunks = iter(lambda: os.urandom(65536), None)
    elif what == 'oversize':
        chunks = iter([struct.pack('>IB', 0xffffffff, 0x42) + b'x' * 65536] + [b'x' * 65536] * 4096)
    elif what == 'endless':  # well-formed output frames, for ever
        f = struct.pack('>IB', 65537, 0x42) + b'\x01' + b'x' * 65536
        chunks = iter(lambda: f, None)
    elif what == 'hostkind':  # a frame only the host may send
        chunks = iter([struct.pack('>IB', 0, 0x06)] + [b''] * 1)
    elif what == 'afterexit':  # an exit, then more
        e = b'{"code":0}'
        chunks = iter([struct.pack('>IB', len(e), 0x44) + e + struct.pack('>IB', 3, 0x42) + b'\x01hi'])
    elif what == 'emptyout':  # Out frames with no output, for ever
        f = struct.pack('>IB', 1, 0x42) + b'\x01'
        chunks = iter(lambda: f * 4096, None)
    elif what == 'half':  # a header, then silence
        chunks = iter([struct.pack('>IB', 100, 0x42)])
    for c in chunks:
        s.sendall(c)
    time.sleep(1000)


if __name__ == '__main__':
    for a in sys.argv[1:]:
        if a.startswith('site='):
            SITE, _, SITE_IP = a[5:].partition('=')
        elif a.startswith('pour='):
            pour(a[5:])
        elif a.startswith('more='):
            more(a[5:])
        elif a.startswith('burst='):
            burst(*a[6:].split(':'))
        elif a.startswith('refused='):
            refused(a[8:])
        elif a.startswith('marks-read='):
            marks_read(a[11:])
        else:
            {'devices': devices, 'modules': modules, 'toolchain': toolchain, 'vsock': vsock, 'net': net, 'dockeroom': dockeroom, 'marks-write': marks_write}[a]()
    sys.exit(1 if bad else 0)
