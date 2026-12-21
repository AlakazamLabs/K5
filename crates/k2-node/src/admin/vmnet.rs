//! The microVM's network rules, root side. Pure: the text for one atomic
//! `nft -f -` per VM, and the host's own table, golden-tested. Loading,
//! refreshing and removing them, the tap and Ready are root wiring
//! ([`super::vmnethost`]).
//!
//! **Shape.** A routed tap per VM, no bridge: each VM has a /30 from
//! `vm_range` by its lease index (gateway .1, guest .2), so it has no L2
//! neighbours. One table per VM, named as its tap (`k2v` + 12 hex, 15
//! characters, IFNAMSIZ):
//! - `prerouting`, from the tap ([`FROM_TAP`], at [`EARLY_PRIO`]): before
//!   the kernel reassembles fragments or looks a packet up in conntrack,
//!   both shared by the whole host, only a whole IPv4 packet from the
//!   guest's own address to a destination it may reach goes on. So a
//!   packet with another VM's or the host's address never touches their
//!   conntrack entries, and no fragment of a VM's takes the reassembly
//!   memory.
//! - its arp half's `input`, from the tap ([`FROM_TAP_ARP`]): only ARP from
//!   the guest's own address. The host remembers whoever asks it, in one
//!   table for every interface.
//! - `forward`, from the tap ([`FROM_VM`]): all IPv6 dropped (v6 isn't
//!   offered); conntrack's `invalid` (and `untracked`, [`INVALID_DROP`])
//!   dropped before anything else (such a packet would pass the new-flow
//!   caps below, which match only `new`, and leave un-NATted, the guest's
//!   private source on the uplink); a new TCP flow that doesn't start with
//!   a bare SYN dropped too ([`NEW_TCP_NOT_SYN`]: with
//!   `nf_conntrack_tcp_loose=1`, the kernel's default, conntrack takes a
//!   lone ACK up as a new flow rather than calling it invalid, so the
//!   result doesn't rest on that sysctl); a source other than the guest's
//!   dropped; destinations in the blocked set dropped (private, link-local
//!   with the metadata address, CGNAT, TEST-NETs, multicast, broadcast,
//!   reserved, every address of the host, the infra ranges, the VM range);
//!   mail ports 25/465/587 dropped; new flows (TCP and UDP) over a per-VM
//!   rate, and more live flows than a per-VM cap, dropped and logged with
//!   the tap name, which the lease maps back to the job (rate-limited
//!   logs); a new flow marked with the VM's conntrack mark ([`ct_mark`])
//!   and a flow with another mark dropped; the rest accepted.
//! - `forward`, to the tap: only established and related flows that carry
//!   the VM's mark, so a flow an earlier VM on the same /30 left behind
//!   never reaches this one. No inbound, no DNAT.
//! - `input`, from the tap: everything dropped (the host, any address of
//!   it). There is no resolver on the host: a guest reaches public ones on
//!   53 like any other host.
//! - `postrouting`: SNAT to the egress address, or masquerade with no extra
//!   IP (every VM behind the host's address, traced by the logged trips and
//!   the abuse log); only what comes from the VM's tap and leaves by the
//!   uplink.
//!
//! The host table ([`HOST_TABLE`], [`host_table`]) carries the forward
//! hook's default drop: only a VM tap out of the uplink, and replies back,
//! pass. Root loads it before any forwarding is on, so the host never
//! routes anything else.
//!
//! netfilter runs every base chain at a hook: a drop in any table wins,
//! and an accept in one never overrides another's drop. So these tables
//! only ever narrow what other tables (the host firewall's) allow.
//!
//! Every input is typed or checked here: names derive from the key, the
//! addresses are `Ipv4Addr`/[`Cidr`], the limits are bounded. No job data
//! reaches the text.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr};

use super::vm::{tap_name, valid_fresh_key};

/// The host's own table.
pub const HOST_TABLE: &str = "k2vm_host";
/// Linux interface names: at most 15 bytes (IFNAMSIZ 16 with the NUL).
pub const IFNAME_MAX: usize = 15;
/// The VM's chain for what its tap sends.
pub const FROM_VM: &str = "from_vm";
/// The VM's chain for what its tap sends, before anything shared sees it.
pub const FROM_TAP: &str = "from_tap";
/// Its hook's priority: before the kernel's defragmentation (-400) and
/// conntrack (-200).
pub const EARLY_PRIO: i32 = -450;
/// An IPv4 fragment: more to come, or not the first. Every one of a VM's
/// is dropped. Reassembly memory is one pool for the host, and incomplete
/// packets hold it for their timeout, so any rate that lets fragments
/// through lets enough VMs fill it.
pub const FRAGMENT_DROP: &str = "ip frag-off & 0x3fff != 0 drop";
/// The VM's chain for the ARP its tap sends, in the table's arp half.
pub const FROM_TAP_ARP: &str = "from_tap_arp";
/// The VM table's set of blocked destinations.
pub const BLOCKED_SET: &str = "blocked4";
/// Mail ports, closed.
pub const MAIL_PORTS: [u16; 3] = [25, 465, 587];

/// Always blocked from a guest: the special-purpose IPv4 ranges and the
/// deprecated 6to4 relay anycast range. No IPv6 list is needed: a
/// guest's IPv6 is dropped whole (`meta nfproto ipv6 drop`, and the tap
/// has IPv6 off).
pub const BLOCKED_V4: [&str; 16] = [
    "0.0.0.0/8",
    "10.0.0.0/8",
    "100.64.0.0/10",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.0.0.0/24",
    "192.0.2.0/24",
    "192.88.99.0/24",
    "192.168.0.0/16",
    "198.18.0.0/15",
    "198.51.100.0/24",
    "203.0.113.0/24",
    "224.0.0.0/4",
    "240.0.0.0/4",
    "255.255.255.255/32",
];

/// What conntrack can't vouch for, dropped first from a VM: `invalid`
/// (an ACK or RST of no flow it knows), and `untracked` too, so a
/// `notrack` rule on the host can't make a VM's packets skip the flow
/// caps and the NAT.
pub const INVALID_DROP: &str = "ct state invalid,untracked drop";
/// A new TCP flow from a VM starts with a SYN and nothing else; anything
/// else conntrack took up as new (a lone ACK under the kernel's default
/// `nf_conntrack_tcp_loose=1`, a SYN-ACK: no VM is ever reached from
/// outside) is dropped before the caps and the NAT.
pub const NEW_TCP_NOT_SYN: &str = "tcp flags & (fin|syn|rst|ack) != syn ct state new drop";
/// Bounds on the per-VM limits.
pub const NEW_PER_SEC_MAX: u32 = 1000;
pub const NEW_BURST_MAX: u32 = 10_000;
pub const FLOWS_MIN: u32 = 16;
pub const FLOWS_MAX: u32 = 65_536;

/// An address range (`a.b.c.d/n`, or a bare address for /32 or /128).
/// Host bits must be zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Cidr {
    pub addr: IpAddr,
    pub len: u8,
}

impl Cidr {
    pub fn parse(s: &str) -> Result<Self, String> {
        let (a, l) = match s.split_once('/') {
            Some((a, l)) => (a, Some(l)),
            None => (s, None),
        };
        let addr: IpAddr = a.parse().map_err(|_| format!("{s:?}: not an address range"))?;
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let len = match l {
            None => max,
            Some(l) => l.parse::<u8>().ok().filter(|n| *n <= max).ok_or_else(|| format!("{s:?}: bad prefix length"))?,
        };
        let c = Cidr { addr, len };
        if c.network() != addr {
            return Err(format!("{s:?}: host bits set (the range is {})", Cidr { addr: c.network(), len }));
        }
        Ok(c)
    }

    /// The address with the host bits cleared.
    pub fn network(&self) -> IpAddr {
        match self.addr {
            IpAddr::V4(a) => {
                let m = if self.len == 0 { 0 } else { u32::MAX << (32 - self.len) };
                IpAddr::V4(Ipv4Addr::from(u32::from(a) & m))
            }
            IpAddr::V6(a) => {
                let m = if self.len == 0 { 0 } else { u128::MAX << (128 - self.len) };
                IpAddr::V6((u128::from(a) & m).into())
            }
        }
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        Cidr { addr: ip, len: self.len }.network() == self.addr && ip.is_ipv4() == self.addr.is_ipv4()
    }
}

impl fmt::Display for Cidr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.addr, self.len)
    }
}

/// The gateway and guest addresses of lease `index` in `range`: the
/// index-th /30 (gateway .1, guest .2).
pub fn vm_addrs(range: Cidr, index: u32) -> Result<(Ipv4Addr, Ipv4Addr), String> {
    let IpAddr::V4(base) = range.addr else {
        return Err(format!("vm_range {range}: IPv4 only"));
    };
    if range.len > 30 {
        return Err(format!("vm_range {range}: at most /30"));
    }
    let slots = 1u64 << (32 - range.len - 2);
    if u64::from(index) >= slots {
        return Err(format!("vm_range {range}: {slots} VMs, index {index} is past it"));
    }
    let net = u32::from(base) + index * 4;
    Ok((Ipv4Addr::from(net + 1), Ipv4Addr::from(net + 2)))
}

/// Where a VM's traffic leaves the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Egress {
    /// The host's extra IP for VMs (SNAT).
    Ip(Ipv4Addr),
    /// No extra IP: the outgoing interface's own address.
    Masquerade,
}

/// Everything a VM's table is made from.
#[derive(Clone, Debug)]
pub struct VmNet {
    /// The VM's key (the table and tap derive from it; it marks the logs).
    pub key: String,
    /// The pool range the VM /30s come from (blocked as a destination).
    pub vm_range: Cidr,
    /// The VM's lease index in that range.
    pub index: u32,
    /// Every address on every interface of the host, read at load.
    pub host_addrs: Vec<IpAddr>,
    /// The pool home, every K2/K5 server the box talks to, the other pool
    /// nodes: never reachable from a guest. Required.
    pub infra: Vec<Cidr>,
    pub egress: Egress,
    /// The interface VM traffic leaves by: the only one its NAT applies to.
    pub uplink: String,
    /// New flows (TCP and UDP) per second, and the burst over it.
    pub new_per_sec: u32,
    pub new_burst: u32,
    /// Live flows at once (so one VM can't fill the host's conntrack).
    pub max_flows: u32,
}

/// What a VM's table needs that [`VmNet`] gives: the names and addresses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VmNetNames {
    pub table: String,
    pub tap: String,
    pub gateway: Ipv4Addr,
    pub guest: Ipv4Addr,
}

impl VmNet {
    /// Check the inputs; the names and addresses.
    pub fn names(&self) -> Result<VmNetNames, String> {
        if !valid_fresh_key(&self.key) {
            return Err("not a VM key".into());
        }
        let tap = tap_name(&self.key);
        if tap.len() > IFNAME_MAX || !tap.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) {
            return Err(format!("tap name {tap:?}"));
        }
        if self.infra.is_empty() {
            return Err("no infra ranges: a guest could reach the pool home".into());
        }
        if !valid_ifname(&self.uplink) || self.uplink.starts_with("k2v") {
            return Err(format!("uplink {:?}: not an interface name", self.uplink));
        }
        if !(1..=NEW_PER_SEC_MAX).contains(&self.new_per_sec) || !(1..=NEW_BURST_MAX).contains(&self.new_burst) {
            return Err(format!("new flows: 1-{NEW_PER_SEC_MAX}/s, burst 1-{NEW_BURST_MAX}"));
        }
        if !(FLOWS_MIN..=FLOWS_MAX).contains(&self.max_flows) {
            return Err(format!("max flows: {FLOWS_MIN}-{FLOWS_MAX}"));
        }
        let (gateway, guest) = vm_addrs(self.vm_range, self.index)?;
        Ok(VmNetNames {
            table: tap.clone(),
            tap,
            gateway,
            guest,
        })
    }

    /// The v4 destinations a guest never reaches, sorted and deduplicated
    /// (nft's `auto-merge` joins overlaps).
    pub fn blocked_v4(&self) -> Vec<String> {
        let mut v: Vec<Cidr> = BLOCKED_V4.iter().map(|c| Cidr::parse(c).expect("a valid built-in range")).collect();
        v.push(self.vm_range);
        v.extend(self.infra.iter().filter(|c| c.addr.is_ipv4()).copied());
        v.extend(self.host_addrs.iter().filter(|a| a.is_ipv4()).map(|a| Cidr { addr: *a, len: 32 }));
        v.sort();
        v.dedup();
        v.iter().map(|c| c.to_string()).collect()
    }
}

/// The conntrack mark of the VM whose tap (and table) is `tap`: the
/// first 32 bits of the tap name's hash, never 0 (the mark
/// of every flow nobody marked) or [`PROBE_MARK`]. Its table sets it on each new flow from
/// the VM and lets through only flows that carry it, both ways; root
/// flushes the flows that carry it when the VM's network goes
/// ([`super::vmnethost::ct_flush_mark`]). So a flow of an ended VM never
/// reaches the next VM on its /30, even if one outlives the flush. A
/// start whose mark a live VM has is refused ([`mark_taken`]); the name
/// alone gives it, so the sweep finds it for a table with no lease.
pub fn ct_mark(tap: &str) -> Option<u32> {
    if !is_vm_table(tap) {
        return None;
    }
    let m = u32::from_str_radix(&tap[3..11], 16).ok()?;
    Some(if [0, PROBE_MARK].contains(&m) { m + 1 } else { m })
}

/// The mark Ready asks the kernel to flush, to see that it can
/// ([`super::vmnethost::ct_flush_ready`]): no VM's, and never 0, which
/// every flow nobody marked has.
pub const PROBE_MARK: u32 = 0x6b32_7670;

/// Another live VM with `key`'s conntrack mark ([`ct_mark`]; a tap name
/// clash is one too): its start is refused.
pub fn mark_taken<'a>(key: &str, live: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let t = tap_name(key);
    live.into_iter().find(|k| *k != key && same_mark(&t, &tap_name(k)))
}

fn same_mark(a: &str, b: &str) -> bool {
    ct_mark(a) == ct_mark(b)
}

/// The nft log prefix for a VM's trips: its tap name, never the key (the
/// kernel log reaches the journal and the `adm` group, and the key is what
/// VmStatus takes). The tap name is a hash of the key: unique among live
/// VMs ([`name_taken`]), and the lease record maps it back
/// (`tap_name(lease.key)`), so a report still traces to a job.
fn log_prefix(tap: &str, what: &str) -> String {
    format!("k2vm {tap} {what}: ")
}

fn set_lines(name: &str, ty: &str, elems: &[String]) -> String {
    let mut s = format!("\tset {name} {{\n\t\ttype {ty}\n\t\tflags interval\n\t\tauto-merge\n");
    if !elems.is_empty() {
        s.push_str("\t\telements = {\n");
        for (i, e) in elems.iter().enumerate() {
            let sep = if i + 1 == elems.len() { "" } else { "," };
            s.push_str(&format!("\t\t\t{e}{sep}\n"));
        }
        s.push_str("\t\t}\n");
    }
    s.push_str("\t}\n");
    s
}

/// The script that replaces VM `n`'s table atomically (`add`; `delete`;
/// the whole table), for one `nft -f -`.
pub fn vm_table(n: &VmNet) -> Result<String, String> {
    let VmNetNames { table, tap, guest, .. } = n.names()?;
    let mail = MAIL_PORTS.map(|p| p.to_string()).join(", ");
    let uplink = &n.uplink;
    let nat = match n.egress {
        Egress::Ip(ip) => format!("iifname \"{tap}\" oifname \"{uplink}\" ip saddr {guest} snat ip to {ip}"),
        Egress::Masquerade => format!("iifname \"{tap}\" oifname \"{uplink}\" ip saddr {guest} masquerade"),
    };
    let mut s = format!("add table inet {table}\ndelete table inet {table}\ntable inet {table} {{\n");
    s.push_str(&set_lines(BLOCKED_SET, "ipv4_addr", &n.blocked_v4()));
    s.push_str(&format!(
        "\tchain prerouting {{\n\
         \t\ttype filter hook prerouting priority {EARLY_PRIO}; policy accept;\n\
         \t\tiifname \"{tap}\" jump {FROM_TAP}\n\
         \t}}\n\
         \tchain {FROM_TAP} {{\n\
         \t\tmeta nfproto ipv6 drop\n\
         \t\tip saddr != {guest} drop\n\
         \t\t{FRAGMENT_DROP}\n\
         \t\tip daddr @{BLOCKED_SET} drop\n\
         \t}}\n\
         \tchain forward {{\n\
         \t\ttype filter hook forward priority filter; policy accept;\n\
         \t\tiifname \"{tap}\" jump {FROM_VM}\n\
         \t\toifname \"{tap}\" jump to_vm\n\
         \t}}\n\
         \tchain input {{\n\
         \t\ttype filter hook input priority filter; policy accept;\n\
         \t\tiifname \"{tap}\" jump to_host\n\
         \t}}\n\
         \tchain {FROM_VM} {{\n\
         \t\tmeta nfproto ipv6 drop\n\
         \t\t{INVALID_DROP}\n\
         \t\t{NEW_TCP_NOT_SYN}\n\
         \t\tip saddr != {guest} drop\n\
         \t\tip daddr @{BLOCKED_SET} drop\n\
         \t\ttcp dport {{ {mail} }} drop\n\
         \t\tct state new limit rate over {per}/second burst {burst} packets jump new_over\n\
         \t\tct state new ct count over {flows} jump flows_over\n\
         \t\tct state new ct mark set {mark}\n\
         \t\tct mark != {mark} drop\n\
         \t\taccept\n\
         \t}}\n\
         \tchain new_over {{\n\
         \t\tlimit rate 6/minute burst 1 packets log prefix \"{p_new}\" level warn\n\
         \t\tdrop\n\
         \t}}\n\
         \tchain flows_over {{\n\
         \t\tlimit rate 6/minute burst 1 packets log prefix \"{p_flows}\" level warn\n\
         \t\tdrop\n\
         \t}}\n\
         \tchain to_vm {{\n\
         \t\tmeta nfproto ipv6 drop\n\
         \t\tct state established,related ct mark {mark} accept\n\
         \t\tdrop\n\
         \t}}\n\
         \tchain to_host {{\n\
         \t\tdrop\n\
         \t}}\n\
         \tchain postrouting {{\n\
         \t\ttype nat hook postrouting priority srcnat; policy accept;\n\
         \t\t{nat}\n\
         \t}}\n\
         }}\n\
         {arp}",
        arp = arp_table(&table, &tap, guest),
        per = n.new_per_sec,
        burst = n.new_burst,
        flows = n.max_flows,
        mark = format!("{:#010x}", ct_mark(&tap).ok_or("no conntrack mark for the tap")?),
        p_new = log_prefix(&tap, "new flows over"),
        p_flows = log_prefix(&tap, "flows over"),
    ));
    Ok(s)
}

/// A base chain's hook as `nft -j` lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hook {
    /// `filter`, `nat`.
    pub kind: String,
    pub hook: String,
    /// nft's number for it (`filter` 0, `srcnat` 100).
    pub prio: i64,
    pub policy: String,
}

/// One chain of a table of ours: its hook if it is a base chain, and how
/// many rules root loads into it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainShape {
    pub name: String,
    pub hook: Option<Hook>,
    pub rules: usize,
}

/// What a table of ours holds once root has loaded it, read off the
/// script root renders: its chains with their hooks,
/// priorities, policies and rule counts, and its named sets (each holds
/// elements). The watch and Ready compare the live table with it
/// ([`super::vmnethost::table_holds`]), so a flushed chain, a changed
/// policy or an emptied set counts as a lost table. Not the rules' text:
/// nft lists that in its own form; nothing stateful (counters, limits) is
/// compared, so it never flaps.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableShape {
    pub chains: Vec<ChainShape>,
    pub sets: Vec<String>,
}

/// nft's named priorities, as numbers (what `nft -j` lists).
fn prio_of(p: &str) -> Option<i64> {
    match p {
        "filter" => Some(0),
        "srcnat" => Some(100),
        n => n.parse().ok(),
    }
}

/// The shape of a script from [`vm_table`] or [`host_table`]. Pure: it
/// reads only this module's own layout (a chain or set opens with a tab
/// and closes with `\t}`; a base chain's first line is its `type`).
pub fn shape_of(script: &str) -> Result<TableShape, String> {
    let mut t = TableShape::default();
    let mut chain: Option<ChainShape> = None;
    let mut in_set = false;
    for line in script.lines() {
        if let Some(rest) = line.strip_prefix("\tchain ") {
            let name = rest.strip_suffix(" {").ok_or_else(|| format!("{line:?}"))?;
            chain = Some(ChainShape {
                name: name.to_string(),
                hook: None,
                rules: 0,
            });
        } else if let Some(rest) = line.strip_prefix("\tset ") {
            t.sets.push(rest.strip_suffix(" {").ok_or_else(|| format!("{line:?}"))?.to_string());
            in_set = true;
        } else if line == "\t}" {
            t.chains.extend(chain.take());
            in_set = false;
        } else if let Some(c) = chain.as_mut() {
            let l = line.trim();
            match l.strip_prefix("type ") {
                Some(h) if c.rules == 0 && c.hook.is_none() => {
                    // `filter hook forward priority filter; policy accept;`
                    let w: Vec<&str> = h.split_whitespace().map(|w| w.trim_end_matches(';')).collect();
                    let [kind, "hook", hook, "priority", prio, "policy", policy] = w[..] else {
                        return Err(format!("chain {}: {l:?}", c.name));
                    };
                    c.hook = Some(Hook {
                        kind: kind.into(),
                        hook: hook.into(),
                        prio: prio_of(prio).ok_or_else(|| format!("chain {}: priority {prio:?}", c.name))?,
                        policy: policy.into(),
                    });
                }
                _ => c.rules += 1,
            }
        }
    }
    if chain.is_some() || in_set || t.chains.is_empty() {
        return Err("not a table script of ours".into());
    }
    Ok(t)
}

/// A VM table's arp half: the host learns no neighbour from the VM but the
/// one it has.
fn arp_table(table: &str, tap: &str, guest: Ipv4Addr) -> String {
    format!(
        "add table arp {table}\n\
         delete table arp {table}\n\
         table arp {table} {{\n\
         \tchain {FROM_TAP_ARP} {{\n\
         \t\ttype filter hook input priority filter; policy accept;\n\
         \t\tiifname \"{tap}\" arp saddr ip != {guest} drop\n\
         \t}}\n\
         }}\n"
    )
}

/// The table [`arp_probe`] loads and removes: no VM's name.
pub const ARP_PROBE_TABLE: &str = "k2vm_probe";

/// The script that loads a VM table's arp half and removes it, in one
/// transaction: it fails on a kernel that can't. The whole half, not just
/// `add table arp`, which a kernel with no arp chains can accept.
pub fn arp_probe() -> String {
    let t = ARP_PROBE_TABLE;
    format!("{}delete table arp {t}\n", arp_table(t, t, Ipv4Addr::new(192, 0, 2, 1)))
}

/// The families a VM's table has a half in.
pub const FAMILIES: [&str; 2] = ["inet", "arp"];

/// The script that removes table `t`'s halves in `families` (fine if
/// they're gone). Only those that are there: a kernel with no arp tables
/// refuses a script that names one.
pub fn drop_vm_table(t: &str, families: &[&str]) -> String {
    families.iter().map(|f| format!("add table {f} {t}\ndelete table {f} {t}\n")).collect()
}

/// Is `name` an interface name the rules can carry as is: 1 to 15 of
/// `a-z A-Z 0-9 . _ -`, no wildcard, and not a name `/proc/sys/net/*/conf`
/// keeps for something else (`all` would turn on every interface's
/// forwarding; `.` and `..` are paths).
pub fn valid_ifname(name: &str) -> bool {
    (1..=IFNAME_MAX).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        && ![".", "..", "all", "default"].contains(&name)
}

/// The host's own table: the forward hook's default drop, which no other
/// table carries (k2_host_fw has no forward chain). Only a VM tap out of
/// the uplink, and replies back to a tap, pass it; each VM's own table
/// narrows those further. Root loads it before any forwarding is turned on,
/// so a box with forwarding on routes nothing else.
pub fn host_table(uplink: &str) -> Result<String, String> {
    if !valid_ifname(uplink) || uplink.starts_with("k2v") {
        return Err(format!("uplink {uplink:?}: not an interface name"));
    }
    Ok(format!(
        "add table inet {HOST_TABLE}\n\
         delete table inet {HOST_TABLE}\n\
         table inet {HOST_TABLE} {{\n\
         \tchain forward {{\n\
         \t\ttype filter hook forward priority filter; policy drop;\n\
         \t\tiifname \"k2v*\" oifname \"{uplink}\" accept\n\
         \t\tiifname \"{uplink}\" oifname \"k2v*\" ct state established,related accept\n\
         \t}}\n\
         }}\n"
    ))
}

/// Is `table` a VM's table name (`k2v` + 12 hex), for the sweep of
/// tables with no live lease?
pub fn is_vm_table(table: &str) -> bool {
    table.len() == IFNAME_MAX && table.starts_with("k2v") && table[3..].bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Another live VM whose tap (and table) name is `key`'s: the start is
/// refused rather than replacing that table.
pub fn name_taken<'a>(key: &str, live: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let t = tap_name(key);
    live.into_iter().find(|k| *k != key && tap_name(k) == t)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "4f2a9c1d0e7b4a55c3d8e9f0a1b2c3d4-g1";

    fn golden(name: &str) -> String {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(name);
        std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read golden {}: {e}", p.display()))
    }

    fn check_golden(name: &str, got: &str) {
        if std::env::var_os("K2_VM_GOLDEN_PRINT").is_some() {
            println!("===== {name}\n{got}===== end");
            return;
        }
        assert_eq!(got, golden(name), "golden {name}");
    }

    fn net() -> VmNet {
        VmNet {
            key: KEY.into(),
            vm_range: Cidr::parse("10.213.0.0/16").unwrap(),
            index: 5,
            host_addrs: vec![
                "203.0.113.154".parse().unwrap(),
                "127.0.0.1".parse().unwrap(),
                "10.213.0.21".parse().unwrap(),
                "2001:db8::1".parse().unwrap(),
            ],
            infra: vec![Cidr::parse("198.51.100.10").unwrap(), Cidr::parse("203.0.113.128/25").unwrap()],
            egress: Egress::Masquerade,
            uplink: "eno1".into(),
            new_per_sec: 50,
            new_burst: 100,
            max_flows: 4096,
        }
    }

    #[test]
    fn the_vm_table_matches_its_goldens() {
        check_golden("vm-net-masquerade.nft", &vm_table(&net()).unwrap());
        let snat = VmNet {
            egress: Egress::Ip("198.51.100.20".parse().unwrap()),
            ..net()
        };
        check_golden("vm-net-snat.nft", &vm_table(&snat).unwrap());
        check_golden("vm-net-host.nft", &host_table("eno1").unwrap());
        check_golden("vm-net-remove.nft", &drop_vm_table(&tap_name(KEY), &FAMILIES));
    }

    #[test]
    fn names_fit_ifnamsiz_and_addresses_follow_the_index() {
        let n = net().names().unwrap();
        assert_eq!(n.table, n.tap);
        assert!(n.tap.len() <= IFNAME_MAX && HOST_TABLE.len() <= IFNAME_MAX);
        assert!(is_vm_table(&n.table) && !is_vm_table(HOST_TABLE) && !is_vm_table("k2vm_host"));
        assert_eq!((n.gateway, n.guest), ("10.213.0.21".parse().unwrap(), "10.213.0.22".parse().unwrap()));
        assert_eq!(
            vm_addrs(Cidr::parse("10.213.0.0/16").unwrap(), 0).unwrap(),
            ("10.213.0.1".parse().unwrap(), "10.213.0.2".parse().unwrap())
        );
        assert!(vm_addrs(Cidr::parse("10.213.0.0/16").unwrap(), 16384).is_err());
        assert!(vm_addrs(Cidr::parse("10.213.0.0/31").unwrap(), 0).is_err());
        assert!(vm_addrs(Cidr::parse("fd00::/64").unwrap(), 0).is_err());
    }

    #[test]
    fn every_listed_range_is_blocked() {
        let b = net().blocked_v4();
        for r in BLOCKED_V4 {
            assert!(b.contains(&r.to_string()), "{r}");
        }
        for r in [
            "192.88.99.0/24",
            "192.0.2.0/24",
            "198.51.100.0/24",
            "203.0.113.0/24",
            "255.255.255.255/32",
            "169.254.0.0/16",
            "100.64.0.0/10",
        ] {
            assert!(b.contains(&r.to_string()), "{r}");
        }
        // Every host address, the VM range and the infra ranges.
        for r in [
            "203.0.113.154/32",
            "127.0.0.1/32",
            "10.213.0.21/32",
            "10.213.0.0/16",
            "198.51.100.10/32",
            "203.0.113.128/25",
        ] {
            assert!(b.contains(&r.to_string()), "{r}");
        }
        let t = vm_table(&net()).unwrap();
        assert!(t.contains("meta nfproto ipv6 drop"), "v6 is never offered");
        assert!(t.contains("tcp dport { 25, 465, 587 } drop"));
        let tap = tap_name(KEY);
        assert!(t.contains(&format!("log prefix \"k2vm {tap} new flows over: \"")), "trips name the tap");
        assert!(!t.contains(KEY) && !t.contains(&KEY[..16]), "never the key (the kernel log is readable by adm)");
        assert!(!t.contains("dnat") && !t.contains("redirect"), "nothing reaches in");
    }

    /// A packet conntrack calls `invalid` (an ACK or RST of no flow it
    /// knows) is dropped before the caps and the accept, so it never
    /// passes the new-flow rate or the flow cap and never leaves un-NATted;
    /// and the NAT applies only to the VM's tap out of the uplink.
    #[test]
    fn invalid_packets_are_dropped_first_and_the_nat_is_scoped() {
        let t = vm_table(&net()).unwrap();
        let tap = tap_name(KEY);
        let from_vm = t.split("chain from_vm {\n").nth(1).unwrap().split("\t}\n").next().unwrap();
        let rules: Vec<&str> = from_vm.lines().map(str::trim).collect();
        let at = |r: &str| rules.iter().position(|l| *l == r).unwrap_or_else(|| panic!("{r:?} not in {rules:?}"));
        assert_eq!(at(INVALID_DROP), 1, "right after the v6 drop: {rules:?}");
        assert_eq!(INVALID_DROP, "ct state invalid,untracked drop", "untracked too: a later notrack rule skips nothing");
        for later in ["ip saddr != 10.213.0.22 drop", "accept"] {
            assert!(at(INVALID_DROP) < at(later), "{later}");
        }
        assert!(rules.iter().filter(|l| l.contains("ct state new")).all(|l| at(l) > at(INVALID_DROP)));
        let nat = |e: Egress| {
            let t = vm_table(&VmNet { egress: e, ..net() }).unwrap();
            t.split("priority srcnat; policy accept;\n").nth(1).unwrap().lines().next().unwrap().trim().to_string()
        };
        assert_eq!(nat(Egress::Masquerade), format!("iifname \"{tap}\" oifname \"eno1\" ip saddr 10.213.0.22 masquerade"));
        assert_eq!(
            nat(Egress::Ip("198.51.100.20".parse().unwrap())),
            format!("iifname \"{tap}\" oifname \"eno1\" ip saddr 10.213.0.22 snat ip to 198.51.100.20")
        );
        for bad in ["", "k2vf29c4549775c", "eno1\" accept", "all"] {
            assert!(VmNet { uplink: bad.into(), ..net() }.names().is_err(), "{bad:?}");
        }
    }

    /// What the watch compares a live table with, read off the scripts
    /// root loads (the goldens).
    #[test]
    fn a_table_s_shape_is_read_off_its_script() {
        let base = |kind: &str, hook: &str, prio: i64, policy: &str| {
            Some(Hook {
                kind: kind.into(),
                hook: hook.into(),
                prio,
                policy: policy.into(),
            })
        };
        let c = |name: &str, hook: Option<Hook>, rules: usize| ChainShape {
            name: name.into(),
            hook,
            rules,
        };
        let want = TableShape {
            chains: vec![
                c("prerouting", base("filter", "prerouting", -450, "accept"), 1),
                c(FROM_TAP, None, 4),
                c("forward", base("filter", "forward", 0, "accept"), 2),
                c("input", base("filter", "input", 0, "accept"), 1),
                c(FROM_VM, None, 11),
                c("new_over", None, 2),
                c("flows_over", None, 2),
                c("to_vm", None, 3),
                c("to_host", None, 1),
                c("postrouting", base("nat", "postrouting", 100, "accept"), 1),
                c(FROM_TAP_ARP, base("filter", "input", 0, "accept"), 1),
            ],
            sets: vec![BLOCKED_SET.into()],
        };
        for g in ["vm-net-masquerade.nft", "vm-net-snat.nft"] {
            assert_eq!(shape_of(&golden(g)).unwrap(), want, "{g}");
        }
        assert_eq!(shape_of(&vm_table(&net()).unwrap()).unwrap(), want);
        assert_eq!(
            shape_of(&host_table("eno1").unwrap()).unwrap(),
            TableShape {
                chains: vec![c("forward", base("filter", "forward", 0, "drop"), 2)],
                sets: vec![],
            }
        );
        assert!(shape_of(&drop_vm_table(&tap_name(KEY), &FAMILIES)).is_err(), "no chains");
        assert!(shape_of("table inet x {\n\tchain c {\n\t\ttype filter hook input priority mangle; policy accept;\n\t}\n}\n").is_err());
    }

    /// A new TCP flow must start with a bare SYN, whatever conntrack's
    /// tcp_loose says: the rule comes right after the invalid drop, before
    /// the source check, the caps and the accept.
    #[test]
    fn a_new_tcp_flow_must_start_with_a_bare_syn() {
        let t = vm_table(&net()).unwrap();
        let from_vm = t.split("chain from_vm {\n").nth(1).unwrap().split("\t}\n").next().unwrap();
        let rules: Vec<&str> = from_vm.lines().map(str::trim).collect();
        let at = |r: &str| rules.iter().position(|l| *l == r).unwrap_or_else(|| panic!("{r:?} not in {rules:?}"));
        assert_eq!(at(NEW_TCP_NOT_SYN), at(INVALID_DROP) + 1, "{rules:?}");
        assert_eq!(NEW_TCP_NOT_SYN, "tcp flags & (fin|syn|rst|ack) != syn ct state new drop");
        for later in ["ip saddr != 10.213.0.22 drop", "ip daddr @blocked4 drop", "accept"] {
            assert!(at(NEW_TCP_NOT_SYN) < at(later), "{later}");
        }
        assert!(rules.iter().filter(|l| l.contains("ct state new") && l.contains("jump")).all(|l| at(l) > at(NEW_TCP_NOT_SYN)));
        let snat = vm_table(&VmNet { egress: Egress::Ip("198.51.100.20".parse().unwrap()), ..net() }).unwrap();
        assert!(snat.contains(&format!("\t\t{INVALID_DROP}\n\t\t{NEW_TCP_NOT_SYN}\n")));
    }

    #[test]
    fn inputs_are_checked() {
        assert!(VmNet { infra: vec![], ..net() }.names().unwrap_err().contains("infra"));
        assert!(VmNet {
            key: "x; drop".into(),
            ..net()
        }
        .names()
        .is_err());
        assert!(VmNet { new_per_sec: 0, ..net() }.names().is_err());
        assert!(VmNet { max_flows: 1 << 20, ..net() }.names().is_err());
        for bad in [
            "",
            "k2v*",
            "eno1\" accept",
            "a-very-long-ifname",
            "k2vf29c4549775c",
            ".",
            "..",
            "all",
            "default",
        ] {
            assert!(host_table(bad).is_err(), "{bad:?}");
        }
        let h = host_table("eno1").unwrap();
        assert!(h.contains("policy drop;") && !h.contains("dnat"), "{h}");
        assert!(Cidr::parse("10.0.0.1/8").unwrap_err().contains("host bits"));
        assert!(Cidr::parse("10.0.0.0/33").is_err());
        assert!(Cidr::parse("x").is_err());
        assert_eq!(Cidr::parse("1.2.3.4").unwrap().to_string(), "1.2.3.4/32");
        assert!(Cidr::parse("10.0.0.0/8").unwrap().contains("10.9.8.7".parse().unwrap()));
        assert!(!Cidr::parse("10.0.0.0/8").unwrap().contains("11.0.0.1".parse().unwrap()));
    }

    /// Each new flow from the VM carries its conntrack mark, and only flows
    /// with that mark pass either way, so a flow an ended VM left on the
    /// same /30 never reaches the next VM there.
    #[test]
    fn a_vm_s_flows_carry_its_mark_both_ways() {
        let t = vm_table(&net()).unwrap();
        let tap = tap_name(KEY);
        assert_eq!(tap, "k2vf29c4549775c");
        assert_eq!(ct_mark(&tap), Some(0xf29c_4549));
        let chain = |name: &str| -> Vec<String> {
            let c = t.split(&format!("chain {name} {{\n")).nth(1).unwrap().split("\t}\n").next().unwrap();
            c.lines().map(|l| l.trim().to_string()).collect()
        };
        let from_vm = chain(FROM_VM);
        let n = from_vm.len();
        assert_eq!(
            from_vm[n - 3..],
            ["ct state new ct mark set 0xf29c4549", "ct mark != 0xf29c4549 drop", "accept"],
            "marked last, after every drop and cap: {from_vm:?}"
        );
        assert_eq!(chain("to_vm"), ["meta nfproto ipv6 drop", "ct state established,related ct mark 0xf29c4549 accept", "drop"]);
        assert!(!t.contains("ct state established,related accept"), "no reply passes without the mark");
        // Never 0 (every unmarked flow's) or the probe's, only for our names.
        assert_eq!(ct_mark(&format!("k2v{PROBE_MARK:08x}ffff")), Some(PROBE_MARK + 1));
        assert_ne!(PROBE_MARK, 0);
        assert_eq!(ct_mark("k2v00000000ffff"), Some(1));
        assert_eq!(ct_mark("k2v00000001ffff"), Some(1));
        assert_eq!(ct_mark("k2vm_host"), None);
        assert_eq!(ct_mark("eno1"), None);
    }

    /// What a VM sends is checked before the host's shared reassembly and
    /// conntrack see it: its own address, no IPv6, no fragment, no blocked
    /// destination; only what its own tap sends.
    #[test]
    fn a_vm_s_packets_are_checked_before_reassembly_and_conntrack() {
        let t = vm_table(&net()).unwrap();
        let tap = tap_name(KEY);
        let chain = |name: &str| -> Vec<String> {
            let c = t.split(&format!("chain {name} {{\n")).nth(1).unwrap().split("\t}\n").next().unwrap();
            c.lines().map(|l| l.trim().to_string()).collect()
        };
        // Before NF_IP_PRI_CONNTRACK_DEFRAG (-400).
        assert_eq!(
            chain("prerouting"),
            ["type filter hook prerouting priority -450; policy accept;".to_string(), format!("iifname \"{tap}\" jump from_tap")],
            "nothing but the VM's tap"
        );
        assert_eq!(
            chain(FROM_TAP),
            ["meta nfproto ipv6 drop", "ip saddr != 10.213.0.22 drop", "ip frag-off & 0x3fff != 0 drop", "ip daddr @blocked4 drop"]
        );
        assert_eq!(
            chain(FROM_TAP_ARP),
            ["type filter hook input priority filter; policy accept;".to_string(), format!("iifname \"{tap}\" arp saddr ip != 10.213.0.22 drop")]
        );
        assert!(t.contains(&format!("table arp {tap} {{\n\tchain from_tap_arp")));
    }

    #[test]
    fn a_mark_clash_with_a_live_vm_is_found() {
        assert_eq!(mark_taken(KEY, [KEY]), None, "itself isn't a clash");
        let other = format!("{}-g2", "bb".repeat(16));
        assert_eq!(mark_taken(KEY, [other.as_str()]), None);
        // Two taps whose names differ in the last four digits share a mark.
        assert!(same_mark("k2vf29c4549775c", "k2vf29c4549aaaa"));
        assert!(!same_mark("k2vf29c4549775c", "k2vf29c4548775c"));
    }

    #[test]
    fn a_name_clash_with_a_live_vm_is_found() {
        assert_eq!(name_taken(KEY, [KEY]), None, "itself isn't a clash");
        let other = format!("{}-g2", "bb".repeat(16));
        assert_eq!(name_taken(KEY, [other.as_str()]), None);
    }
}
