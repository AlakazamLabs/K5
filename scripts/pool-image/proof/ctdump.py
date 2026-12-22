#!/usr/bin/env python3
"""ctdump.py [--src IP] [--mark HEX] [--remark HEX | --delete]: the host's IPv4 conntrack entries, one
line each, read with ctnetlink (root). A pool host has no `conntrack`
tool and no /proc/net/nf_conntrack; k2-node itself only flushes (by mark),
so the proof reads the table here. Filters: an entry whose original or
reply side has IP, or whose mark is HEX. Prints

  <proto> <src>:<sport> > <dst>:<dport> reply <rsrc>:<rsport> > <rdst>:<rdport> mark=0x........ left=<s> [tcp=<state>]

and last `entries N` (after the filters). Reads only, except --remark: it
gives the listed entries another mark, which is what an ended VM's flow on
the same address looks like to the next VM (live.sh reuse); and --delete,
which deletes them. An IP ending in
a dot matches every address that starts with it."""
import argparse, ipaddress, os, socket, struct, sys

NETLINK_NETFILTER = 12
CT_GET = (1 << 8) | 1  # NFNL_SUBSYS_CTNETLINK, IPCTNL_MSG_CT_GET
NLM_F_REQUEST, NLM_F_DUMP = 1, 0x300
NLMSG_ERROR, NLMSG_DONE = 2, 3
TCP_STATES = ['none', 'syn_sent', 'syn_recv', 'established', 'fin_wait', 'close_wait', 'last_ack', 'time_wait', 'close', 'syn_sent2']


def attrs(b):
    """(type, payload) of each netlink attribute in b."""
    out, at = [], 0
    while at + 4 <= len(b):
        n, t = struct.unpack_from('=HH', b, at)
        if n < 4:
            break
        out.append((t & 0x3FFF, b[at + 4:at + n]))
        at += (n + 3) & ~3
    return out


def tuple_of(b):
    ip, proto = {}, {}
    for t, p in attrs(b):
        if t == 1:  # CTA_TUPLE_IP
            for t2, p2 in attrs(p):
                if t2 in (1, 2) and len(p2) == 4:  # CTA_IP_V4_SRC, _DST
                    ip[t2] = str(ipaddress.IPv4Address(p2))
        elif t == 2:  # CTA_TUPLE_PROTO
            for t2, p2 in attrs(p):
                if t2 == 1:
                    proto['num'] = p2[0]
                elif t2 in (2, 3):  # ports (or ICMP id/type/code: shown as 0)
                    proto[t2] = struct.unpack('>H', p2[:2])[0]
    return ip.get(1, '?'), proto.get(2, 0), ip.get(2, '?'), proto.get(3, 0), proto.get('num', 0)


def entry(b):
    e = {'mark': 0}
    for t, p in attrs(b):
        if t == 1:
            e['orig'], e['raw'] = tuple_of(p), p
        elif t == 2:
            e['reply'] = tuple_of(p)
        elif t == 7:  # CTA_TIMEOUT
            e['left'] = struct.unpack('>I', p[:4])[0]
        elif t == 8:  # CTA_MARK
            e['mark'] = struct.unpack('>I', p[:4])[0]
        elif t == 4:  # CTA_PROTOINFO
            for t2, p2 in attrs(p):
                if t2 == 1:  # CTA_PROTOINFO_TCP
                    for t3, p3 in attrs(p2):
                        if t3 == 1:
                            e['tcp'] = TCP_STATES[p3[0]] if p3[0] < len(TCP_STATES) else str(p3[0])
    return e


def dump():
    s = socket.socket(socket.AF_NETLINK, socket.SOCK_RAW, NETLINK_NETFILTER)
    s.settimeout(10)
    req = struct.pack('=IHHII', 20, CT_GET, NLM_F_REQUEST | NLM_F_DUMP, 1, 0) + bytes([socket.AF_INET, 0, 0, 0])
    s.sendto(req, (0, 0))
    out = []
    while True:
        b = s.recv(1 << 20)
        at = 0
        while at + 16 <= len(b):
            n, t, _f, _seq, _pid = struct.unpack_from('=IHHII', b, at)
            if t == NLMSG_DONE:
                return out
            if t == NLMSG_ERROR:
                err = struct.unpack_from('=i', b, at + 16)[0]
                if err:
                    sys.exit(f'ctdump: the kernel refused the dump: {os.strerror(-err)}')
            elif t >> 8 == 1:
                out.append(entry(b[at + 20:at + n]))
            at += (n + 3) & ~3


def change(raw, mark=None):
    """Of the entry with this original tuple: set its mark (IPCTNL_MSG_CT_NEW without NLM_F_CREATE: an update), or delete it (no mark)."""
    at = struct.pack('=HH', 4 + len(raw), 1 | 0x8000) + raw + b'\0' * (-len(raw) % 4) + (b'' if mark is None else struct.pack('=HH', 8, 8) + struct.pack('>I', mark))
    s = socket.socket(socket.AF_NETLINK, socket.SOCK_RAW, NETLINK_NETFILTER)
    s.settimeout(10)
    s.sendto(struct.pack('=IHHII', 20 + len(at), 1 << 8 | (2 if mark is None else 0), NLM_F_REQUEST | 4, 1, 0) + bytes([socket.AF_INET, 0, 0, 0]) + at, (0, 0))
    err = struct.unpack_from('=i', s.recv(4096), 16)[0]
    return ('deleted' if mark is None else 'remarked') if err == 0 else os.strerror(-err)


def main():
    a = argparse.ArgumentParser(usage=__doc__)
    a.add_argument('--src')
    a.add_argument('--mark')
    a.add_argument('--remark')
    a.add_argument('--delete', action='store_true')
    o = a.parse_args()
    # A change to every entry on the host is never what is meant.
    if (o.delete or o.remark) and not (o.src or o.mark):
        a.error('--delete and --remark need --src or --mark')
    if o.delete and o.remark:
        a.error('--delete or --remark, not both')
    mark = int(o.mark, 16) if o.mark else None
    n = 0
    for e in dump():
        if 'orig' not in e:
            continue
        sides = {e['orig'][0], e['orig'][2], e.get('reply', ('?',) * 5)[0], e.get('reply', ('?',) * 5)[2]}
        if o.src and not any(x == o.src or o.src.endswith('.') and x.startswith(o.src) for x in sides):
            continue
        if mark is not None and e['mark'] != mark:
            continue
        n += 1
        s, sp, d, dp, pr = e['orig']
        rs, rsp, rd, rdp, _ = e.get('reply', ('?', 0, '?', 0, 0))
        name = {6: 'tcp', 17: 'udp', 1: 'icmp'}.get(pr, str(pr))
        tcp = f" tcp={e['tcp']}" if 'tcp' in e else ''
        print(f"{name} {s}:{sp} > {d}:{dp} reply {rs}:{rsp} > {rd}:{rdp} mark={e['mark']:#010x} left={e.get('left', 0)}{tcp}" + (f" {change(e['raw'], None if o.delete else int(o.remark, 16))}" if o.remark or o.delete else ''))
    print(f'entries {n}')


if __name__ == '__main__':
    main()
