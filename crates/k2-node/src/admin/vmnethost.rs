//! The microVM's network, root wiring. The rules themselves are
//! [`super::vmnet`] (pure, golden-tested); this loads, refreshes and
//! removes them, makes each VM's tap, and turns forwarding on and off.
//!
//! **Order, always.** The host table ([`HOST_TABLE`], the forward hook's
//! default drop) is loaded at root start, before any forwarding. A VM's
//! network comes up as ([`up_plan`]): its table (before its tap exists,
//! so the lock-free watch never sees the tap without it), its tap (owned by
//! the VM's VMM uid and gid), the tap's sysctls, the gateway address, link
//! up, then forwarding: the uplink's, then the tap's. It goes down tap
//! first, table last, and once no VM tap is left the uplink's forwarding
//! goes off again. Forwarding is per interface
//! (`net.ipv4.conf.<if>.forwarding`; the kernel forwards what arrives on an
//! interface with it on), never the global `ip_forward`, which stays 0.
//!
//! **Fail closed.** If a table of ours disappears (a `flush ruleset`:
//! Ubuntu's own `nftables.service` starts with one), a VM's packets would
//! meet no rules of ours, and with its `to_host` drop gone the guest could
//! reach the host itself by its gateway. So [`close_all`] turns forwarding
//! off on the uplink and every VM tap AND takes every VM tap's link down; a
//! tap comes back up only after a good reload of the host table and its
//! own. The watch ([`NetEvents`]) wakes on every nftables table change and
//! address change (netlink), and every [`WATCH_SECS`] regardless. Each tick
//! first runs [`guard`] without the VM lock, so a start's long disk prepare
//! can't blind it: a missing table, unreadable tables or no valid config
//! closes everything. A table counts as there only if it holds what root
//! loads into it ([`table_holds`]): its chains with their hooks,
//! priorities, policies and rule counts and no other chain or set, and its
//! blocked set with every range root always blocks; and, since root notes
//! what nft lists for each table right after loading it ([`load_noted`]),
//! exactly that listing, so a rule changed in place or a host address taken
//! out of the set counts too, and so does a host table loaded for another
//! uplink. A replaced nft may list a table in its own way: every table is
//! then loaded and noted again, and nothing closes. A flushed chain or an
//! emptied set closes everything just as a lost table does. Then
//! [`refresh`] under the lock reloads and reopens (an unreadable lease file
//! closes everything too). Root start closes everything before its
//! recovery, then reopens each live VM. A VM tap with no live lease stays
//! down until the sweep. A changed host address re-renders every VM table
//! (each an atomic replace). The VM range's own addresses (the taps'
//! gateways) don't count as a change, so one VM's start or stop leaves the
//! others' rate and flow state alone.
//!
//! **Ready** ([`net_ready`]) offers `public` only with a valid
//! `[microvm.net]` (infra required, the pinned pool home inside it), the
//! uplink there, the egress IP on the host, `nf_conntrack_max` enough for
//! every VM's flow cap plus [`CONNTRACK_RESERVE`], IPv6 forwarding off,
//! the host table loaded as root renders it, and no forward drop K2
//! doesn't own (Docker's iptables `FORWARD` policy drop is reported
//! plainly; a foreign chain's drop *rules* under an accept policy are not
//! read). No DNAT, ever: no rule here or in [`super::vmnet`] opens anything
//! inbound.
//!
//! **Flows.** Each VM's table marks its flows with the VM's conntrack
//! mark and passes only flows with it ([`super::vmnet::ct_mark`]); its
//! network goes down tap first, then its flows are flushed by that mark
//! ([`ct_flush_mark`], ctnetlink), then its table. A flow of an ended VM
//! never reaches the next VM on its /30, and ended VMs'
//! flows don't fill the conntrack table that `max_vms` sizes.
//!
//! Only fixed argv (`ip`, `nft -f -`), never a shell; every name is
//! checked ([`valid_ifname`], [`is_vm_table`]) before it reaches a command
//! or a `/proc/sys` path.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use k2_brand::PRODUCT_NAME;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::vm::{tap_name, VmUids};
use super::vmnet::{
    arp_probe, drop_vm_table, host_table, is_vm_table, shape_of, valid_ifname, vm_addrs, vm_table, Cidr, Egress, TableShape, VmNet, VmNetNames, FAMILIES,
    BLOCKED_SET, BLOCKED_V4, FLOWS_MAX, FLOWS_MIN, HOST_TABLE, NEW_BURST_MAX, NEW_PER_SEC_MAX,
};

/// Conntrack entries kept for the host itself beside every VM's cap.
pub const CONNTRACK_RESERVE: u64 = 65_536;
/// The watch looks at least this often, events or not.
pub const WATCH_SECS: u64 = 5;
/// Where root notes the uplink it turned forwarding on for (so it can be
/// turned off after a restart, even if the config changed).
pub const UPLINK_FILE: &str = "vm-uplink";

/// Ranges a `vm_range` may come from (always blocked as a destination).
const PRIVATE_V4: [&str; 4] = ["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "100.64.0.0/10"];

/// Root's `[microvm.net]`. Absent: VMs get network `none` only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VmNetConfig {
    /// The interface VM traffic leaves by (the default route's).
    pub uplink: String,
    /// The private range the VMs' /30s come from, by lease index.
    pub vm_range: String,
    /// The pool home, every K2 server this box talks to, the other pool
    /// nodes: never reachable from a guest. Required.
    pub infra: Vec<String>,
    /// The pool home's addresses, resolved and pinned when this file was
    /// written. Each must be inside `infra`, or no VM gets `public`.
    pub pool_home: Vec<IpAddr>,
    /// The host's extra IP for VMs (SNAT). Absent: masquerade behind the
    /// uplink's address.
    #[serde(default)]
    pub egress_ip: Option<Ipv4Addr>,
    /// New flows (TCP and UDP) per second per VM, and the burst over it.
    #[serde(default = "default_per_sec")]
    pub new_per_sec: u32,
    #[serde(default = "default_burst")]
    pub new_burst: u32,
    /// Live flows per VM.
    #[serde(default = "default_flows")]
    pub max_flows: u32,
}

fn default_per_sec() -> u32 {
    50
}
fn default_burst() -> u32 {
    100
}
fn default_flows() -> u32 {
    4096
}

/// A checked `[microvm.net]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetPlan {
    pub uplink: String,
    pub vm_range: Cidr,
    pub infra: Vec<Cidr>,
    pub egress: Egress,
    pub new_per_sec: u32,
    pub new_burst: u32,
    pub max_flows: u32,
    /// VMs at once (`[microvm] max_vms`): the /30s the range
    /// must hold and the conntrack sizing. Not the id range's slots, which
    /// only set how far the ids rotate.
    pub max_vms: u32,
}

/// Is `inner` wholly inside `outer`?
fn within(outer: &Cidr, inner: &Cidr) -> bool {
    outer.len <= inner.len && outer.contains(inner.addr)
}

fn v4_blocked(ip: Ipv4Addr) -> bool {
    BLOCKED_V4
        .iter()
        .any(|c| Cidr::parse(c).expect("a valid built-in range").contains(IpAddr::V4(ip)))
}

impl VmNetConfig {
    /// Check it for `max_vms` VMs at once.
    pub fn check(&self, max_vms: u32) -> Result<NetPlan, String> {
        let e = |m: String| format!("[microvm.net] {m}");
        if !valid_ifname(&self.uplink) || self.uplink.starts_with("k2v") {
            return Err(e(format!(
                "uplink {:?}: an interface name (1-15 of A-Z a-z 0-9 . _ -), not a VM tap",
                self.uplink
            )));
        }
        let vm_range = Cidr::parse(&self.vm_range).map_err(e)?;
        if !PRIVATE_V4.iter().any(|p| within(&Cidr::parse(p).expect("a valid built-in range"), &vm_range)) {
            return Err(e(format!(
                "vm_range {vm_range}: inside 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16 or 100.64.0.0/10"
            )));
        }
        if max_vms == 0 {
            return Err(e("[microvm] max_vms is 0".into()));
        }
        vm_addrs(vm_range, max_vms - 1).map_err(|m| e(format!("{m}: too small for [microvm] max_vms = {max_vms}")))?;
        if self.infra.is_empty() {
            return Err(e(format!("infra: required (the pool home and every {PRODUCT_NAME} server and pool node)")));
        }
        let infra = self
            .infra
            .iter()
            .map(|c| Cidr::parse(c).map_err(|m| e(format!("infra: {m}"))))
            .collect::<Result<Vec<_>, _>>()?;
        if self.pool_home.is_empty() {
            return Err(e("pool_home: required (its addresses, pinned)".into()));
        }
        for a in &self.pool_home {
            if !infra.iter().any(|c| c.contains(*a)) {
                return Err(e(format!("pool_home {a} is not inside infra")));
            }
        }
        if !(1..=NEW_PER_SEC_MAX).contains(&self.new_per_sec) || !(1..=NEW_BURST_MAX).contains(&self.new_burst) {
            return Err(e(format!("new flows: 1-{NEW_PER_SEC_MAX}/s, burst 1-{NEW_BURST_MAX}")));
        }
        if !(FLOWS_MIN..=FLOWS_MAX).contains(&self.max_flows) {
            return Err(e(format!("max_flows: {FLOWS_MIN}-{FLOWS_MAX}")));
        }
        let egress = match self.egress_ip {
            Some(ip) if v4_blocked(ip) => return Err(e(format!("egress_ip {ip}: not a public address"))),
            Some(ip) => Egress::Ip(ip),
            None => Egress::Masquerade,
        };
        Ok(NetPlan {
            uplink: self.uplink.clone(),
            vm_range,
            infra,
            egress,
            new_per_sec: self.new_per_sec,
            new_burst: self.new_burst,
            max_flows: self.max_flows,
            max_vms,
        })
    }
}

impl NetPlan {
    /// VM `key`'s rules at lease `index`, blocking `host_addrs`.
    pub fn vm(&self, key: &str, index: u32, host_addrs: Vec<IpAddr>) -> VmNet {
        VmNet {
            key: key.to_string(),
            vm_range: self.vm_range,
            index,
            host_addrs,
            infra: self.infra.clone(),
            egress: self.egress,
            uplink: self.uplink.clone(),
            new_per_sec: self.new_per_sec,
            new_burst: self.new_burst,
            max_flows: self.max_flows,
        }
    }

    /// What every VM table blocks whatever the host's addresses: the
    /// built-in ranges, the VM range and the infra ranges (v4).
    pub fn must_block(&self) -> Vec<Cidr> {
        let mut v: Vec<Cidr> = BLOCKED_V4.iter().map(|c| Cidr::parse(c).expect("a valid built-in range")).collect();
        v.push(self.vm_range);
        v.extend(self.infra.iter().filter(|c| c.addr.is_ipv4()).copied());
        v
    }

    /// What a VM's table holds once loaded: the same for every VM.
    pub fn vm_shape(&self) -> Result<TableShape, String> {
        shape_of(&vm_table(&self.vm(SHAPE_KEY, 0, vec![]))?)
    }

    /// What the host table holds once loaded.
    pub fn host_shape(&self) -> Result<TableShape, String> {
        shape_of(&host_table(&self.uplink)?)
    }

    /// Conntrack entries every VM's cap plus the host's reserve need.
    pub fn conntrack_needed(&self) -> u64 {
        u64::from(self.max_flows) * u64::from(self.max_vms) + CONNTRACK_RESERVE
    }
}

/// Any VM key: the shape of a VM's table doesn't depend on it.
const SHAPE_KEY: &str = "00000000000000000000000000000000-g1";

/// What Ready reads off the machine for the network.
#[derive(Debug, Clone)]
pub struct NetFacts {
    pub conntrack_max: Result<u64, String>,
    /// `net.ipv6.conf.all.forwarding`.
    pub ipv6_forwarding: Result<bool, String>,
    /// Forward drops K2 doesn't own ([`foreign_forward_drops`]).
    pub foreign_forward: Result<Vec<String>, String>,
    /// The host table as `nft -j` lists it (`None`: not loaded).
    pub host_table: Result<Option<String>, String>,
    /// What root noted when it loaded it.
    pub host_note: Option<Note>,
    /// The interfaces.
    pub links: Result<BTreeSet<String>, String>,
    pub host_addrs: Result<Vec<IpAddr>, String>,
    /// Can the kernel flush conntrack by mark ([`ct_flush_ready`])?
    pub ct_flush: Result<(), String>,
    /// Can it load a VM table's arp half ([`arp_ready`])?
    pub arp: Result<(), String>,
}

/// May VMs here get `public`? The checked plan, or why not. Pure.
pub fn net_ready(net: Option<&VmNetConfig>, max_vms: u32, f: &NetFacts) -> Result<NetPlan, String> {
    let net = net.ok_or("no [microvm.net]: VMs get network none only")?;
    let p = net.check(max_vms)?;
    let mut why = Vec::new();
    match &f.links {
        Ok(l) if l.contains(&p.uplink) => {}
        Ok(_) => why.push(format!("the uplink {} isn't here", p.uplink)),
        Err(e) => why.push(e.clone()),
    }
    match (&f.host_addrs, &p.egress) {
        // Each VM's table blocks them all.
        (Err(e), _) => why.push(format!("this host's addresses can't be read: {e}")),
        (Ok(a), Egress::Ip(ip)) if !a.contains(&IpAddr::V4(*ip)) => why.push(format!("egress_ip {ip} isn't an address of this host")),
        (Ok(_), _) => {}
    }
    match &f.conntrack_max {
        Ok(n) if *n < p.conntrack_needed() => why.push(format!(
            "nf_conntrack_max {n} is below {} ({} flows x {} VMs at once ([microvm] max_vms) + {CONNTRACK_RESERVE} for the host)",
            p.conntrack_needed(),
            p.max_flows,
            p.max_vms
        )),
        Ok(_) => {}
        Err(e) => why.push(format!("nf_conntrack_max: {e}")),
    }
    if let Err(e) = &f.ct_flush {
        why.push(format!("a VM's flows couldn't be removed at its release ({e})"));
    }
    if let Err(e) = &f.arp {
        why.push(format!("nft can't load an arp table here, which each VM's table needs ({e})"));
    }
    match &f.ipv6_forwarding {
        Ok(false) => {}
        Ok(true) => why.push("IPv6 forwarding is on (net.ipv6.conf.all.forwarding=1); VMs get no IPv6 and the host must not route it".into()),
        Err(e) => why.push(format!("IPv6 forwarding: {e}")),
    }
    match &f.foreign_forward {
        Ok(d) if d.is_empty() => {}
        Ok(d) => why.push(format!("a forward drop {PRODUCT_NAME} doesn't own would drop VM traffic: {}", d.join("; "))),
        Err(e) => why.push(format!("the forward chains: {e}")),
    }
    match &f.host_table {
        Ok(Some(j)) => {
            let noted = || match (&f.host_note, host_table(&p.uplink)) {
                (Some(n), Ok(s)) => n.differs(j, Some(&s)).map_or(Ok(()), Err),
                _ => Ok(()),
            };
            if let Err(e) = p.host_shape().and_then(|s| table_holds(j, HOST_TABLE, &s, &[])).and_then(|()| noted()) {
                why.push(format!(
                    "the {HOST_TABLE} table isn't as root loads it ({e}); root reloads it before any forwarding"
                ));
            }
        }
        Ok(None) => why.push(format!(
            "the {HOST_TABLE} table isn't loaded (root loads it at start, before any forwarding; see its log)"
        )),
        Err(e) => why.push(format!("nft: {e}")),
    }
    if why.is_empty() {
        Ok(p)
    } else {
        Err(why.join("; "))
    }
}

/// The checked `[microvm.net]` of `cfg`, for its `max_vms` (never the id
/// range's slots), if it is valid.
pub fn plan_for(cfg: &super::vm::MicroVmConfig) -> Option<NetPlan> {
    cfg.net.as_ref().and_then(|n| n.check(cfg.max_vms).ok())
}

/// [`net_ready`] for `cfg`, sized by its `max_vms`.
pub fn ready_for(cfg: &super::vm::MicroVmConfig, f: &NetFacts) -> Result<NetPlan, String> {
    net_ready(cfg.net.as_ref(), cfg.max_vms, f)
}

/// The forward base chains with policy drop that aren't K2's, from
/// `nft -j list chains`. Pure.
pub fn foreign_forward_drops(json: &str) -> Result<Vec<String>, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("nft -j: {e}"))?;
    let items = v["nftables"].as_array().ok_or("nft -j: no nftables array")?;
    let mut out = Vec::new();
    for c in items.iter().filter_map(|i| i.get("chain")) {
        let (fam, table, name) = (
            c["family"].as_str().unwrap_or("?"),
            c["table"].as_str().unwrap_or("?"),
            c["name"].as_str().unwrap_or("?"),
        );
        let ours = fam == "inet" && (table == HOST_TABLE || is_vm_table(table));
        if c["hook"] == "forward" && c["policy"] == "drop" && !ours {
            out.push(format!("{fam} {table} chain {name} (policy drop)"));
        }
    }
    Ok(out)
}

/// One element of an IPv4 interval set as `nft -j` lists it (an
/// address, a prefix or a range, maybe wrapped as `elem`), as the
/// addresses it covers.
fn elem_range(v: &Value) -> Option<(u32, u32)> {
    if let Some(inner) = v.get("elem").and_then(|e| e.get("val")) {
        return elem_range(inner);
    }
    let addr = |v: &Value| v.as_str().and_then(|s| s.parse::<Ipv4Addr>().ok()).map(u32::from);
    if let Some(a) = addr(v) {
        return Some((a, a));
    }
    if let Some(p) = v.get("prefix") {
        return cidr_range(&Cidr {
            addr: IpAddr::V4(addr(&p["addr"])?.into()),
            len: u8::try_from(p["len"].as_u64()?).ok()?,
        });
    }
    match v.get("range").and_then(Value::as_array).map(Vec::as_slice) {
        Some([lo, hi]) => Some((addr(lo)?, addr(hi)?)).filter(|(lo, hi)| lo <= hi),
        _ => None,
    }
}

/// The addresses a v4 range covers.
fn cidr_range(c: &Cidr) -> Option<(u32, u32)> {
    let IpAddr::V4(a) = c.network() else { return None };
    if c.len > 32 {
        return None;
    }
    let host = if c.len == 0 { u32::MAX } else { (1u32 << (32 - c.len)).wrapping_sub(1) };
    Some((u32::from(a), u32::from(a) | host))
}

/// Does `json` (`nft -j list table inet <table>`) hold what root loads
/// into `table`? Every chain of `want` with its hook, type,
/// priority and policy and exactly its number of rules, and no other
/// chain; every set with elements, and no other set; and every range of
/// `blocks` inside one element of the blocked set (nft's auto-merge may
/// join ranges, never split one). Pure. The rules' text and the rest of
/// the set are compared with what root itself loaded, when it noted that
/// ([`load_noted`], [`bad_tables`]); this is what holds without a note
/// (Ready, a root just started).
pub fn table_holds(json: &str, table: &str, want: &TableShape, blocks: &[Cidr]) -> Result<(), String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("nft -j: {e}"))?;
    let items = v["nftables"].as_array().ok_or("nft -j: no nftables array")?;
    let ours = |o: &&Value| (o["family"] == "inet" || o["family"] == "arp") && o["table"] == table;
    let of = |kind: &'static str| items.iter().filter_map(move |i| i.get(kind)).filter(ours);
    let mut why = Vec::new();
    for c in &want.chains {
        let Some(got) = of("chain").find(|o| o["name"] == c.name.as_str()) else {
            why.push(format!("chain {} is gone", c.name));
            continue;
        };
        match &c.hook {
            Some(h) => {
                let same = got["type"] == h.kind.as_str()
                    && got["hook"] == h.hook.as_str()
                    && got["prio"].as_i64() == Some(h.prio)
                    && got["policy"] == h.policy.as_str();
                if !same {
                    let s = |k: &str| match &got[k] {
                        Value::String(s) => s.clone(),
                        Value::Null => "-".into(),
                        v => v.to_string(),
                    };
                    why.push(format!(
                        "chain {}: {} {} {} policy {}, root loads {} {} {} policy {}",
                        c.name,
                        s("type"),
                        s("hook"),
                        s("prio"),
                        s("policy"),
                        h.kind,
                        h.hook,
                        h.prio,
                        h.policy
                    ));
                }
            }
            None if got.get("hook").is_some() => why.push(format!("chain {} has a hook", c.name)),
            None => {}
        }
        let n = of("rule").filter(|r| r["chain"] == c.name.as_str()).count();
        if n != c.rules {
            why.push(format!("chain {}: {n} rule(s), root loads {}", c.name, c.rules));
        }
    }
    for c in of("chain").filter(|o| !want.chains.iter().any(|c| o["name"] == c.name.as_str())) {
        why.push(format!("chain {} isn't root's", c["name"].as_str().unwrap_or("?")));
    }
    for set in of("set").filter(|o| !want.sets.iter().any(|n| o["name"] == n.as_str())) {
        why.push(format!("set {} isn't root's", set["name"].as_str().unwrap_or("?")));
    }
    for name in &want.sets {
        let Some(set) = of("set").find(|o| o["name"] == name.as_str()) else {
            why.push(format!("set {name} is gone"));
            continue;
        };
        let elems = set.get("elem").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        if elems.is_empty() {
            why.push(format!("set {name} is empty"));
            continue;
        }
        if name == BLOCKED_SET {
            let have: Vec<(u32, u32)> = elems.iter().filter_map(elem_range).collect();
            let lacks: Vec<String> = blocks
                .iter()
                .filter(|b| match cidr_range(b) {
                    Some((lo, hi)) => !have.iter().any(|(a, z)| *a <= lo && hi <= *z),
                    None => false,
                })
                .map(|b| b.to_string())
                .collect();
            if !lacks.is_empty() {
                why.push(format!("set {name} lacks {}", lacks.join(", ")));
            }
        }
    }
    if why.is_empty() {
        Ok(())
    } else {
        Err(why.join("; "))
    }
}

/// The tables VM taps `taps` need (the host table too) that are gone or
/// don't hold what root loads, each with why. `list` is
/// `nft -j list table inet <t>`. A table with a note in `noted` (what nft
/// listed right after root loaded it, [`load_noted`]) must list exactly
/// that: a rule changed in place, an element taken out of the blocked
/// set (the host's own addresses too) or anything added counts as lost;
/// none of our rules lists anything that moves by itself (no counters).
/// An nft that can't run is waited for once, not once a table: the caller
/// may have every VM's network to close.
pub fn bad_tables<'a>(
    p: &NetPlan,
    taps: impl IntoIterator<Item = &'a String>,
    tables: &BTreeSet<String>,
    list: &dyn Fn(&str) -> Result<String, String>,
    noted: &BTreeMap<String, Note>,
) -> Vec<(String, String)> {
    let (host, vm, blocks) = (p.host_shape(), p.vm_shape(), p.must_block());
    let host_script = host_table(&p.uplink);
    let away = std::cell::RefCell::new(None::<String>);
    let check = |t: &str, shape: &Result<TableShape, String>, blocks: &[Cidr]| -> Option<String> {
        if !tables.contains(t) {
            return Some("gone".into());
        }
        let shape = match shape {
            Ok(s) => s,
            Err(e) => return Some(format!("its shape: {e}")),
        };
        let known = away.borrow().clone();
        let j = match known.map_or_else(|| list(t), Err) {
            Ok(j) => j,
            Err(e) => {
                if e.starts_with(CANT_RUN) {
                    away.replace(Some(e.clone()));
                }
                return Some(e);
            }
        };
        if let Err(e) = table_holds(&j, t, shape, blocks) {
            return Some(e);
        }
        let n = noted.get(t)?;
        n.differs(&j, if t == HOST_TABLE { host_script.as_deref().ok() } else { None })
    };
    let mut out: Vec<(String, String)> = std::iter::once(HOST_TABLE.to_string())
        .filter_map(|t| check(&t, &host, &[]).map(|w| (t, w)))
        .chain(taps.into_iter().filter_map(|t| check(t.as_str(), &vm, &blocks).map(|w| (t.clone(), w))))
        .collect();
    out.sort();
    out
}

/// A table as `nft -j` lists it: its items (chains, rules, sets), apart
/// from nft's word about itself (its version).
#[derive(Clone, Debug, PartialEq)]
pub struct Listing {
    pub nft: Value,
    pub items: Vec<Value>,
}

impl Listing {
    pub fn parse(json: &str) -> Result<Self, String> {
        let v: Value = serde_json::from_str(json).map_err(|e| format!("nft -j: {e}"))?;
        let all = v["nftables"].as_array().ok_or("nft -j: no nftables array")?;
        Ok(Listing {
            nft: all.iter().find_map(|i| i.get("metainfo")).cloned().unwrap_or(Value::Null),
            items: all.iter().filter(|i| i.get("metainfo").is_none()).cloned().collect(),
        })
    }
}

/// What root loaded into a table: the script, and what nft listed for it
/// right after.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub script: String,
    pub listing: Listing,
}

impl Note {
    /// Why `json`, the table as nft lists it now, isn't what root loaded.
    /// `script`: what root would load now, if that must be the same too
    /// (the host table names the uplink). Values are compared, not text.
    /// Another nft than the one that made the note may list the same table
    /// in its own way, so its listing decides nothing here:
    /// [`refresh`] loads every table again and notes it anew. Pure.
    pub fn differs(&self, json: &str, script: Option<&str>) -> Option<String> {
        if script.is_some_and(|s| s != self.script) {
            return Some("loaded for another uplink".into());
        }
        match Listing::parse(json) {
            Err(e) => Some(e),
            Ok(now) if now.items == self.listing.items || now.nft != self.listing.nft => None,
            Ok(now) => Some(format!("not what root loaded: {}", listing_diff(&self.listing.items, &now.items))),
        }
    }
}

/// What differs between two listings of a table, briefly: the first item
/// only one of them has (a rule, a set with its elements, a chain). Pure.
pub fn listing_diff(a: &[Value], b: &[Value]) -> String {
    let short = |v: &Value| {
        let s = v.to_string();
        if s.len() > 240 {
            format!("{}…", &s[..s.char_indices().nth(240).map_or(s.len(), |(i, _)| i)])
        } else {
            s
        }
    };
    if let Some(x) = b.iter().find(|x| !a.contains(x)) {
        return format!("now {}", short(x));
    }
    if let Some(x) = a.iter().find(|x| !b.contains(x)) {
        return format!("gone {}", short(x));
    }
    "the order changed".into()
}

fn bad_why(bad: &[(String, String)]) -> String {
    let list: Vec<String> = bad.iter().map(|(t, w)| format!("{t} ({w})")).collect();
    // Each table's own reason says what changed; only tables gone outright
    // suggest a guess (Ubuntu's nftables.service starts with a flush).
    let hint = if bad.iter().all(|(_, w)| w == "gone") { " (a flush ruleset?)" } else { "" };
    format!("LOST: table(s) {}{hint}", list.join(", "))
}

/// The tables in `nft -j list tables`, by name: the families each is in,
/// of those ours are in ([`FAMILIES`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tables(BTreeMap<String, Vec<&'static str>>);

impl Tables {
    /// Pure.
    pub fn parse(json: &str) -> Result<Self, String> {
        let v: Value = serde_json::from_str(json).map_err(|e| format!("nft -j: {e}"))?;
        let items = v["nftables"].as_array().ok_or("nft -j: no nftables array")?;
        let mut t = Self::default();
        for i in items.iter().filter_map(|i| i.get("table")) {
            let family = FAMILIES.into_iter().find(|f| i["family"] == *f);
            if let (Some(f), Some(name)) = (family, i["name"].as_str()) {
                t.0.entry(name.to_string()).or_default().push(f);
            }
        }
        Ok(t)
    }

    /// The tables with an inet half: every whole table of ours has one.
    pub fn inet(&self) -> BTreeSet<String> {
        self.0.iter().filter(|(_, f)| f.contains(&"inet")).map(|(n, _)| n.clone()).collect()
    }

    /// Every VM table with either half here, a lone one too.
    pub fn vm(&self) -> BTreeSet<String> {
        self.0.keys().filter(|n| is_vm_table(n)).cloned().collect()
    }

    /// The families `table` is in (none: it isn't here).
    pub fn families(&self, table: &str) -> &[&'static str] {
        self.0.get(table).map_or(&[], Vec::as_slice)
    }
}

fn strs(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

/// `ip` argv: a persistent tap only the VM's VMM uid may attach to (no
/// group: the frame worker shares the VM's gid).
pub fn tap_argvs(tap: &str, uids: VmUids) -> Vec<Vec<String>> {
    let u = uids.vmm.to_string();
    vec![strs(&["tuntap", "add", "dev", tap, "mode", "tap", "user", &u])]
}

/// `ip` argv: the tap's gateway address (its /30).
pub fn addr_argv(tap: &str, gateway: Ipv4Addr) -> Vec<String> {
    strs(&["addr", "add", &format!("{gateway}/30"), "dev", tap])
}

/// `ip` argv: a link up or down.
pub fn link_argv(tap: &str, up: bool) -> Vec<String> {
    strs(&["link", "set", "dev", tap, if up { "up" } else { "down" }])
}

/// `ip` argv: the tap gone.
pub fn del_argv(tap: &str) -> Vec<String> {
    strs(&["link", "del", "dev", tap])
}

/// `/proc/sys` path of an interface's setting.
fn conf(v: &str, ifname: &str, what: &str) -> PathBuf {
    #[cfg(test)]
    if let Some(d) = planted::progs() {
        return d.join("net").join(v).join("conf").join(ifname).join(what);
    }
    Path::new("/proc/sys/net").join(v).join("conf").join(ifname).join(what)
}

/// The tap's sysctls, set before its address and link up: no IPv6 on it at
/// all (so no link-local address either), no proxy ARP, no redirects either
/// way, no source routes, and ARP answers and announcements only for the
/// tap's own address. Its forwarding is turned on last, after its table.
pub fn tap_sysctls(tap: &str) -> Vec<(PathBuf, &'static str)> {
    vec![
        (conf("ipv6", tap, "disable_ipv6"), "1"),
        (conf("ipv4", tap, "proxy_arp"), "0"),
        (conf("ipv4", tap, "accept_redirects"), "0"),
        (conf("ipv4", tap, "send_redirects"), "0"),
        (conf("ipv4", tap, "accept_source_route"), "0"),
        (conf("ipv4", tap, "arp_ignore"), "1"),
        (conf("ipv4", tap, "arp_announce"), "2"),
        (conf("ipv4", tap, "forwarding"), "0"),
    ]
}

/// An interface's IPv4 forwarding setting.
pub fn forwarding_path(ifname: &str) -> PathBuf {
    conf("ipv4", ifname, "forwarding")
}

/// What root runs for the network; tests record it instead.
pub trait VmNetHost {
    /// Bring VM `key`'s network up at lease `index` for `uids` (see the
    /// module doc for the order). All or nothing: a failure takes down what
    /// was made.
    fn up(&self, key: &str, index: u32, uids: VmUids) -> Result<(), String>;
    /// Take VM `key`'s network down: its forwarding, its tap, its flows
    /// (conntrack, by its mark), its table; the uplink's forwarding once no
    /// VM tap is left. Nothing to do for a VM that has none, on a host with
    /// no nft or whose nft can't list tables too: its release never waits
    /// for a network it hasn't. An error, and nothing taken, while the
    /// interfaces can't be read.
    fn down(&self, key: &str) -> Result<(), String>;
    /// Remove every VM table and tap whose key isn't in `live`. Lines to log.
    fn sweep(&self, live: &[String]) -> Vec<String>;
    /// The seat (the /30 of `vm_range`) of each VM tap here, by the tap's
    /// name, read off its address. A tap has one from its start to its
    /// end, link up or down, so nothing else needs to record it. An error
    /// if the addresses can't be read: never no seats, which would give a
    /// live VM's /30 to the next.
    fn seats(&self) -> Result<BTreeMap<String, u32>, String>;
}

/// Makes a VM's link: a tap in root; a veth in the root proof.
pub type LinkFn = fn(&str, VmUids) -> Vec<Vec<String>>;

/// The machine.
pub struct SystemNet {
    /// The checked `[microvm.net]`, if it is valid.
    pub plan: Option<NetPlan>,
    /// Root's state dir ([`UPLINK_FILE`]).
    pub state_dir: PathBuf,
    pub link: LinkFn,
}

fn find_prog(name: &str) -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(d) = planted::progs() {
        return Some(d.join(name)).filter(|p| p.is_file());
    }
    ["/usr/sbin", "/sbin", "/usr/bin", "/bin"]
        .iter()
        .map(|d| Path::new(d).join(name))
        .find(|p| p.is_file())
}

/// How [`run`]'s error starts when the program never ran: not there, not
/// startable, or without a library it needs (the loader's exit 127).
const CANT_RUN: &str = "can't run ";

fn run(name: &str, args: &[String], stdin: Option<&str>) -> Result<String, String> {
    use std::io::Write;
    let prog = find_prog(name).ok_or_else(|| format!("{CANT_RUN}{name}: not found"))?;
    let mut child = std::process::Command::new(prog)
        .args(args)
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .current_dir("/")
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{CANT_RUN}{name}: {e}"))?;
    if let Some(s) = stdin {
        child.stdin.take().expect("piped").write_all(s.as_bytes()).map_err(|e| format!("{name}: {e}"))?;
    }
    let out = child.wait_with_output().map_err(|e| format!("{name}: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let cant = if out.status.code() == Some(127) { CANT_RUN } else { "" };
        Err(format!("{cant}{name} {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()))
    }
}

fn ip(args: &[String]) -> Result<(), String> {
    #[cfg(test)]
    if let Some(r) = planted::ip(args) {
        return r;
    }
    run("ip", args, None).map(|_| ())
}

/// One atomic `nft -f -`.
pub fn nft_load(script: &str) -> Result<(), String> {
    run("nft", &strs(&["-f", "-"]), Some(script)).map(|_| ())
}

/// What nft listed for each table of ours right after root loaded it
/// ([`load_noted`]); the watch's look holds this lock too, so it never
/// compares a table half way through a load.
fn noted() -> &'static Mutex<BTreeMap<String, Note>> {
    static N: OnceLock<Mutex<BTreeMap<String, Note>>> = OnceLock::new();
    N.get_or_init(Default::default)
}

fn noted_lock() -> std::sync::MutexGuard<'static, BTreeMap<String, Note>> {
    noted().lock().unwrap_or_else(|e| e.into_inner())
}

/// Load `script` (one atomic `nft -f -`) into `table`, then note what nft
/// lists for it, both under the notes' lock ([`bad_tables`]).
pub fn load_noted(table: &str, script: &str) -> Result<(), String> {
    load_noted_with(&mut noted_lock(), table, script, &nft_load, &table_json)
}

/// [`load_noted`] with its two steps given. A load that fails leaves the
/// table as it was, and so its note. A table that loads but can't be
/// listed is an error: nothing opens on a table no one can vouch for.
fn load_noted_with(
    n: &mut BTreeMap<String, Note>,
    table: &str,
    script: &str,
    load: &dyn Fn(&str) -> Result<(), String>,
    list: &dyn Fn(&str) -> Result<String, String>,
) -> Result<(), String> {
    load(script)?;
    match list(table).and_then(|j| Listing::parse(&j)) {
        Ok(listing) => {
            let script = script.to_string();
            n.insert(table.to_string(), Note { script, listing });
            Ok(())
        }
        Err(e) => {
            n.remove(table);
            Err(format!("{table} is loaded, but can't be listed: {e}"))
        }
    }
}

/// Was any of `tables` noted by another nft than `nft`?
fn noted_by_another(n: &BTreeMap<String, Note>, tables: &[&str], nft: &Value) -> bool {
    tables.iter().any(|t| n.get(*t).is_some_and(|n| n.listing.nft != *nft))
}

/// A table of ours is gone: its note too.
fn forget_noted(table: &str) {
    noted_lock().remove(table);
}

/// ctnetlink: `NFNL_SUBSYS_CTNETLINK << 8 | IPCTNL_MSG_CT_DELETE`.
const CT_DELETE: u16 = (1 << 8) | 2;
/// `CTA_MARK`, `CTA_MARK_MASK`.
const CTA_MARK: u16 = 8;
const CTA_MARK_MASK: u16 = 21;
/// Netlink header flags.
const NLM_F_REQUEST: u16 = 1;
const NLM_F_ACK: u16 = 4;

/// The netlink request that deletes every conntrack entry with `mark`
/// (pure): `IPCTNL_MSG_CT_DELETE` with no tuple is ctnetlink's flush, and
/// with `CTA_MARK` and `CTA_MARK_MASK` (all 32 bits) the kernel flushes
/// only the entries whose mark matches. The header names IPv4, all a VM
/// has. Ready asks the kernel first ([`ct_flush_ready`]). Acked.
pub fn ct_flush_msg(mark: u32, seq: u32) -> Vec<u8> {
    let mut m = Vec::with_capacity(36);
    m.extend_from_slice(&36u32.to_ne_bytes());
    m.extend_from_slice(&CT_DELETE.to_ne_bytes());
    m.extend_from_slice(&(NLM_F_REQUEST | NLM_F_ACK).to_ne_bytes());
    m.extend_from_slice(&seq.to_ne_bytes());
    m.extend_from_slice(&0u32.to_ne_bytes());
    // nfgenmsg: AF_INET, version 0, res_id 0.
    m.extend_from_slice(&[2, 0, 0, 0]);
    for (ty, v) in [(CTA_MARK, mark), (CTA_MARK_MASK, u32::MAX)] {
        m.extend_from_slice(&8u16.to_ne_bytes());
        m.extend_from_slice(&ty.to_ne_bytes());
        m.extend_from_slice(&v.to_be_bytes());
    }
    m
}

/// The kernel's answer to [`ct_flush_msg`] `seq`: `Ok` for its ack
/// (`NLMSG_ERROR` with 0), `Err` for an error, `None` if `buf` holds
/// neither for `seq` (pure).
pub fn ct_flush_answer(buf: &[u8], seq: u32) -> Option<Result<(), i32>> {
    let mut at = 0;
    while buf.len() >= at + 16 {
        let h = &buf[at..];
        let len = u32::from_ne_bytes(h[0..4].try_into().ok()?) as usize;
        let ty = u16::from_ne_bytes(h[4..6].try_into().ok()?);
        let s = u32::from_ne_bytes(h[8..12].try_into().ok()?);
        if len < 16 || len > buf.len() - at {
            return None;
        }
        // NLMSG_ERROR: an i32 error after the header (0 is the ack).
        if ty == 2 && s == seq && len >= 20 {
            let e = i32::from_ne_bytes(h[16..20].try_into().ok()?);
            return Some(if e == 0 { Ok(()) } else { Err(e.saturating_neg()) });
        }
        at += len.next_multiple_of(4);
    }
    None
}

/// Delete every conntrack entry carrying `mark` ([`super::vmnet::ct_mark`])
/// through ctnetlink, and wait for the kernel's ack. No `conntrack` tool:
/// one netlink message, like [`NetEvents`]' sockets.
#[cfg(target_os = "linux")]
pub fn ct_flush_mark(mark: u32) -> Result<(), String> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let msg = ct_flush_msg(mark, seq);
    let fail = |what: &str| format!("conntrack flush of mark {mark:#010x}: {what}: {}", std::io::Error::last_os_error());
    // SAFETY: a fresh socket we own; sendto/recv with buffers and a
    // zeroed sockaddr_nl we own, each alive for the call.
    unsafe {
        let fd = libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, libc::NETLINK_NETFILTER);
        if fd < 0 {
            return Err(fail("socket"));
        }
        let fd = OwnedFd::from_raw_fd(fd);
        let tv = libc::timeval { tv_sec: 5, tv_usec: 0 };
        let r = libc::setsockopt(
            fd.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_RCVTIMEO,
            (&tv as *const libc::timeval).cast(),
            std::mem::size_of::<libc::timeval>() as libc::socklen_t,
        );
        if r != 0 {
            return Err(fail("a receive timeout"));
        }
        let mut sa: libc::sockaddr_nl = std::mem::zeroed();
        sa.nl_family = libc::AF_NETLINK as libc::sa_family_t;
        let sent = libc::sendto(
            fd.as_raw_fd(),
            msg.as_ptr().cast(),
            msg.len(),
            0,
            (&sa as *const libc::sockaddr_nl).cast(),
            std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t,
        );
        if sent != msg.len() as isize {
            return Err(fail("send"));
        }
        let mut buf = [0u8; 8192];
        loop {
            let n = libc::recv(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0);
            if n < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(fail("no answer"));
            }
            if n == 0 {
                return Err(format!("conntrack flush of mark {mark:#010x}: the socket closed"));
            }
            match ct_flush_answer(&buf[..n as usize], seq) {
                Some(Ok(())) => return Ok(()),
                Some(Err(e)) => return Err(format!("conntrack flush of mark {mark:#010x}: {}", std::io::Error::from_raw_os_error(e))),
                None => {}
            }
        }
    }
}

/// Can this kernel flush conntrack by mark? A flush of a mark no flow has
/// ([`super::vmnet::PROBE_MARK`]). Without it no release of a VM with a
/// network could finish, so Ready doesn't offer `public`. A yes is kept:
/// the walk of the whole table isn't needed again.
pub fn ct_flush_ready() -> Result<(), String> {
    static YES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if YES.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(());
    }
    ct_flush_mark(super::vmnet::PROBE_MARK).inspect(|()| YES.store(true, std::sync::atomic::Ordering::Relaxed))
}

#[cfg(not(target_os = "linux"))]
pub fn ct_flush_mark(_mark: u32) -> Result<(), String> {
    Err("conntrack: Linux only".into())
}

/// How long a read waits for an nft that can't run at all (its package is
/// being replaced): that says nothing about the tables.
pub(crate) const NFT_AWAY: Duration = Duration::from_secs(2);

/// `nft -j <args>`, a read. An nft that can't start is tried again for
/// [`NFT_AWAY`]; one that runs and fails isn't.
fn nft_read(args: &[&str]) -> Result<String, String> {
    let args: Vec<String> = std::iter::once("-j").chain(args.iter().copied()).map(String::from).collect();
    again_while_away(NFT_AWAY, &|| run("nft", &args, None))
}

fn again_while_away(max: Duration, read: &dyn Fn() -> Result<String, String>) -> Result<String, String> {
    let end = std::time::Instant::now() + max;
    loop {
        match read() {
            Err(e) if e.starts_with(CANT_RUN) && std::time::Instant::now() < end => std::thread::sleep(Duration::from_millis(100)),
            r => return r,
        }
    }
}

/// The tables loaded now.
pub fn tables_now() -> Result<Tables, String> {
    Tables::parse(&nft_read(&["list", "tables"])?)
}

/// Can this kernel load a VM table's arp half? Without it no VM could
/// start with a network, so Ready doesn't offer `public`. A yes is kept:
/// a load wakes the watch.
pub fn arp_ready() -> Result<(), String> {
    static YES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if YES.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(());
    }
    nft_load(&arp_probe()).inspect(|()| YES.store(true, std::sync::atomic::Ordering::Relaxed))
}

/// `nft -j list table inet <t>`; for a VM's table its arp half too, as one
/// list.
pub fn table_json(t: &str) -> Result<String, String> {
    let list = |family: &str| nft_read(&["list", "table", family, t]);
    let inet = list("inet")?;
    if is_vm_table(t) {
        join_listings(&inet, &list("arp")?)
    } else {
        Ok(inet)
    }
}

/// Two `nft -j` listings as one: `a`, then `b`'s items (not its word about
/// nft itself, which `a` has). Pure.
pub fn join_listings(a: &str, b: &str) -> Result<String, String> {
    let parse = |j: &str| serde_json::from_str::<Value>(j).map_err(|e| format!("nft -j: {e}"));
    let (mut a, mut b) = (parse(a)?, parse(b)?);
    let more = b["nftables"].as_array_mut().ok_or("nft -j: no nftables array")?;
    more.retain(|i| i.get("metainfo").is_none());
    a["nftables"].as_array_mut().ok_or("nft -j: no nftables array")?.append(more);
    Ok(a.to_string())
}

/// The forward drops K2 doesn't own: nft's, and a legacy iptables
/// `filter` table if one is loaded (its policy isn't read here).
pub fn foreign_forward_now() -> Result<Vec<String>, String> {
    let mut d = foreign_forward_drops(&nft_read(&["list", "chains"])?)?;
    if there(Path::new("/proc/net/ip_tables_names"))?.is_some_and(|t| t.lines().any(|l| l.trim() == "filter")) {
        d.push("a legacy iptables filter table is loaded (its FORWARD policy isn't read here)".into());
    }
    Ok(d)
}

/// What the file `p` holds; `None` if it isn't there.
fn there(p: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(p) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

fn write_sysctl(p: &Path, v: &str) -> Result<(), String> {
    std::fs::write(p, v).map_err(|e| format!("{}: {e}", p.display()))
}

fn read_sysctl(p: &Path) -> Result<String, String> {
    std::fs::read_to_string(p)
        .map(|s| s.trim().to_string())
        .map_err(|e| format!("{}: {e}", p.display()))
}

/// The interfaces now. One that can't be listed is an error, never an
/// interface that isn't there: a table goes only once its VM's tap is
/// gone, and the watch closes every tap it sees.
pub fn links_now() -> Result<BTreeSet<String>, String> {
    #[cfg(test)]
    if let Some(r) = planted::links() {
        return r;
    }
    links_in(Path::new("/sys/class/net"))
}

fn links_in(dir: &Path) -> Result<BTreeSet<String>, String> {
    let bad = |e: std::io::Error| format!("the interfaces can't be read: {}: {e}", dir.display());
    let mut out = BTreeSet::new();
    for e in std::fs::read_dir(dir).map_err(bad)? {
        out.insert(e.map_err(bad)?.file_name().to_string_lossy().into_owned());
    }
    Ok(out)
}

fn vm_taps_now() -> Result<BTreeSet<String>, String> {
    Ok(links_now()?.into_iter().filter(|l| is_vm_table(l)).collect())
}

/// Every address on every interface now, with its interface. An error is
/// an error, never an empty list: the VMs' tables block these addresses,
/// and the VMs' seats are read off them.
#[cfg(target_os = "linux")]
fn if_addrs_now() -> Result<Vec<(String, IpAddr)>, String> {
    #[cfg(test)]
    if planted::addrs_fail() {
        return Err("getifaddrs: planted".into());
    }
    let mut out = Vec::new();
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills a list we free with freeifaddrs; we only
    // read each node's name, and its address as the family it says it is.
    unsafe {
        if libc::getifaddrs(&mut head) != 0 {
            return Err(format!("getifaddrs: {}", std::io::Error::last_os_error()));
        }
        let mut p = head;
        while !p.is_null() {
            let a = (*p).ifa_addr;
            if !a.is_null() {
                let ip = match i32::from((*a).sa_family) {
                    libc::AF_INET => {
                        let s = &*(a as *const libc::sockaddr_in);
                        Some(IpAddr::V4(Ipv4Addr::from(u32::from_be(s.sin_addr.s_addr))))
                    }
                    libc::AF_INET6 => {
                        let s = &*(a as *const libc::sockaddr_in6);
                        Some(IpAddr::V6(s.sin6_addr.s6_addr.into()))
                    }
                    _ => None,
                };
                if let Some(ip) = ip {
                    out.push((std::ffi::CStr::from_ptr((*p).ifa_name).to_string_lossy().into_owned(), ip));
                }
            }
            p = (*p).ifa_next;
        }
        libc::freeifaddrs(head);
    }
    Ok(out)
}

#[cfg(not(target_os = "linux"))]
fn if_addrs_now() -> Result<Vec<(String, IpAddr)>, String> {
    Err("Linux only".into())
}

/// Every address on every interface now.
pub fn host_addrs_now() -> Result<Vec<IpAddr>, String> {
    let mut out: Vec<IpAddr> = if_addrs_now()?.into_iter().map(|(_, a)| a).collect();
    out.sort();
    out.dedup();
    Ok(out)
}

/// The seat of each VM tap among `addrs`: which /30 of `range` its address
/// is the gateway of. Pure.
pub fn seats_in(range: Cidr, addrs: &[(String, IpAddr)]) -> BTreeMap<String, u32> {
    let IpAddr::V4(base) = range.addr else { return BTreeMap::new() };
    addrs
        .iter()
        .filter(|(n, a)| is_vm_table(n) && range.contains(*a))
        .filter_map(|(n, a)| {
            let IpAddr::V4(a) = a else { return None };
            let seat = (u32::from(*a) - u32::from(base)) / 4;
            (vm_addrs(range, seat).ok()?.0 == *a).then(|| (n.clone(), seat))
        })
        .collect()
}

/// Ready's facts, read now. `net`: VMs here may get a network at all (a
/// `[microvm.net]` is set); without one the flush and the arp table aren't
/// tried, so a host with no VM network never loads ctnetlink.
pub fn facts_now(net: bool) -> NetFacts {
    NetFacts {
        ct_flush: if net { ct_flush_ready() } else { Ok(()) },
        arp: if net { arp_ready() } else { Ok(()) },
        conntrack_max: read_sysctl(Path::new("/proc/sys/net/netfilter/nf_conntrack_max"))
            .and_then(|s| s.parse().map_err(|_| format!("nf_conntrack_max: {s:?}")))
            .map_err(|e| {
                if e.contains("No such file") {
                    "nf_conntrack isn't loaded".to_string()
                } else {
                    e
                }
            }),
        ipv6_forwarding: read_sysctl(Path::new("/proc/sys/net/ipv6/conf/all/forwarding")).map(|s| s != "0"),
        foreign_forward: foreign_forward_now(),
        host_note: noted_lock().get(HOST_TABLE).cloned(),
        host_table: tables_now().and_then(|t| if t.inet().contains(HOST_TABLE) { table_json(HOST_TABLE).map(Some) } else { Ok(None) }),
        links: links_now(),
        host_addrs: host_addrs_now(),
    }
}

/// At root start: load the host table for `uplink` (before any
/// forwarding), unless something else already routes here (`ip_forward`
/// on) or drops forwards (it would break, or break VMs). Lines to log.
pub fn at_root_start(uplink: &str) -> Vec<String> {
    let global = read_sysctl(Path::new("/proc/sys/net/ipv4/ip_forward"));
    if global.as_deref() != Ok("0") {
        return vec![format!(
            "VM network: ip_forward is {global:?}: something else routes on this box; {HOST_TABLE} not loaded, VMs get network none"
        )];
    }
    match foreign_forward_now() {
        Ok(d) if !d.is_empty() => return vec![format!("VM network: a forward drop {PRODUCT_NAME} doesn't own: {}; VMs get network none", d.join("; "))],
        Err(e) => return vec![format!("VM network: the forward chains: {e}; VMs get network none")],
        Ok(_) => {}
    }
    match host_table(uplink).and_then(|s| load_noted(HOST_TABLE, &s)) {
        Ok(()) => vec![format!(
            "VM network: {HOST_TABLE} loaded (forward policy drop; only k2v* <-> {uplink}). Any other forwarding added later \
             (Docker, libvirt, WireGuard) is dropped by it too"
        )],
        Err(e) => vec![format!("VM network: {HOST_TABLE}: {e}; VMs get network none")],
    }
}

/// The VMs, by tap, whose network this root brought up or found, until
/// their tap, flows and table are all gone: a release that has taken the
/// tap may find no other sign of it when the tables can't be listed.
fn networked() -> std::sync::MutexGuard<'static, BTreeSet<String>> {
    static U: OnceLock<Mutex<BTreeSet<String>>> = OnceLock::new();
    U.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

impl SystemNet {
    /// The tables here, waiting up to `max` for an nft that can't run. A
    /// host with neither a valid `[microvm.net]` nor nft has none.
    fn tables_here(&self, max: Duration) -> Result<Tables, String> {
        if self.plan.is_none() && find_prog("nft").is_none() {
            return Ok(Tables::default());
        }
        Tables::parse(&again_while_away(max, &|| run("nft", &strs(&["-j", "list", "tables"]), None))?)
    }

    fn uplink_file(&self) -> PathBuf {
        self.state_dir.join(UPLINK_FILE)
    }

    fn plan(&self) -> Result<&NetPlan, String> {
        self.plan.as_ref().ok_or_else(|| "no valid [microvm.net]".to_string())
    }

    /// The uplink's forwarding on: noted first, so a restart can turn it
    /// off. Only after the host table is there as root loaded it for this
    /// uplink (loaded again if it isn't).
    fn uplink_on(&self, uplink: &str) -> Result<(), String> {
        let script = host_table(uplink)?;
        let holds = tables_now()?.inet().contains(HOST_TABLE) && {
            let n = noted_lock();
            n.get(HOST_TABLE)
                .is_some_and(|n| n.script == script && table_json(HOST_TABLE).and_then(|j| Listing::parse(&j)).is_ok_and(|l| l == n.listing))
        };
        if !holds {
            load_noted(HOST_TABLE, &script)?;
        }
        std::fs::write(self.uplink_file(), uplink).map_err(|e| format!("{}: {e}", self.uplink_file().display()))?;
        write_sysctl(&forwarding_path(uplink), "1")
    }

    /// The uplink's forwarding off (the noted one and the config's), once
    /// no VM tap is left.
    fn uplink_off_if_idle(&self) -> Result<(), String> {
        if !vm_taps_now()?.is_empty() {
            return Ok(());
        }
        let ups = uplinks(&self.state_dir, self.plan.as_ref().map(|p| p.uplink.as_str()))?;
        let mut errs = Vec::new();
        for u in &ups {
            if let Err(e) = forwarding_off(u) {
                errs.push(e);
            }
        }
        if errs.is_empty() {
            let _ = std::fs::remove_file(self.uplink_file());
            Ok(())
        } else {
            Err(errs.join("; "))
        }
    }

    fn up_steps(&self, key: &str, index: u32, uids: VmUids) -> Result<(), String> {
        let p = self.plan()?;
        let n = p.vm(key, index, blockable_addrs(p)?);
        let names = n.names()?;
        let script = vm_table(&n)?;
        if links_now()?.contains(&names.tap) {
            return Err(format!("{} already exists", names.tap));
        }
        networked().insert(names.tap.clone());
        for step in up_plan(&names, script, (self.link)(&names.tap, uids)) {
            match step {
                UpStep::Table(s) => load_noted(&names.table, &s)?,
                UpStep::Ip(a) => ip(&a)?,
                UpStep::Sysctl(path, v) => write_sysctl(&path, v)?,
                UpStep::Uplink => self.uplink_on(&p.uplink)?,
            }
        }
        Ok(())
    }
}

/// One step of a VM's network coming up ([`up_plan`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpStep {
    /// The VM's table (one atomic `nft -f -`).
    Table(String),
    /// An `ip` argv.
    Ip(Vec<String>),
    /// A `/proc/sys` setting.
    Sysctl(PathBuf, &'static str),
    /// The uplink's forwarding on, the host table vouched for first.
    Uplink,
}

/// The order a VM's network comes up in (pure). Its table first, before
/// its tap exists: the watch's [`guard`] runs without
/// the VM lock and counts any VM tap whose table isn't there as a lost
/// table, closing every VM's network; a tap made before its table would
/// give it that moment on every start. The rules name the tap by string
/// (`iifname`/`oifname`), so they load before it exists. Then the tap,
/// its sysctls, its address, link up, the uplink's forwarding and last
/// the tap's.
pub fn up_plan(names: &VmNetNames, script: String, link: Vec<Vec<String>>) -> Vec<UpStep> {
    let tap = &names.tap;
    let mut v = vec![UpStep::Table(script)];
    v.extend(link.into_iter().map(UpStep::Ip));
    v.extend(tap_sysctls(tap).into_iter().map(|(p, s)| UpStep::Sysctl(p, s)));
    v.push(UpStep::Ip(addr_argv(tap, names.gateway)));
    v.push(UpStep::Ip(link_argv(tap, true)));
    v.push(UpStep::Uplink);
    v.push(UpStep::Sysctl(forwarding_path(tap), "1"));
    v
}

impl VmNetHost for SystemNet {
    fn up(&self, key: &str, index: u32, uids: VmUids) -> Result<(), String> {
        self.up_steps(key, index, uids).inspect_err(|_| {
            if let Err(d) = self.down(key) {
                crate::nlog!("admin executor: VM {key}: undo its network: {d}");
            }
        })
    }

    fn down(&self, key: &str) -> Result<(), String> {
        let tap = tap_name(key);
        let mut errs = Vec::new();
        // It has a network here if its tap is, or half of its table, or
        // this root brought it up and hasn't taken all of it. Tables that
        // can't be listed don't hold up any other VM: a table one left from
        // before this root's start matches no traffic, and the sweep at its
        // next start takes it. Nor is nft waited for: the VM lock is held.
        let mut there = links_now()?.contains(&tap);
        let known = there || networked().contains(&tap);
        let tables = self.tables_here(if known { NFT_AWAY } else { Duration::ZERO });
        if there {
            networked().insert(tap.clone());
            let _ = write_sysctl(&forwarding_path(&tap), "0");
            if let Err(e) = ip(&del_argv(&tap)) {
                // The tap stays, so its table stays too (and its link down).
                let _ = ip(&link_argv(&tap, false));
                errs.push(e);
            }
            there = links_now().map(|l| l.contains(&tap)).unwrap_or_else(|e| {
                errs.push(e);
                true
            });
        }
        let halves = tables.as_ref().map_or(&[][..], |t| t.families(&tap));
        let had = networked().contains(&tap) || !halves.is_empty();
        if had && !there {
            // Its flows, then its table: a flow it left would reach the next
            // VM on its /30. A failed flush keeps the table (its to_vm still
            // wants the mark) and so the lease, and the next try flushes
            // again.
            let gone = flush_flows(&tap).and_then(|()| match &tables {
                Err(e) => Err(e.clone()),
                Ok(_) if halves.is_empty() => Ok(()),
                Ok(_) => nft_load(&drop_vm_table(&tap, halves)),
            });
            match gone {
                Ok(()) => {
                    networked().remove(&tap);
                    forget_noted(&tap);
                }
                Err(e) => errs.push(e),
            }
        }
        if let Err(e) = self.uplink_off_if_idle() {
            errs.push(e);
        }
        if let Some(line) = self.retire_host_if_idle() {
            crate::nlog!("admin executor: {line}");
        }
        if errs.is_empty() {
            Ok(())
        } else {
            Err(errs.join("; "))
        }
    }

    fn sweep(&self, live: &[String]) -> Vec<String> {
        let taps = match vm_taps_now() {
            Ok(t) => t,
            Err(e) => return vec![format!("VM network: {e}; nothing swept")],
        };
        let tables = self.tables_here(NFT_AWAY);
        let plan = sweep_plan(&taps, tables.as_ref().ok().map(Tables::vm).as_ref(), live);
        let mut out = Vec::new();
        for tap in &plan.taps {
            let _ = write_sysctl(&forwarding_path(tap), "0");
            match ip(&del_argv(tap)) {
                Ok(()) => out.push(format!("VM network: tap {tap} had no live VM; removed")),
                Err(e) => {
                    let down = ip(&link_argv(tap, false)).err().map_or("down until the next sweep".to_string(), |d| format!("and still up: {d}"));
                    out.push(format!("VM network: tap {tap}: {e}; {down}"));
                }
            }
        }
        if let Err(e) = &tables {
            out.push(format!("VM network: {e}"));
        }
        let links = match links_now() {
            Ok(l) => l,
            Err(e) => {
                out.push(format!("VM network: {e}; every table stays"));
                return out;
            }
        };
        let (drop, keep) = tables_to_drop(&plan.tables, &links);
        for table in &keep {
            out.push(format!("VM network: table {table} stays: its tap is still there"));
        }
        // The flows of every VM whose tap is gone, whether its table was
        // left or not; then its table, once they are.
        let mut left = BTreeSet::new();
        for t in to_flush(&plan.taps, &drop, &links, live) {
            if let Err(e) = flush_flows(&t) {
                out.push(format!("VM network: the flows of {t}: {e}"));
                left.insert(t);
            }
        }
        for table in drop.iter().filter(|t| !left.contains(*t)) {
            let halves = tables.as_ref().map_or(&[][..], |t| t.families(table));
            match nft_load(&drop_vm_table(table, halves)) {
                Ok(()) => {
                    forget_noted(table);
                    out.push(format!("VM network: table {table} had no live VM; removed"))
                }
                Err(e) => out.push(format!("VM network: table {table}: {e}")),
            }
        }
        // The uplink's forwarding off first, then (with no valid config and
        // no VM tap) the host table: never a moment with forwarding on and
        // its policy drop gone.
        if let Err(e) = self.uplink_off_if_idle() {
            out.push(format!("VM network: the uplink's forwarding: {e}"));
        }
        out.extend(self.retire_host_if_idle());
        out
    }

    fn seats(&self) -> Result<BTreeMap<String, u32>, String> {
        self.plan.as_ref().map_or(Ok(BTreeMap::new()), |p| Ok(seats_in(p.vm_range, &if_addrs_now()?)))
    }
}

/// The tables a sweep may remove, and those it keeps because their tap
/// is still there (its deletion failed): a tap's table stays as long as
/// the tap does, as in [`VmNetHost::down`], so the tap is never left
/// without its `to_host` drop. Pure.
pub fn tables_to_drop(tables: &[String], links_after: &BTreeSet<String>) -> (Vec<String>, Vec<String>) {
    tables.iter().cloned().partition(|t| !links_after.contains(t))
}

/// Whose flows a sweep flushes: each VM whose tap it took (`taps`) or whose
/// table it may remove (`drop`), unless the tap is still there or a live VM
/// has the same conntrack mark, whose flows those would be. Pure.
pub fn to_flush(taps: &[String], drop: &[String], links_after: &BTreeSet<String>, live: &[String]) -> BTreeSet<String> {
    let marks: BTreeSet<Option<u32>> = live.iter().map(|k| super::vmnet::ct_mark(&tap_name(k))).collect();
    taps.iter()
        .chain(drop)
        .filter(|t| !links_after.contains(*t) && !marks.contains(&super::vmnet::ct_mark(t)))
        .cloned()
        .collect()
}

/// May the host table go: no valid `[microvm.net]`, no VM
/// tap left, no uplink still forwarding, and it is loaded. Pure.
pub fn retire_host(have_plan: bool, taps_left: bool, uplink_forwarding: bool, host_loaded: bool) -> bool {
    !have_plan && !taps_left && !uplink_forwarding && host_loaded
}

impl SystemNet {
    /// With no valid `[microvm.net]`, the host table goes once nothing of
    /// the VMs' network is left ([`retire_host`]): at a release as well as
    /// at root start. A line to log if it went or couldn't.
    fn retire_host_if_idle(&self) -> Option<String> {
        let ups = match uplinks(&self.state_dir, self.plan.as_ref().map(|p| p.uplink.as_str())) {
            Ok(u) => u,
            Err(e) => return Some(format!("VM network: {e}; {HOST_TABLE} stays")),
        };
        // Listed only if it may go, and not waited for: the next release or
        // root's next start looks again.
        let taps_left = match vm_taps_now() {
            Ok(t) => !t.is_empty(),
            Err(e) => return Some(format!("VM network: {e}; {HOST_TABLE} stays")),
        };
        let may = retire_host(self.plan.is_some(), taps_left, ups.iter().any(|u| may_forward(u)), true);
        if !may || !self.tables_here(Duration::ZERO).is_ok_and(|t| t.inet().contains(HOST_TABLE)) {
            return None;
        }
        let s = format!("add table inet {HOST_TABLE}\ndelete table inet {HOST_TABLE}\n");
        Some(match nft_load(&s) {
            Ok(()) => {
                forget_noted(HOST_TABLE);
                format!("VM network: no valid [microvm.net] and no VM tap: {HOST_TABLE} removed (forwarding here is the host's own again)")
            }
            Err(e) => format!("VM network: {HOST_TABLE}: {e}"),
        })
    }
}

/// Flush the conntrack entries of the VM whose tap is `tap` (its mark).
fn flush_flows(tap: &str) -> Result<(), String> {
    #[cfg(test)]
    if let Some(r) = planted::flush(tap) {
        return r;
    }
    let mark = super::vmnet::ct_mark(tap).ok_or_else(|| format!("{tap}: not a VM tap"))?;
    ct_flush_mark(mark)
}

/// What a sweep removes.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SweepPlan {
    pub taps: Vec<String>,
    pub tables: Vec<String>,
}

/// What a sweep removes (pure): every VM tap and VM table
/// whose key isn't in `live`. The host table goes on its own rule
/// ([`retire_host`]). `tables`: `None` if they can't be read (then no
/// table is touched).
pub fn sweep_plan(taps: &BTreeSet<String>, tables: Option<&BTreeSet<String>>, live: &[String]) -> SweepPlan {
    let keep: BTreeSet<String> = live.iter().map(|k| tap_name(k)).collect();
    SweepPlan {
        taps: taps.difference(&keep).cloned().collect(),
        tables: tables.into_iter().flatten().filter(|t| is_vm_table(t) && !keep.contains(*t)).cloned().collect(),
    }
}

/// Root start with no `[microvm]` at all: the sweep, with
/// `live` from the lease file, if anything of the VMs' network is here;
/// quiet on a box that has none of it (no nft, no VM tap, no table of
/// ours). Lines to log.
pub fn retire(state_dir: &Path, live: &[String]) -> Vec<String> {
    let net = SystemNet {
        plan: None,
        state_dir: state_dir.to_path_buf(),
        link: tap_argvs,
    };
    let ours = net.tables_here(NFT_AWAY).is_ok_and(|t| t.inet().contains(HOST_TABLE) || !t.vm().is_empty());
    if vm_taps_now().is_ok_and(|t| t.is_empty()) && !ours {
        return vec![];
    }
    net.sweep(live)
}

/// The addresses the VM tables were last rendered with.
fn rendered() -> &'static Mutex<Option<Vec<IpAddr>>> {
    static R: OnceLock<Mutex<Option<Vec<IpAddr>>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

/// Is interface `name` administratively up?
fn link_up(name: &str) -> Result<bool, String> {
    let flags = there(&Path::new("/sys/class/net").join(name).join("flags"))?;
    Ok(flags.and_then(|f| u32::from_str_radix(f.trim().trim_start_matches("0x"), 16).ok()).is_some_and(|f| f & 1 != 0))
}

/// Is `name` open: up, or may it be, or may it forward? For what must be
/// closed.
fn may_be_open(name: &str) -> bool {
    link_up(name).unwrap_or(true) || may_forward(name)
}

fn forwarding_on(name: &str) -> bool {
    read_sysctl(&forwarding_path(name)).is_ok_and(|v| v == "1")
}

/// May `name` forward? Yes too if its setting is there and can't be read:
/// for what must be closed. [`forwarding_on`] is for what must be open.
fn may_forward(name: &str) -> bool {
    there(&forwarding_path(name)).map_or(true, |v| v.is_some_and(|v| v.trim() != "0"))
}

/// `name`'s forwarding off; nothing to do if it isn't there.
fn forwarding_off(name: &str) -> Result<(), String> {
    match std::fs::write(forwarding_path(name), "0") {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", forwarding_path(name).display())),
        _ => Ok(()),
    }
}

/// The uplinks root may have turned forwarding on for: the noted one and
/// the config's. An error if there is a note and it can't be read: that
/// uplink may forward.
fn uplinks(state_dir: &Path, plan_uplink: Option<&str>) -> Result<BTreeSet<String>, String> {
    let mut ups = BTreeSet::new();
    if let Some(u) = there(&state_dir.join(UPLINK_FILE))? {
        ups.insert(u.trim().to_string());
    }
    if let Some(u) = plan_uplink {
        ups.insert(u.to_string());
    }
    ups.retain(|u| valid_ifname(u) && !u.starts_with("k2v"));
    Ok(ups)
}

/// Fail closed: forwarding off on the uplink and every VM tap, and every VM
/// tap's link down, so a guest reaches nothing, not even the host by its
/// gateway, while its table can't be vouched for. Lines to log, only if
/// something was open. While the interfaces can't be read, the taps are
/// those root knows of: the uplink closes in any case.
pub fn close_all(state_dir: &Path, plan_uplink: Option<&str>, why: &str) -> Vec<String> {
    let taps = vm_taps_now().unwrap_or_else(|_| networked().iter().cloned().chain(noted_lock().keys().filter(|t| is_vm_table(t)).cloned()).collect());
    let mut errs = Vec::new();
    let ups = uplinks(state_dir, plan_uplink).unwrap_or_else(|e| {
        errs.push(e);
        plan_uplink.map(String::from).into_iter().collect()
    });
    let was_open = taps.iter().any(|t| may_be_open(t)) || ups.iter().any(|u| may_forward(u));
    for u in &ups {
        if let Err(e) = forwarding_off(u) {
            errs.push(e);
        }
    }
    for t in &taps {
        let _ = write_sysctl(&forwarding_path(t), "0");
        if let Err(e) = ip(&link_argv(t, false)) {
            errs.push(e);
        }
    }
    let mut out = Vec::new();
    if was_open {
        let ups = if ups.is_empty() {
            "no uplink".to_string()
        } else {
            ups.into_iter().collect::<Vec<_>>().join(", ")
        };
        out.push(format!(
            "VM network: CLOSED ({why}): forwarding off on {ups} and {} VM tap(s) down until a good reload",
            taps.len()
        ));
    }
    if !errs.is_empty() {
        out.push(format!("VM network: closing: {}", errs.join("; ")));
    }
    out
}

/// The watch's first look, before the VM lock (so a long start can't
/// blind it): is every VM tap there covered by its table and the host
/// table, each holding what root loads ([`bad_tables`])? If that can't be
/// checked or isn't so, close everything.
pub fn guard(net: &SystemNet) -> Vec<String> {
    let close = |why: &str| close_all(&net.state_dir, net.plan.as_ref().map(|p| p.uplink.as_str()), why);
    let taps = match vm_taps_now() {
        Ok(t) if t.is_empty() => return vec![],
        Ok(t) => t,
        Err(e) => return close(&e),
    };
    // Under the notes' lock: never a table half way through root's load.
    let why = {
        let n = noted_lock();
        match (&net.plan, tables_now()) {
            (None, _) => Some("no valid [microvm.net]".to_string()),
            (_, Err(e)) => Some(format!("the tables can't be read: {e}")),
            (Some(p), Ok(t)) => {
                let bad = bad_tables(p, &taps, &t.inet(), &table_json, &n);
                // Taps that can't be listed again haven't gone.
                let bad = match vm_taps_now() {
                    Ok(after) => still_bad(bad, &after),
                    Err(_) => bad,
                };
                (!bad.is_empty()).then(|| bad_why(&bad))
            }
        }
    };
    match why {
        Some(w) => close(&w),
        None => vec![],
    }
}

/// What [`guard`] found bad, less the VM taps gone by a look taken after
/// the tables were read (pure). A VM's network goes down tap first, then
/// table ([`VmNetHost::down`], the sweep), and comes up table first
/// ([`up_plan`]); the guard holds no lock, so a tap it listed may have
/// gone with its table between its two reads. A tap that isn't there
/// carries nothing, so its table doesn't matter; a tap there at both
/// looks had its table, so a missing one is lost. The host table always
/// counts.
pub fn still_bad(bad: Vec<(String, String)>, taps_after: &BTreeSet<String>) -> Vec<(String, String)> {
    bad.into_iter().filter(|(t, _)| t == HOST_TABLE || taps_after.contains(t)).collect()
}

/// A live VM's network as the watch finds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TapState {
    pub tap: String,
    pub table: bool,
    pub up: bool,
    pub forwarding: bool,
}

/// What the watch must do. Pure.
#[derive(Debug, PartialEq, Eq)]
pub enum Fix {
    Nothing,
    /// A table is gone: close everything, reload, then reopen.
    CloseAndReload {
        missing: Vec<String>,
    },
    /// Closed (a root start, an earlier failure): reload, then reopen.
    Reopen,
    /// The host's addresses changed: re-render the VM tables.
    Rerender,
}

pub fn fix_for(vms: &[TapState], host_table: bool, uplink_forwarding: bool, addrs_changed: bool) -> Fix {
    if vms.is_empty() {
        return Fix::Nothing;
    }
    let mut missing: Vec<String> = vms.iter().filter(|v| !v.table).map(|v| v.tap.clone()).collect();
    if !host_table {
        missing.push(HOST_TABLE.to_string());
    }
    missing.sort();
    if !missing.is_empty() {
        Fix::CloseAndReload { missing }
    } else if !uplink_forwarding || vms.iter().any(|v| !v.up || !v.forwarding) {
        Fix::Reopen
    } else if addrs_changed {
        Fix::Rerender
    } else {
        Fix::Nothing
    }
}

/// The host's addresses the VM tables block: all but the VM range's (the
/// taps' gateways, blocked as the range already), so a VM's start or stop
/// doesn't re-render (and reset the limits of) every other VM's table.
fn blockable_addrs(p: &NetPlan) -> Result<Vec<IpAddr>, String> {
    Ok(host_addrs_now()?.into_iter().filter(|a| !p.vm_range.contains(*a)).collect())
}

/// The watch's tick under the VM lock: `live` is the key and seat of every
/// live VM whose tap has an address. Lines to log.
pub fn refresh(net: &SystemNet, live: &[(String, u32)]) -> Vec<String> {
    let Some(p) = &net.plan else {
        return close_all(&net.state_dir, None, "no valid [microvm.net]");
    };
    let mut out = Vec::new();
    let links = match links_now() {
        Ok(l) => l,
        Err(e) => return close_all(&net.state_dir, Some(&p.uplink), &e),
    };
    let vms: Vec<(String, u32, String)> = live
        .iter()
        .map(|(k, i)| (k.clone(), *i, tap_name(k)))
        .filter(|(_, _, t)| links.contains(t))
        .collect();
    // A VM tap with no live lease routes nothing until the sweep takes it.
    for t in links.iter().filter(|l| is_vm_table(l) && !vms.iter().any(|v| &v.2 == *l)) {
        if may_be_open(t) {
            let _ = write_sysctl(&forwarding_path(t), "0");
            let _ = ip(&link_argv(t, false));
            out.push(format!("VM network: tap {t} has no live VM; down until the sweep"));
        }
    }
    if vms.is_empty() {
        let ups = match uplinks(&net.state_dir, Some(&p.uplink)) {
            Ok(u) => u,
            Err(e) => {
                out.extend(close_all(&net.state_dir, Some(&p.uplink), &e));
                return out;
            }
        };
        for u in &ups {
            if may_forward(u) {
                match forwarding_off(u) {
                    Ok(()) => out.push(format!("VM network: no live VM tap; forwarding off on {u}")),
                    Err(e) => out.push(format!("VM network: {e}")),
                }
            }
        }
        // The config names another uplink than root loaded the host table
        // for: loaded for this one, while nothing forwards. Ready doesn't
        // offer public before, so no VM's start would do it.
        let other = |s: &String| noted_lock().get(HOST_TABLE).is_some_and(|n| n.script != *s);
        if let Some(s) = host_table(&p.uplink).ok().filter(other).filter(|_| !ups.iter().any(|u| may_forward(u))) {
            out.push(match load_noted(HOST_TABLE, &s) {
                Ok(()) => format!("VM network: the uplink is {} now; {HOST_TABLE} loaded for it", p.uplink),
                Err(e) => format!("VM network: reload {HOST_TABLE}: {e}"),
            });
        }
        return out;
    }
    let tables = match tables_now() {
        Ok(t) => t.inet(),
        Err(e) => {
            out.extend(close_all(&net.state_dir, Some(&p.uplink), &format!("the tables can't be read: {e}")));
            return out;
        }
    };
    let addrs = match blockable_addrs(p) {
        Ok(a) => a,
        Err(e) => {
            out.extend(close_all(&net.state_dir, Some(&p.uplink), &format!("this host's addresses can't be read: {e}")));
            return out;
        }
    };
    let (bad, another_nft) = {
        let n = noted_lock();
        let of: Vec<&str> = std::iter::once(HOST_TABLE).chain(vms.iter().map(|v| v.2.as_str())).collect();
        let nft = table_json(HOST_TABLE).and_then(|j| Listing::parse(&j)).map(|l| l.nft);
        (bad_tables(p, vms.iter().map(|v| &v.2), &tables, &table_json, &n), nft.is_ok_and(|v| noted_by_another(&n, &of, &v)))
    };
    let changed = another_nft || rendered().lock().unwrap_or_else(|e| e.into_inner()).as_ref() != Some(&addrs);
    let holds = |t: &str| !bad.iter().any(|(b, _)| b == t);
    let states: Vec<TapState> = vms
        .iter()
        .map(|(_, _, t)| TapState {
            tap: t.clone(),
            table: holds(t),
            up: link_up(t).unwrap_or(false),
            forwarding: forwarding_on(t),
        })
        .collect();
    let load_all = |out: &mut Vec<String>| {
        let mut ok = true;
        for (k, i, _) in &vms {
            if let Err(e) = vm_table(&p.vm(k, *i, addrs.clone())).and_then(|s| load_noted(&tap_name(k), &s)) {
                out.push(format!("VM network: VM {k}: reload its table: {e}"));
                ok = false;
            }
        }
        ok
    };
    let reopen = |out: &mut Vec<String>| {
        if let Err(e) = host_table(&p.uplink).and_then(|s| load_noted(HOST_TABLE, &s)) {
            out.push(format!("VM network: reload {HOST_TABLE}: {e}"));
            out.extend(close_all(&net.state_dir, Some(&p.uplink), "a reload failed"));
            return;
        }
        if !load_all(out) {
            out.extend(close_all(&net.state_dir, Some(&p.uplink), "a reload failed"));
            return;
        }
        *rendered().lock().unwrap_or_else(|e| e.into_inner()) = Some(addrs.clone());
        // Only now: links up, the uplink's forwarding, each tap's.
        let on = vms
            .iter()
            .try_for_each(|(_, _, t)| ip(&link_argv(t, true)))
            .and_then(|()| net.uplink_on(&p.uplink))
            .and_then(|()| vms.iter().try_for_each(|(_, _, t)| write_sysctl(&forwarding_path(t), "1")));
        match on {
            Ok(()) => out.push(format!("VM network: tables loaded; {} VM tap(s) up, forwarding on via {}", vms.len(), p.uplink)),
            Err(e) => {
                out.push(format!("VM network: reopening: {e}"));
                out.extend(close_all(&net.state_dir, Some(&p.uplink), "reopening failed"));
            }
        }
    };
    match fix_for(&states, holds(HOST_TABLE), forwarding_on(&p.uplink), changed) {
        Fix::Nothing => {}
        Fix::Rerender => {
            let host = host_table(&p.uplink).and_then(|s| load_noted(HOST_TABLE, &s)).map_err(|e| out.push(format!("VM network: reload {HOST_TABLE}: {e}")));
            if host.is_ok() && load_all(&mut out) {
                *rendered().lock().unwrap_or_else(|e| e.into_inner()) = Some(addrs.clone());
                let why = if another_nft { "nft changed" } else { "the host's addresses changed" };
                out.push(format!("VM network: {why}; {} VM table(s) re-rendered", vms.len()));
            } else {
                // Tables with the old addresses let a guest reach the new ones.
                out.extend(close_all(&net.state_dir, Some(&p.uplink), "a reload failed"));
            }
        }
        Fix::CloseAndReload { missing } => {
            let why = bad_why(&bad.iter().filter(|(t, _)| missing.contains(t)).cloned().collect::<Vec<_>>());
            out.extend(close_all(&net.state_dir, Some(&p.uplink), &why));
            reopen(&mut out);
        }
        Fix::Reopen => reopen(&mut out),
    }
    out
}

/// Wakes the watch on nftables table changes and address changes
/// (netlink multicast). Best effort: without it the watch still looks
/// every [`WATCH_SECS`].
pub struct NetEvents {
    #[cfg(target_os = "linux")]
    fds: Vec<std::os::fd::OwnedFd>,
}

#[cfg(target_os = "linux")]
fn netlink(proto: i32, groups: u32) -> Option<std::os::fd::OwnedFd> {
    use std::os::fd::FromRawFd;
    // SAFETY: a fresh socket we own; bind with a zeroed sockaddr_nl we fill.
    unsafe {
        let fd = libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK, proto);
        if fd < 0 {
            return None;
        }
        let fd = std::os::fd::OwnedFd::from_raw_fd(fd);
        let mut sa: libc::sockaddr_nl = std::mem::zeroed();
        sa.nl_family = libc::AF_NETLINK as libc::sa_family_t;
        sa.nl_groups = groups;
        let r = libc::bind(
            std::os::fd::AsRawFd::as_raw_fd(&fd),
            &sa as *const libc::sockaddr_nl as *const libc::sockaddr,
            std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t,
        );
        (r == 0).then_some(fd)
    }
}

impl NetEvents {
    #[cfg(target_os = "linux")]
    pub fn open() -> Self {
        // NFNLGRP_NFTABLES is group 7 of NETLINK_NETFILTER.
        const NFNLGRP_NFTABLES: u32 = 7;
        let route = (libc::RTMGRP_IPV4_IFADDR | libc::RTMGRP_IPV6_IFADDR | libc::RTMGRP_LINK) as u32;
        let fds = [
            netlink(libc::NETLINK_ROUTE, route),
            netlink(libc::NETLINK_NETFILTER, 1 << (NFNLGRP_NFTABLES - 1)),
        ]
        .into_iter()
        .flatten()
        .collect();
        NetEvents { fds }
    }

    #[cfg(not(target_os = "linux"))]
    pub fn open() -> Self {
        NetEvents {}
    }

    /// Wait for an event or `max`, then read every pending message (a
    /// change of any kind means look again).
    #[cfg(target_os = "linux")]
    pub fn wait(&self, max: Duration) {
        use std::os::fd::AsRawFd;
        if self.fds.is_empty() {
            std::thread::sleep(max);
            return;
        }
        let mut p: Vec<libc::pollfd> = self
            .fds
            .iter()
            .map(|f| libc::pollfd {
                fd: f.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            })
            .collect();
        // SAFETY: poll on fds we own, then non-blocking reads into a buffer we own.
        unsafe {
            libc::poll(p.as_mut_ptr(), p.len() as libc::nfds_t, max.as_millis().min(i32::MAX as u128) as i32);
            let mut buf = [0u8; 16384];
            for f in &self.fds {
                while libc::recv(f.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0) > 0 {}
            }
        }
        // Let a burst of changes settle into one look.
        std::thread::sleep(Duration::from_millis(50));
    }

    #[cfg(not(target_os = "linux"))]
    pub fn wait(&self, max: Duration) {
        std::thread::sleep(max);
    }
}

/// Tests' stand-in: records what root would do.
#[cfg(test)]
pub mod testing {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    pub struct RecordedNet {
        pub log: RefCell<Vec<String>>,
        pub fail_up: RefCell<bool>,
        pub fail_down: RefCell<bool>,
        pub fail_seats: RefCell<bool>,
        /// The taps that are up and their seats.
        pub seats: RefCell<BTreeMap<String, u32>>,
    }

    impl VmNetHost for RecordedNet {
        fn up(&self, key: &str, index: u32, uids: VmUids) -> Result<(), String> {
            self.log.borrow_mut().push(format!("up {} {index} {}:{}", tap_name(key), uids.vmm, uids.gid));
            if *self.fail_up.borrow() {
                return Err("planted up failure".into());
            }
            self.seats.borrow_mut().insert(tap_name(key), index);
            Ok(())
        }
        fn down(&self, key: &str) -> Result<(), String> {
            self.log.borrow_mut().push(format!("down {}", tap_name(key)));
            if *self.fail_down.borrow() {
                return Err("planted down failure".into());
            }
            self.seats.borrow_mut().remove(&tap_name(key));
            Ok(())
        }
        fn seats(&self) -> Result<BTreeMap<String, u32>, String> {
            if *self.fail_seats.borrow() {
                return Err("planted address failure".into());
            }
            Ok(self.seats.borrow().clone())
        }
        fn sweep(&self, live: &[String]) -> Vec<String> {
            self.log
                .borrow_mut()
                .push(format!("sweep {}", live.iter().map(|k| tap_name(k)).collect::<Vec<_>>().join(",")));
            vec![]
        }
    }
}

/// A host planted for one test thread: its programs, and the flows it
/// flushes. A fake `nft` keeps its tables as files, `<family>.<name>`.
#[cfg(test)]
pub(crate) mod planted {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct State {
        progs: Option<PathBuf>,
        flushed: Vec<String>,
        flush_fails: bool,
        #[cfg(target_os = "linux")]
        addrs_fail: bool,
        /// The interfaces, and how many reads of them still work.
        links: Option<(BTreeSet<String>, u32)>,
        ips: Vec<String>,
        ip_fails: bool,
    }

    thread_local!(static S: RefCell<State> = RefCell::default());

    pub fn progs() -> Option<PathBuf> {
        S.with_borrow(|s| s.progs.clone())
    }

    pub fn flush(tap: &str) -> Option<Result<(), String>> {
        S.with_borrow_mut(|s| {
            s.progs.as_ref()?;
            s.flushed.push(tap.to_string());
            Some(if s.flush_fails { Err("planted flush failure".into()) } else { Ok(()) })
        })
    }

    pub fn links() -> Option<Result<BTreeSet<String>, String>> {
        S.with_borrow_mut(|s| {
            let (l, reads) = s.links.as_mut()?;
            if *reads == 0 {
                return Some(Err("the interfaces can't be read: planted".into()));
            }
            *reads -= 1;
            Some(Ok(l.clone()))
        })
    }

    /// `ip` on the planted interfaces: a link deleted is gone from them.
    pub fn ip(args: &[String]) -> Option<Result<(), String>> {
        S.with_borrow_mut(|s| {
            let fails = s.ip_fails;
            let (l, _) = s.links.as_mut()?;
            s.ips.push(args.join(" "));
            if fails {
                return Some(Err("planted ip failure".into()));
            }
            if args[..3] == ["link", "del", "dev"] {
                l.remove(&args[3]);
            }
            Some(Ok(()))
        })
    }

    #[cfg(target_os = "linux")]
    pub fn addrs_fail() -> bool {
        S.with_borrow(|s| s.addrs_fail)
    }

    /// One planted host at a time: what root notes of its tables and taps
    /// is the process's, and one test's would be another's.
    static ONE: Mutex<()> = Mutex::new(());

    pub struct Host {
        pub dir: PathBuf,
        _one: std::sync::MutexGuard<'static, ()>,
    }

    /// `no_arp`: a kernel that takes no arp table.
    const NFT: &str = r#"#!/bin/sh
cd "$(dirname "$0")/tables" || exit 1
[ -e ../no_list ] && { echo "Error: planted list failure" >&2; exit 1; }
case "$*" in
hello) ;;
"-j list tables")
  printf '{"nftables": [{"metainfo": {"version": "1.0.9"}}'
  for f in *.*; do [ -e "$f" ] && printf ', {"table": {"family": "%s", "name": "%s"}}' "${f%%.*}" "${f#*.}"; done
  echo ']}' ;;
"-f -")
  s=$(cat); echo "$s" >> ../loads
  if [ -e ../no_arp ] && echo "$s" | grep -q 'table arp'; then echo "Error: Could not process rule: Operation not supported" >&2; exit 1; fi
  echo "$s" | while read -r a b c d _; do case "$a $b" in
    "delete table") rm -f "$c.$d" ;;
    "table inet"|"table arp") : > "$b.$c" ;;
  esac; done
  [ ! -e ../load_breaks_list ] || : > ../no_list ;;
"-j list table inet "*) [ -e "inet.$5" ] || exit 1
  printf '{"nftables": [{"metainfo": {"version": "1.0.9"}}, {"table": {"family": "inet", "name": "%s"}}]}' "$5" ;;
*) echo "Error: planted nft: $*" >&2; exit 1 ;;
esac
"#;

    impl Host {
        /// With no program at all, no interface but `lo`, and nothing noted.
        pub fn new(name: &str) -> Self {
            let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
            noted_lock().clear();
            networked().clear();
            let dir = std::env::temp_dir().join(format!("k2-planted-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("tables")).unwrap();
            S.set(State { progs: Some(dir.clone()), ..State::default() });
            let h = Self { dir, _one: one };
            h.links(&["lo"], u32::MAX);
            h
        }
        /// With the fake nft and `tables` loaded.
        pub fn with_nft(name: &str, tables: &[&str]) -> Self {
            use std::os::unix::fs::PermissionsExt;
            let h = Self::new(name);
            let nft = h.dir.join("nft");
            std::fs::write(&nft, NFT).unwrap();
            std::fs::set_permissions(&nft, std::fs::Permissions::from_mode(0o755)).unwrap();
            // Another test's fork may still hold it open for writing.
            again_while_away(Duration::from_secs(5), &|| run("nft", &strs(&["hello"]), None)).unwrap();
            for t in tables {
                h.flag(&format!("tables/{t}"));
            }
            h
        }
        pub fn flag(&self, name: &str) {
            std::fs::write(self.dir.join(name), "").unwrap();
        }
        pub fn unflag(&self, name: &str) {
            std::fs::remove_file(self.dir.join(name)).unwrap();
        }
        pub fn flush_fails(&self, yes: bool) {
            S.with_borrow_mut(|s| s.flush_fails = yes);
        }
        /// These interfaces, for `reads` reads; then they can't be read.
        pub fn links(&self, names: &[&str], reads: u32) {
            S.with_borrow_mut(|s| s.links = Some((names.iter().map(|n| n.to_string()).collect(), reads)));
            for n in names {
                let d = self.dir.join("net/ipv4/conf").join(n);
                std::fs::create_dir_all(&d).unwrap();
                std::fs::write(d.join("forwarding"), "1").unwrap();
            }
        }
        #[cfg(target_os = "linux")]
        pub fn ip_fails(&self, yes: bool) {
            S.with_borrow_mut(|s| s.ip_fails = yes);
        }
        /// The `ip` commands since the last look.
        #[cfg(target_os = "linux")]
        pub fn ips(&self) -> Vec<String> {
            S.with_borrow_mut(|s| std::mem::take(&mut s.ips))
        }
        #[cfg(target_os = "linux")]
        pub fn forwards(&self, link: &str) -> bool {
            std::fs::read_to_string(self.dir.join("net/ipv4/conf").join(link).join("forwarding")).unwrap() == "1"
        }
        #[cfg(target_os = "linux")]
        pub fn no_addrs(&self) {
            S.with_borrow_mut(|s| s.addrs_fail = true);
        }
        pub fn flushed(&self) -> Vec<String> {
            S.with_borrow_mut(|s| std::mem::take(&mut s.flushed))
        }
        /// The tables loaded now.
        pub fn tables(&self) -> Vec<String> {
            let mut t: Vec<String> = std::fs::read_dir(self.dir.join("tables")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            t.sort();
            t
        }
        /// Every script loaded.
        pub fn loads(&self) -> String {
            std::fs::read_to_string(self.dir.join("loads")).unwrap_or_default()
        }
        pub fn net(&self, plan: Option<NetPlan>) -> SystemNet {
            SystemNet { plan, state_dir: self.dir.clone(), link: tap_argvs }
        }
    }

    impl Drop for Host {
        fn drop(&mut self) {
            S.set(State::default());
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admin::vmnet::{FROM_TAP_ARP, FROM_VM};

    /// A VM with no network is released on any host: with no nft, with an
    /// nft that lists nothing, and on a kernel with no arp tables. Nothing
    /// is loaded, flushed or waited for.
    #[test]
    fn a_vm_with_no_network_goes_on_a_host_with_no_nft_or_no_arp_tables() {
        let key = format!("{}-g1", "0a".repeat(16));
        let quick = Duration::from_millis(1500);
        let h = planted::Host::new("no-nft");
        let t = std::time::Instant::now();
        assert_eq!(h.net(None).down(&key), Ok(()));
        assert!(h.net(None).sweep(&[]).is_empty());
        assert!(retire(&h.dir, &[]).is_empty());
        // `[microvm.net]` is set and its nft is gone: still released.
        assert_eq!(h.net(Some(net_plan_with_uplink("eno1"))).down(&key), Ok(()));
        assert!(t.elapsed() < quick, "waited {:?} for an nft no VM here needs", t.elapsed());
        assert!(h.flushed().is_empty());
        drop(h);
        let h = planted::Host::with_nft("no-list", &[]);
        h.flag("no_list");
        assert_eq!(h.net(None).down(&key), Ok(()));
        drop(h);
        let h = planted::Host::with_nft("no-arp", &[]);
        h.flag("no_arp");
        assert_eq!(h.net(None).down(&key), Ok(()));
        assert_eq!(h.net(Some(net_plan_with_uplink("eno1"))).down(&key), Ok(()));
        assert_eq!((h.loads(), h.flushed()), (String::new(), vec![]));
        // Only the half that is there goes.
        let tap = tap_name(&key);
        h.flag(&format!("tables/inet.{tap}"));
        assert_eq!(h.net(None).down(&key), Ok(()));
        assert_eq!((h.tables(), h.flushed()), (vec![], vec![tap]));
    }

    /// The config names another uplink while no VM runs: the watch loads the
    /// host table for it, once, and only over one root loaded at its start.
    #[test]
    fn the_host_table_follows_the_uplink_while_no_vm_runs() {
        let h = planted::Host::with_nft("uplink", &[]);
        let (one, two) = (net_plan_with_uplink("planted0"), net_plan_with_uplink("planted1"));
        assert!(refresh(&h.net(Some(one.clone())), &[]).is_empty(), "never loaded: left to root's start");
        assert_eq!(h.loads(), "");
        load_noted(HOST_TABLE, &host_table("planted0").unwrap()).unwrap();
        assert!(refresh(&h.net(Some(one)), &[]).is_empty());
        let l = refresh(&h.net(Some(two.clone())), &[]);
        assert_eq!(l, [format!("VM network: the uplink is planted1 now; {HOST_TABLE} loaded for it")]);
        assert!(h.loads().trim_end().ends_with(host_table("planted1").unwrap().trim_end()));
        assert!(refresh(&h.net(Some(two)), &[]).is_empty(), "once");
    }

    /// An nft that can't run is waited for once, however many VMs run.
    #[test]
    fn the_watch_waits_once_for_an_nft_that_can_t_run() {
        let taps: Vec<String> = (0..5).map(|i| format!("k2v{i:012x}")).collect();
        let tables: BTreeSet<String> = taps.iter().cloned().chain([HOST_TABLE.to_string()]).collect();
        let look = |e: &'static str| {
            let reads = std::cell::Cell::new(0);
            let list = |_: &str| -> Result<String, String> {
                reads.set(reads.get() + 1);
                Err(e.into())
            };
            let bad = bad_tables(&net_plan_with_uplink("eno1"), &taps, &tables, &list, &BTreeMap::new());
            assert_eq!(bad.len(), 6, "every table is lost: {bad:?}");
            reads.get()
        };
        assert_eq!(look("can't run nft: not found"), 1);
        assert_eq!(look("nft -j list table: planted"), 6);
    }

    /// Addresses that can't be read are an error everywhere: no table is
    /// loaded without the host's own in its blocked set, and no seat counts
    /// as free.
    #[test]
    #[cfg(target_os = "linux")]
    fn addresses_that_can_t_be_read_are_never_an_empty_list() {
        let h = planted::Host::with_nft("no-addrs", &[]);
        let plan = net_plan_with_uplink("eno1");
        assert!(host_addrs_now().unwrap().iter().any(|a| a.is_loopback()));
        assert_eq!(h.net(Some(plan.clone())).seats(), Ok(BTreeMap::new()));
        h.no_addrs();
        assert!(host_addrs_now().is_err() && blockable_addrs(&plan).is_err());
        assert!(facts_now(false).host_addrs.is_err());
        let net = h.net(Some(plan));
        assert!(net.seats().is_err());
        let uids = VmUids { vmm: 2_000_000_001, worker: 2_000_000_002, gid: 2_000_000_000 };
        assert!(net.up_steps(&format!("{}-g1", "0e".repeat(16)), 0, uids).unwrap_err().contains("getifaddrs"));
        assert_eq!(h.loads(), "");
    }

    /// Interfaces that can't be read are an error, and every caller fails
    /// closed: a release takes nothing and keeps its lease, no table goes
    /// whose tap may still be there, no VM starts with a network, and the
    /// watch closes the uplink and every tap root knows of.
    #[test]
    #[cfg(target_os = "linux")]
    fn interfaces_that_can_t_be_read_close_everything() {
        assert!(links_in(Path::new("/no/such/folder")).unwrap_err().starts_with("the interfaces can't be read: /no/such/folder"));
        assert!(links_in(Path::new("/sys/class/net")).unwrap().contains("lo"));
        let key = format!("{}-g1", "1a".repeat(16));
        let tap = tap_name(&key);
        let both = [format!("arp.{tap}"), format!("inet.{tap}")];
        let halves: Vec<&str> = both.iter().map(String::as_str).collect();
        let h = planted::Host::with_nft("no-links", &halves);
        let net = h.net(Some(net_plan_with_uplink("planted0")));
        let known = ["lo", "planted0", tap.as_str()];
        // The release: before it takes anything, and after the tap went.
        h.links(&known, 0);
        assert!(net.down(&key).unwrap_err().contains("the interfaces can't be read"));
        assert!(h.ips().is_empty() && h.flushed().is_empty() && h.loads().is_empty() && h.forwards("planted0"));
        h.links(&known, 1);
        assert!(net.down(&key).unwrap_err().contains("the interfaces can't be read"));
        assert_eq!((h.tables(), h.flushed()), (both.to_vec(), vec![]), "its tap may still be there");
        assert!(networked().contains(&tap));
        h.links(&["lo", "planted0"], 9);
        assert_eq!(net.down(&key), Ok(()));
        assert_eq!((h.tables(), h.flushed()), (vec![], vec![tap.clone()]));
        // The sweep, the same two moments.
        for reads in [0, 1] {
            halves.iter().for_each(|t| h.flag(&format!("tables/{t}")));
            h.links(&known, reads);
            h.ips();
            let l = net.sweep(&[]).concat();
            assert!(l.contains(["the interfaces can't be read: planted; nothing swept", "every table stays"][reads as usize]), "{l}");
            assert_eq!((h.tables(), h.flushed()), (both.to_vec(), vec![]));
            assert_eq!(h.ips().len(), reads as usize);
        }
        // A root start with no `[microvm]` says so, with no table of ours to
        // see too, and removes nothing.
        halves.iter().for_each(|t| h.unflag(&format!("tables/{t}")));
        h.links(&known, 0);
        assert!(retire(&h.dir, &[]).concat().contains("nothing swept"));
        halves.iter().for_each(|t| h.flag(&format!("tables/{t}")));
        h.flag(&format!("tables/inet.{HOST_TABLE}"));
        h.links(&known, 0);
        assert!(retire(&h.dir, &[]).concat().contains("the interfaces can't be read"));
        assert!(h.net(None).retire_host_if_idle().unwrap().contains(&format!("{HOST_TABLE} stays")));
        assert_eq!(h.tables().len(), 3);
        // A start.
        let uids = VmUids { vmm: 2_000_000_001, worker: 2_000_000_002, gid: 2_000_000_000 };
        assert!(net.up_steps(&key, 0, uids).unwrap_err().contains("the interfaces can't be read"));
        assert!(facts_now(false).links.is_err());
        // The watch: both looks close the uplink and the tap root brought up.
        networked().insert(tap.clone());
        let off = |n: &SystemNet, look: &dyn Fn(&SystemNet) -> Vec<String>| {
            h.links(&known, 0);
            h.ips();
            let l = look(n).concat();
            assert!(l.contains("CLOSED (the interfaces can't be read"), "{l}");
            assert!(!h.forwards("planted0") && !h.forwards(&tap));
            assert!(h.ips().contains(&format!("link set dev {tap} down")));
        };
        off(&net, &guard);
        off(&net, &|n| refresh(n, &[(key.clone(), 0)]));
        // A second look at the taps that fails doesn't excuse a lost table.
        h.unflag(&format!("tables/{}", both[1]));
        h.links(&known, 1);
        let l = guard(&net).concat();
        assert!(l.contains(&format!("{tap} (gone)")), "{l}");
        networked().remove(&tap);
    }

    /// Forwarding that can't be read may be on, and an uplink root noted and
    /// can't read back may forward: each is turned off or reported, the note
    /// stays, and the host table with it.
    #[test]
    #[cfg(target_os = "linux")]
    fn forwarding_that_can_t_be_read_counts_as_on() {
        let h = planted::Host::with_nft("no-forwarding", &[&format!("inet.{HOST_TABLE}")]);
        h.links(&["lo", "planted0", "planted1"], 99);
        let (set, noted) = (h.dir.join("net/ipv4/conf/planted0/forwarding"), h.dir.join(UPLINK_FILE));
        assert!(may_forward("planted0") && !may_forward("no-such-link"));
        assert_eq!(forwarding_off("no-such-link"), Ok(()));
        // A setting that is there and can't be read or written: a folder.
        std::fs::remove_file(&set).unwrap();
        std::fs::create_dir(&set).unwrap();
        std::fs::write(&noted, "planted0").unwrap();
        assert!(may_forward("planted0") && !forwarding_on("planted0") && forwarding_off("planted0").is_err());
        let none = h.net(None);
        assert!(none.uplink_off_if_idle().is_err() && noted.exists(), "not off: the note stays");
        assert_eq!(none.retire_host_if_idle(), None);
        assert_eq!(h.tables(), [format!("inet.{HOST_TABLE}")], "its drop stays while something may forward");
        let l = refresh(&h.net(Some(net_plan_with_uplink("planted1"))), &[]).concat();
        assert!(l.contains("planted0") && !h.forwards("planted1"), "{l}");
        // Off, and the host table goes.
        std::fs::remove_dir(&set).unwrap();
        std::fs::write(&set, "1").unwrap();
        // The note itself can't be read.
        std::fs::remove_file(&noted).unwrap();
        std::fs::create_dir(&noted).unwrap();
        assert!(uplinks(&h.dir, None).is_err());
        assert!(none.uplink_off_if_idle().is_err());
        assert!(none.retire_host_if_idle().unwrap().contains("stays"));
        h.links(&["planted1"], 99);
        let l = refresh(&h.net(Some(net_plan_with_uplink("planted1"))), &[]).concat();
        assert!(l.contains("CLOSED") && !h.forwards("planted1"), "{l}");
        assert_eq!(h.tables().len(), 1);
        std::fs::remove_dir(&noted).unwrap();
        std::fs::write(&noted, "planted0").unwrap();
        assert_eq!(none.uplink_off_if_idle(), Ok(()));
        assert!(!h.forwards("planted0") && !noted.exists());
        assert!(none.retire_host_if_idle().unwrap().contains("removed"));
        assert!(h.tables().is_empty());
    }

    /// A tap that can't be deleted keeps its table and its lease.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_tap_that_stays_keeps_its_table() {
        let key = format!("{}-g1", "1b".repeat(16));
        let tap = tap_name(&key);
        let both = [format!("arp.{tap}"), format!("inet.{tap}")];
        let h = planted::Host::with_nft("tap-stays", &[&both[0], &both[1]]);
        let net = h.net(None);
        h.links(&["lo", &tap], 99);
        h.ip_fails(true);
        assert!(net.down(&key).unwrap_err().contains("planted ip failure"));
        assert_eq!((h.tables(), h.flushed()), (both.to_vec(), vec![]));
        assert!(!h.forwards(&tap) && h.ips().contains(&format!("link set dev {tap} down")));
        h.ip_fails(false);
        assert_eq!(net.down(&key), Ok(()));
        assert_eq!((h.tables(), h.flushed()), (vec![], vec![tap]));
    }

    /// A start whose table loads but can't be listed is undone like any VM
    /// with a network: not until its table can be found and removed.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_table_that_loads_and_can_t_be_listed_is_not_forgotten() {
        let key = format!("{}-g1", "0f".repeat(16));
        let h = planted::Host::with_nft("no-relist", &[]);
        let net = h.net(Some(net_plan_with_uplink("planted0")));
        let uids = VmUids { vmm: 2_000_000_001, worker: 2_000_000_002, gid: 2_000_000_000 };
        h.flag("load_breaks_list");
        assert!(net.up(&key, 0, uids).unwrap_err().contains("can't be listed"));
        assert_eq!(h.tables().len(), 2, "its table is loaded");
        assert!(net.down(&key).is_err(), "it isn't gone");
        h.unflag("load_breaks_list");
        h.unflag("no_list");
        assert_eq!(net.down(&key), Ok(()));
        assert!(h.tables().is_empty() && !networked().contains(&tap_name(&key)));
    }

    /// The arp probe needs the kernel to take a whole arp chain, and leaves
    /// nothing.
    #[test]
    fn the_arp_probe_fails_on_a_kernel_with_no_arp_tables() {
        assert!(arp_probe().contains("type filter hook input priority filter; policy accept;"));
        assert!(!is_vm_table(crate::admin::vmnet::ARP_PROBE_TABLE));
        let h = planted::Host::with_nft("arp-probe", &[]);
        h.flag("no_arp");
        assert!(arp_ready().unwrap_err().contains("Operation not supported"));
        h.unflag("no_arp");
        assert_eq!(arp_ready(), Ok(()));
        assert!(h.tables().is_empty(), "the probe stays: {:?}", h.tables());
    }

    /// A lone half of a VM's table is found and removed by a release, by
    /// the sweep and at a root start without `[microvm]`; a live VM's and
    /// another owner's stay.
    #[test]
    fn a_lone_half_of_a_vm_table_is_removed() {
        let key = |n: u8| format!("{}-g1", format!("{n:02x}").repeat(16));
        let (tap, live) = (tap_name(&key(11)), tap_name(&key(12)));
        for half in FAMILIES {
            let left = format!("{half}.{tap}");
            let others = [format!("arp.{live}"), "arp.other".to_string(), format!("inet.{live}")];
            let all: Vec<&str> = std::iter::once(left.as_str()).chain(others.iter().map(String::as_str)).collect();
            let h = planted::Host::with_nft(&format!("half-{half}"), &all);
            assert_eq!(h.net(None).down(&key(11)), Ok(()));
            assert_eq!((h.tables(), h.flushed()), (others.to_vec(), vec![tap.clone()]), "a release");
            h.flag(&format!("tables/{left}"));
            assert!(h.net(None).sweep(&[key(12)]).concat().contains("removed"));
            assert_eq!((h.tables(), h.flushed()), (others.to_vec(), vec![tap.clone()]), "the sweep");
            h.flag(&format!("tables/{left}"));
            for o in [&others[0], &others[2]] {
                h.unflag(&format!("tables/{o}"));
            }
            assert!(retire(&h.dir, &[]).concat().contains("removed"));
            assert_eq!(h.tables(), others[1..2], "a root start without [microvm]");
        }
    }

    /// A release that took the tap and couldn't finish isn't done until its
    /// flows and its table are gone, though the next try finds no tap and
    /// may not be able to list the tables.
    #[test]
    fn a_release_that_took_the_tap_finishes() {
        let key = format!("{}-g1", "0d".repeat(16));
        let tap = tap_name(&key);
        let h = planted::Host::with_nft("unfinished", &[&format!("inet.{tap}"), &format!("arp.{tap}")]);
        let net = h.net(None);
        networked().insert(tap.clone());
        h.flag("no_list");
        assert!(net.down(&key).unwrap_err().contains("planted list failure"));
        h.unflag("no_list");
        h.flush_fails(true);
        assert!(net.down(&key).unwrap_err().contains("planted flush failure"));
        assert_eq!(h.tables().len(), 2, "a failed flush keeps the table");
        h.flush_fails(false);
        assert_eq!(net.down(&key), Ok(()));
        assert!(h.tables().is_empty() && !networked().contains(&tap));
        assert_eq!(h.flushed().len(), 3);
        assert_eq!(net.down(&key), Ok(()));
        assert!(h.flushed().is_empty(), "nothing is left to do");
    }

    /// The guest's namespace in the root proof (the veth's far end).
    const PROOF_GUEST_NS: &str = "k2vproofg";

    fn proof_veth(tap: &str, _u: VmUids) -> Vec<Vec<String>> {
        vec![strs(&["link", "add", tap, "type", "veth", "peer", "name", "eth0", "netns", PROOF_GUEST_NS])]
    }

    /// The network proof on a pool host (root; the script makes the
    /// namespaces and probes): one step of the real wiring per run, by
    /// `K2_VMNET_PROOF`. Nothing without it.
    #[test]
    fn as_root_the_vm_network_proof_step() {
        let Ok(step) = std::env::var("K2_VMNET_PROOF") else { return };
        let env = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k}"));
        let cfg: VmNetConfig = toml::from_str(&std::fs::read_to_string(env("K2_VMNET_TOML")).unwrap()).unwrap();
        let max_vms = 16;
        let plan = cfg.check(max_vms).unwrap();
        let key = env("K2_VMNET_KEY");
        let index: u32 = env("K2_VMNET_INDEX").parse().unwrap();
        let link: LinkFn = if env("K2_VMNET_LINK") == "tap" { tap_argvs } else { proof_veth };
        let net = SystemNet {
            plan: Some(plan.clone()),
            state_dir: env("K2_VMNET_STATE").into(),
            link,
        };
        let uids = VmUids {
            vmm: 2_000_000_001,
            worker: 2_000_000_002,
            gid: 2_000_000_000,
        };
        let out: Vec<String> = match step.as_str() {
            "start" => at_root_start(&plan.uplink),
            "up" => vec![format!("{:?}", net.up(&key, index, uids))],
            "table" => vec![format!("{:?}", vm_table(&plan.vm(&key, index, host_addrs_now().unwrap())).and_then(|s| nft_load(&s)))],
            "down" => vec![format!("{:?}", net.down(&key))],
            "sweep" => net.sweep(
                &std::env::var("K2_VMNET_LIVE")
                    .map(|l| l.split(',').filter(|k| !k.is_empty()).map(String::from).collect::<Vec<_>>())
                    .unwrap_or_default(),
            ),
            "refresh" => refresh(&net, &[(key.clone(), index)]),
            "guard" => guard(&net),
            // Each table of ours as the watch judges it (empty: all hold
            // what root loads).
            "holds" => {
                let taps: Vec<String> = vm_taps_now().unwrap().into_iter().collect();
                let tables = tables_now().unwrap().inet();
                bad_tables(&plan, &taps, &tables, &table_json, &BTreeMap::new())
                    .into_iter()
                    .map(|(t, w)| format!("{t}: {w}"))
                    .collect()
            }
            "guard-blind" => guard(&SystemNet { plan: None, ..net }),
            "close" => close_all(&net.state_dir, Some(&plan.uplink), "root start"),
            "ready" => vec![format!("{:?}", net_ready(Some(&cfg), max_vms, &facts_now(true)).map(|_| "public offered"))],
            "wake" => {
                let ev = NetEvents::open();
                let t = std::time::Instant::now();
                ev.wait(Duration::from_secs(30));
                vec![format!("woke after {} ms", t.elapsed().as_millis())]
            }
            other => panic!("step {other}"),
        };
        for l in out {
            println!("K2VMNET {step}: {l}");
        }
    }

    fn cfg() -> VmNetConfig {
        VmNetConfig {
            uplink: "eno1".into(),
            vm_range: "10.213.0.0/16".into(),
            infra: vec!["198.51.100.10".into(), "203.0.113.128/25".into()],
            pool_home: vec!["198.51.100.10".parse().unwrap()],
            egress_ip: None,
            new_per_sec: 50,
            new_burst: 100,
            max_flows: 4096,
        }
    }

    fn facts() -> NetFacts {
        NetFacts {
            conntrack_max: Ok(262_144),
            ipv6_forwarding: Ok(false),
            foreign_forward: Ok(vec![]),
            host_table: Ok(Some(HOST_JSON.into())),
            host_note: None,
            links: Ok(["lo", "eno1"].iter().map(|s| s.to_string()).collect()),
            host_addrs: Ok(vec!["203.0.113.154".parse().unwrap()]),
            ct_flush: Ok(()),
            arp: Ok(()),
        }
    }

    #[test]
    fn the_config_is_checked() {
        let p = cfg().check(16).unwrap();
        assert_eq!(p.egress, Egress::Masquerade);
        assert_eq!(p.conntrack_needed(), 4096 * 16 + CONNTRACK_RESERVE);
        let toml = "uplink = \"eno1\"\nvm_range = \"10.213.0.0/16\"\ninfra = [\"198.51.100.10\"]\npool_home = [\"198.51.100.10\"]\n";
        let c: VmNetConfig = toml::from_str(toml).unwrap();
        assert_eq!((c.new_per_sec, c.new_burst, c.max_flows, c.egress_ip), (50, 100, 4096, None));
        assert!(
            toml::from_str::<VmNetConfig>(&format!("{toml}dnat = true\n")).is_err(),
            "unknown fields refused"
        );
        let bad: Vec<(VmNetConfig, &str)> = vec![
            (
                VmNetConfig {
                    uplink: "k2vf29c4549775c".into(),
                    ..cfg()
                },
                "uplink",
            ),
            (
                VmNetConfig {
                    uplink: "eno1*".into(),
                    ..cfg()
                },
                "uplink",
            ),
            (
                VmNetConfig {
                    vm_range: "8.8.0.0/16".into(),
                    ..cfg()
                },
                "inside 10.0.0.0/8",
            ),
            (
                VmNetConfig {
                    vm_range: "10.213.0.0/29".into(),
                    ..cfg()
                },
                "too small for [microvm] max_vms = 16",
            ),
            (VmNetConfig { infra: vec![], ..cfg() }, "infra: required"),
            (
                VmNetConfig {
                    infra: vec!["198.51.100.10/8".into()],
                    ..cfg()
                },
                "host bits",
            ),
            (VmNetConfig { pool_home: vec![], ..cfg() }, "pool_home: required"),
            (
                VmNetConfig {
                    pool_home: vec!["198.51.100.11".parse().unwrap()],
                    ..cfg()
                },
                "not inside infra",
            ),
            (
                VmNetConfig {
                    egress_ip: Some("10.0.0.5".parse().unwrap()),
                    ..cfg()
                },
                "not a public address",
            ),
            (VmNetConfig { new_per_sec: 0, ..cfg() }, "new flows"),
            (VmNetConfig { max_flows: 70_000, ..cfg() }, "max_flows"),
        ];
        for (c, want) in bad {
            let e = c.check(16).unwrap_err();
            assert!(e.contains(want), "{e} (wanted {want})");
        }
    }

    #[test]
    fn public_is_offered_only_when_every_check_holds() {
        assert!(net_ready(Some(&cfg()), 16, &facts()).is_ok());
        assert!(net_ready(None, 16, &facts()).unwrap_err().contains("network none only"));
        let cases: Vec<(NetFacts, &str)> = vec![
            (
                NetFacts {
                    conntrack_max: Ok(100_000),
                    ..facts()
                },
                "nf_conntrack_max 100000 is below 131072",
            ),
            (
                NetFacts {
                    conntrack_max: Err("nf_conntrack isn't loaded".into()),
                    ..facts()
                },
                "isn't loaded",
            ),
            (
                NetFacts {
                    host_note: Some(note(&host_table("eno2").unwrap(), HOST_JSON)),
                    ..facts()
                },
                "k2vm_host table isn't as root loads it (loaded for another uplink)",
            ),
            (
                NetFacts {
                    host_note: Some(note(&host_table("eno1").unwrap(), &HOST_JSON.replace("\"handle\": 2", "\"handle\": 9"))),
                    ..facts()
                },
                "k2vm_host table isn't as root loads it (not what root loaded",
            ),
            (
                NetFacts {
                    ct_flush: Err("Operation not supported".into()),
                    ..facts()
                },
                "a VM's flows couldn't be removed at its release (Operation not supported)",
            ),
            (
                NetFacts {
                    host_addrs: Err("getifaddrs: Cannot allocate memory".into()),
                    ..facts()
                },
                "this host's addresses can't be read: getifaddrs: Cannot allocate memory",
            ),
            (
                NetFacts {
                    arp: Err("nft -f -: Operation not supported".into()),
                    ..facts()
                },
                "nft can't load an arp table here, which each VM's table needs (nft -f -: Operation not supported)",
            ),
            (
                NetFacts {
                    ipv6_forwarding: Ok(true),
                    ..facts()
                },
                "IPv6 forwarding is on",
            ),
            (
                NetFacts {
                    foreign_forward: Ok(vec!["ip filter chain FORWARD (policy drop)".into()]),
                    ..facts()
                },
                "ip filter chain FORWARD",
            ),
            (
                NetFacts {
                    host_table: Ok(None),
                    ..facts()
                },
                "k2vm_host table isn't loaded",
            ),
            (
                NetFacts {
                    host_table: Ok(Some(HOST_JSON.replace("\"policy\": \"drop\"", "\"policy\": \"accept\""))),
                    ..facts()
                },
                "k2vm_host table isn't as root loads it (chain forward: filter forward 0 policy accept",
            ),
            (
                NetFacts {
                    host_table: Ok(Some(flushed(HOST_JSON, "forward"))),
                    ..facts()
                },
                "chain forward: 0 rule(s), root loads 2",
            ),
            (
                NetFacts {
                    links: Ok(BTreeSet::new()),
                    ..facts()
                },
                "uplink eno1 isn't here",
            ),
            (
                NetFacts {
                    links: Err("the interfaces can't be read: /sys/class/net: Too many open files".into()),
                    ..facts()
                },
                "the interfaces can't be read: /sys/class/net",
            ),
        ];
        for (f, want) in cases {
            let e = net_ready(Some(&cfg()), 16, &f).unwrap_err();
            assert!(e.contains(want), "{e} (wanted {want})");
        }
        let snat = VmNetConfig {
            egress_ip: Some("1.2.3.4".parse().unwrap()),
            ..cfg()
        };
        assert!(net_ready(Some(&snat), 16, &facts()).unwrap_err().contains("isn't an address of this host"));
    }

    /// The host table as `nft -j list table inet k2vm_host` lists it
    /// (nft 1.0.9's form), for uplink eno1.
    const HOST_JSON: &str = r#"{"nftables": [{"metainfo": {"version": "1.0.9", "release_name": "Old Doc Yak #3", "json_schema_version": 1}},
        {"table": {"family": "inet", "name": "k2vm_host", "handle": 7}},
        {"chain": {"family": "inet", "table": "k2vm_host", "name": "forward", "handle": 1, "type": "filter", "hook": "forward", "prio": 0, "policy": "drop"}},
        {"rule": {"family": "inet", "table": "k2vm_host", "chain": "forward", "handle": 2, "expr": [
            {"match": {"op": "==", "left": {"meta": {"key": "iifname"}}, "right": "k2v*"}},
            {"match": {"op": "==", "left": {"meta": {"key": "oifname"}}, "right": "eno1"}}, {"accept": null}]}},
        {"rule": {"family": "inet", "table": "k2vm_host", "chain": "forward", "handle": 3, "expr": [
            {"match": {"op": "==", "left": {"meta": {"key": "iifname"}}, "right": "eno1"}},
            {"match": {"op": "==", "left": {"meta": {"key": "oifname"}}, "right": "k2v*"}},
            {"match": {"op": "in", "left": {"ct": {"key": "state"}}, "right": ["established", "related"]}}, {"accept": null}]}}]}"#;

    /// The blocked set's elements as nft lists them after its auto-merge,
    /// for [`cfg`] (one range form, one bare address, 224/4 and 240/4
    /// joined).
    const BLOCKED_ELEMS: &str = r#"[{"range": ["0.0.0.0", "0.255.255.255"]}, "1.2.3.4", {"prefix": {"addr": "10.0.0.0", "len": 8}},
        {"prefix": {"addr": "100.64.0.0", "len": 10}}, {"prefix": {"addr": "127.0.0.0", "len": 8}},
        {"prefix": {"addr": "169.254.0.0", "len": 16}}, {"prefix": {"addr": "172.16.0.0", "len": 12}},
        {"prefix": {"addr": "192.0.0.0", "len": 24}}, {"prefix": {"addr": "192.0.2.0", "len": 24}},
        {"prefix": {"addr": "192.88.99.0", "len": 24}},
        {"prefix": {"addr": "192.168.0.0", "len": 16}}, {"prefix": {"addr": "198.18.0.0", "len": 15}},
        {"prefix": {"addr": "198.51.100.0", "len": 24}}, {"prefix": {"addr": "203.0.113.0", "len": 24}},
        {"prefix": {"addr": "224.0.0.0", "len": 3}}]"#;

    /// A VM table as `nft -j` lists it once root has loaded it: its
    /// chains, `n` rules each as root loads them (each with a counter of
    /// `hits`, which must never matter), and the blocked set.
    fn vm_json(table: &str, hits: u64) -> String {
        let shape = cfg().check(16).unwrap().vm_shape().unwrap();
        let mut items = vec![
            serde_json::json!({"metainfo": {"version": "1.0.9", "json_schema_version": 1}}),
            serde_json::json!({"table": {"family": "inet", "name": table, "handle": 9}}),
            serde_json::json!({"set": {"family": "inet", "name": BLOCKED_SET, "table": table, "type": "ipv4_addr", "handle": 1,
                "flags": ["interval"], "auto-merge": true, "elem": serde_json::from_str::<Value>(BLOCKED_ELEMS).unwrap()}}),
        ];
        let mut handle = 10;
        for c in &shape.chains {
            let family = if c.name == FROM_TAP_ARP { "arp" } else { "inet" };
            let mut chain = serde_json::json!({"family": family, "table": table, "name": c.name, "handle": handle});
            if let Some(h) = &c.hook {
                chain["type"] = h.kind.clone().into();
                chain["hook"] = h.hook.clone().into();
                chain["prio"] = h.prio.into();
                chain["policy"] = h.policy.clone().into();
            }
            items.push(serde_json::json!({ "chain": chain }));
            for _ in 0..c.rules {
                handle += 1;
                items.push(serde_json::json!({"rule": {"family": family, "table": table, "chain": c.name, "handle": handle,
                    "expr": [{"counter": {"packets": hits, "bytes": hits * 60}}, {"drop": null}]}}));
            }
            handle += 1;
        }
        serde_json::json!({ "nftables": items }).to_string()
    }

    /// `json` with every rule of `chain` gone (`nft flush chain`).
    fn flushed(json: &str, chain: &str) -> String {
        edit(json, |items| items.retain(|i| i["rule"]["chain"] != chain))
    }

    fn edit(json: &str, f: impl FnOnce(&mut Vec<Value>)) -> String {
        let mut v: Value = serde_json::from_str(json).unwrap();
        f(v["nftables"].as_array_mut().unwrap());
        v.to_string()
    }

    /// A table counts as there only if it holds what root loads; counters
    /// and handles never matter.
    #[test]
    fn a_table_holds_only_what_root_loads() {
        let p = cfg().check(16).unwrap();
        let (vm, host, blocks) = (p.vm_shape().unwrap(), p.host_shape().unwrap(), p.must_block());
        let t = "k2vf29c4549775c";
        table_holds(HOST_JSON, HOST_TABLE, &host, &[]).unwrap();
        for hits in [0, 7, 1 << 40] {
            table_holds(&vm_json(t, hits), t, &vm, &blocks).unwrap();
        }
        let e = |j: String| table_holds(&j, t, &vm, &blocks).unwrap_err();
        assert!(e(flushed(&vm_json(t, 0), FROM_VM)).contains("chain from_vm: 0 rule(s), root loads 11"));
        assert!(e(flushed(&vm_json(t, 0), "to_host")).contains("chain to_host: 0 rule(s), root loads 1"));
        let one_more = edit(&vm_json(t, 0), |i| {
            i.push(serde_json::json!({"rule": {"family": "inet", "table": t, "chain": FROM_VM, "handle": 999, "expr": [{"accept": null}]}}))
        });
        assert!(e(one_more).contains("chain from_vm: 12 rule(s)"));
        let gone = edit(&vm_json(t, 0), |i| i.retain(|i| i["chain"]["name"] != "to_vm"));
        assert!(e(gone).contains("chain to_vm is gone"));
        let accept_host = HOST_JSON.replace(r#""policy": "drop""#, r#""policy": "accept""#);
        assert!(table_holds(&accept_host, HOST_TABLE, &host, &[]).unwrap_err().contains("policy accept, root loads filter forward 0 policy drop"));
        let emptied = edit(&vm_json(t, 0), |i| {
            for x in i.iter_mut().filter(|x| x.get("set").is_some()) {
                x["set"].as_object_mut().unwrap().remove("elem");
            }
        });
        assert!(e(emptied).contains("set blocked4 is empty"));
        let no_ten = edit(&vm_json(t, 0), |i| {
            for x in i.iter_mut().filter(|x| x.get("set").is_some()) {
                x["set"]["elem"].as_array_mut().unwrap().retain(|v| v["prefix"]["addr"] != "10.0.0.0");
            }
        });
        let w = e(no_ten);
        assert!(w.contains("set blocked4 lacks 10.0.0.0/8, 10.213.0.0/16"), "{w}");
        let set_gone = edit(&vm_json(t, 0), |i| i.retain(|x| x.get("set").is_none()));
        assert!(e(set_gone).contains("set blocked4 is gone"));
        // Another table's chains never count for ours.
        assert!(table_holds(&vm_json("k2v000000000000", 0), t, &vm, &blocks).unwrap_err().contains("chain forward is gone"));
        assert!(table_holds("nope", t, &vm, &blocks).is_err());
    }

    /// The watch's look: a VM table and the host table loaded by name are
    /// not enough; one flushed counts as lost, like a table gone.
    #[test]
    fn the_watch_counts_a_flushed_table_as_lost() {
        let p = cfg().check(16).unwrap();
        let (a, b) = ("k2vf29c4549775c".to_string(), "k2v0123456789ab".to_string());
        let tables: BTreeSet<String> = [HOST_TABLE, a.as_str(), b.as_str(), "k2_host_fw"].iter().map(|s| s.to_string()).collect();
        let good = |t: &str| -> Result<String, String> { Ok(if t == HOST_TABLE { HOST_JSON.to_string() } else { vm_json(t, 3) }) };
        let none = BTreeMap::new();
        assert_eq!(bad_tables(&p, [&a, &b], &tables, &good, &none), vec![]);
        let a_flushed = |t: &str| good(t).map(|j| if t == "k2vf29c4549775c" { flushed(&j, FROM_VM) } else { j });
        let bad = bad_tables(&p, [&a, &b], &tables, &a_flushed, &none);
        assert_eq!(bad.len(), 1, "{bad:?}");
        assert_eq!(bad[0].0, a);
        assert!(bad[0].1.contains("chain from_vm: 0 rule(s)"), "{bad:?}");
        assert!(bad_why(&bad).starts_with("LOST: table(s) k2vf29c4549775c (chain from_vm"), "{}", bad_why(&bad));
        // The line names the reason, with no guess beside it...
        assert!(!bad_why(&bad).contains("flush"), "{}", bad_why(&bad));
        // ...and guesses a flush only when the tables are gone outright.
        let gone = vec![(a.clone(), "gone".to_string()), (HOST_TABLE.to_string(), "gone".to_string())];
        assert_eq!(bad_why(&gone), format!("LOST: table(s) {a} (gone), {HOST_TABLE} (gone) (a flush ruleset?)"));
        let host_flushed = |t: &str| good(t).map(|j| if t == HOST_TABLE { flushed(&j, "forward") } else { j });
        assert_eq!(bad_tables(&p, [&a], &tables, &host_flushed, &none)[0].0, HOST_TABLE);
        // Gone by name, and unreadable, count too.
        let mut fewer = tables.clone();
        fewer.remove(&b);
        assert_eq!(bad_tables(&p, [&a, &b], &fewer, &good, &none), vec![(b.clone(), "gone".to_string())]);
        let unreadable = |_t: &str| -> Result<String, String> { Err("nft: planted".into()) };
        assert_eq!(bad_tables(&p, [&a], &tables, &unreadable, &none).len(), 2);
    }

    /// Counts aren't enough. A table root noted
    /// when it loaded it must list exactly that: a rule changed in place
    /// (same count), an element of the blocked set taken out (a host
    /// address isn't among the ranges every table must block) or a chain
    /// added counts as lost, with what differs. Without a note, the shape
    /// check still finds an added chain or set.
    #[test]
    fn a_table_root_noted_must_list_exactly_what_it_loaded() {
        let p = cfg().check(16).unwrap();
        let t = "k2vf29c4549775c".to_string();
        let tables: BTreeSet<String> = [HOST_TABLE, t.as_str()].iter().map(|s| s.to_string()).collect();
        let loaded = vm_json(&t, 0);
        let notes: BTreeMap<String, Note> = [(t.clone(), note("", &loaded)), (HOST_TABLE.to_string(), note(&host_table("eno1").unwrap(), HOST_JSON))].into_iter().collect();
        let listing = |j: String| move |x: &str| -> Result<String, String> { Ok(if x == HOST_TABLE { HOST_JSON.to_string() } else { j.clone() }) };
        assert_eq!(bad_tables(&p, [&t], &tables, &listing(loaded.clone()), &notes), vec![]);
        // One rule of from_vm replaced in place: same count.
        let replaced = edit(&loaded, |i| {
            let r = i.iter_mut().find(|x| x["rule"]["chain"] == FROM_VM).unwrap();
            r["rule"]["expr"] = serde_json::json!([{"accept": null}]);
        });
        table_holds(&replaced, &t, &p.vm_shape().unwrap(), &p.must_block()).expect("counts alone see nothing");
        let bad = bad_tables(&p, [&t], &tables, &listing(replaced), &notes);
        assert_eq!(bad.len(), 1, "{bad:?}");
        assert!(bad[0].1.starts_with("not what root loaded: now {\"rule\""), "{bad:?}");
        assert!(bad[0].1.contains("accept"), "{bad:?}");
        // Root loaded the host's address into the blocked set and the
        // listing lacks it. It isn't among the ranges every table must block.
        let with_host = edit(&loaded, |i| {
            for x in i.iter_mut().filter(|x| x.get("set").is_some()) {
                x["set"]["elem"].as_array_mut().unwrap().push(serde_json::json!("203.0.113.154"));
            }
        });
        table_holds(&loaded, &t, &p.vm_shape().unwrap(), &p.must_block()).expect("the must-block ranges alone see nothing");
        let noted_host: BTreeMap<String, Note> = [(t.clone(), note("", &with_host))].into_iter().collect();
        let bad = bad_tables(&p, [&t], &tables, &listing(loaded.clone()), &noted_host);
        assert_eq!(bad.len(), 1, "{bad:?}");
        assert!(bad[0].1.contains("\"set\""), "{bad:?}");
        // A chain added: lost with a note or without.
        let extra = edit(&loaded, |i| i.push(serde_json::json!({"chain": {"family": "inet", "table": t, "name": "sneak", "handle": 999}})));
        assert!(bad_tables(&p, [&t], &tables, &listing(extra.clone()), &BTreeMap::new())[0].1.contains("chain sneak isn't root's"));
        let set = edit(&loaded, |i| i.push(serde_json::json!({"set": {"family": "inet", "table": t, "name": "sneak", "type": "ipv4_addr", "handle": 998}})));
        assert!(table_holds(&set, &t, &p.vm_shape().unwrap(), &[]).unwrap_err().contains("set sneak isn't root's"));
        // The host table loaded for another uplink.
        let other = net_plan_with_uplink("eno2");
        let bad = bad_tables(&other, [&t], &tables, &listing(loaded.clone()), &notes);
        assert_eq!(bad, vec![(HOST_TABLE.to_string(), "loaded for another uplink".to_string())]);
    }

    fn note(script: &str, json: &str) -> Note {
        Note {
            script: script.into(),
            listing: Listing::parse(json).unwrap(),
        }
    }

    fn net_plan_with_uplink(uplink: &str) -> NetPlan {
        VmNetConfig { uplink: uplink.into(), ..cfg() }.check(16).unwrap()
    }

    /// Tables are compared as values, apart from what nft says of itself:
    /// a replaced nft closes nothing, and every table it didn't note is
    /// loaded and noted again.
    #[test]
    fn a_replaced_nft_closes_no_vm() {
        let host = |j: &str| note(&host_table("eno1").unwrap(), HOST_JSON).differs(j, Some(&host_table("eno1").unwrap()));
        assert_eq!(host(HOST_JSON), None);
        // The same values, written another way.
        let same = serde_json::to_string(&serde_json::from_str::<Value>(HOST_JSON).unwrap()).unwrap();
        assert_ne!(same, HOST_JSON);
        assert_eq!(host(&same), None);
        // Another nft, the same listing or its own form of it.
        let newer = HOST_JSON.replace("1.0.9", "1.1.3");
        assert_ne!(newer, HOST_JSON);
        assert_eq!(host(&newer), None);
        assert_eq!(host(&newer.replace("\"handle\": 2", "\"handle\": 2, \"comment\": \"x\"")), None);
        // The same nft and another listing is a changed table.
        assert!(host(&HOST_JSON.replace("\"handle\": 2", "\"handle\": 9")).unwrap().starts_with("not what root loaded"));
        let n: BTreeMap<String, Note> = [(HOST_TABLE.to_string(), note("", HOST_JSON))].into_iter().collect();
        let nft = |j: &str| Listing::parse(j).unwrap().nft;
        assert!(!noted_by_another(&n, &[HOST_TABLE, "k2v0123456789ab"], &nft(HOST_JSON)));
        assert!(noted_by_another(&n, &[HOST_TABLE], &nft(&newer)));
    }

    /// A read waits for an nft that can't run at all, not for one that ran
    /// and failed.
    #[test]
    fn a_read_waits_only_for_an_nft_that_cannot_run() {
        let calls = std::cell::Cell::new(0);
        let read = |fail: &'static str, times: u32| {
            calls.set(0);
            again_while_away(Duration::from_secs(2), &|| {
                calls.set(calls.get() + 1);
                if calls.get() <= times { Err(fail.to_string()) } else { Ok("{}".into()) }
            })
        };
        assert_eq!(read("can't run nft: not found", 2).unwrap(), "{}");
        assert_eq!(calls.get(), 3);
        assert!(read("nft -j list tables: Operation not permitted", 2).is_err());
        assert_eq!(calls.get(), 1);
        assert!(again_while_away(Duration::ZERO, &|| Err("can't run nft: not found".into())).is_err());
        assert!(run("no-such-program-here", &[], None).unwrap_err().starts_with(CANT_RUN));
    }

    /// A load that fails keeps the table's note (the table is as it was);
    /// one that can't be listed is an error, so nothing opens on it.
    #[test]
    fn a_table_is_noted_only_when_it_is_loaded_and_listed() {
        let ok = |_: &str| -> Result<(), String> { Ok(()) };
        let list = |_: &str| -> Result<String, String> { Ok(HOST_JSON.into()) };
        let mut n = BTreeMap::new();
        load_noted_with(&mut n, HOST_TABLE, "one", &ok, &list).unwrap();
        assert_eq!(n[HOST_TABLE], note("one", HOST_JSON));
        assert!(load_noted_with(&mut n, HOST_TABLE, "two", &|_| Err("nft: planted".into()), &list).is_err());
        assert_eq!(n[HOST_TABLE].script, "one");
        let e = load_noted_with(&mut n, HOST_TABLE, "two", &ok, &|_| Err("nft: planted".into())).unwrap_err();
        assert!(e.contains("can't be listed"), "{e}");
        assert!(n.is_empty());
    }

    /// With only `[microvm.net]` set, a host with the kernel's usual
    /// conntrack table offers `public`. `max_vms` sizes the /30s and
    /// conntrack, never the id range's 100,000 slots (how far the ids
    /// rotate), and Ready names it when it doesn't fit.
    #[test]
    fn the_default_limits_offer_public() {
        let t = "firecracker = \"/usr/local/libexec/k2-vm/firecracker\"\njailer = \"/usr/local/libexec/k2-vm/jailer\"\n\
                 data_dir = \"/srv/k2-vm\"\n[net]\nuplink = \"eno1\"\nvm_range = \"10.213.0.0/16\"\n\
                 infra = [\"198.51.100.10\"]\npool_home = [\"198.51.100.10\"]\n";
        let m: super::super::vm::MicroVmConfig = toml::from_str(t).unwrap();
        assert_eq!((m.ids.slots, m.max_vms), (super::super::vmlease::DEFAULT_SLOTS, super::super::vmlease::DEFAULT_MAX_VMS));
        let p = ready_for(&m, &facts()).unwrap();
        assert!(p.conntrack_needed() <= 262_144, "{}", p.conntrack_needed());
        assert_eq!(plan_for(&m), Some(p));
        // Past what conntrack holds: Ready says max_vms.
        let many = super::super::vm::MicroVmConfig { max_vms: 64, ..m.clone() };
        let e = ready_for(&many, &facts()).unwrap_err();
        assert!(e.contains("x 64 VMs at once ([microvm] max_vms)"), "{e}");
        // Past what the range holds (a /24 has 64 /30s): no plan, and why.
        let mut small = many.clone();
        small.net.as_mut().unwrap().vm_range = "10.213.0.0/24".into();
        small.max_vms = 65;
        assert!(plan_for(&small).is_none());
        assert!(ready_for(&small, &facts()).unwrap_err().contains("too small for [microvm] max_vms = 65"));
    }

    /// A sweep takes the taps and tables of no live VM, and
    /// never a live VM's or another owner's.
    #[test]
    fn a_sweep_takes_only_what_no_live_vm_has() {
        let live_key = format!("{}-g1", "ab".repeat(16));
        let live_tap = tap_name(&live_key);
        let stale = "k2vf29c4549775c".to_string();
        let set = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<BTreeSet<String>>();
        let tables = set(&[HOST_TABLE, stale.as_str(), live_tap.as_str(), "k2_host_fw"]);
        let p = sweep_plan(&set(&[stale.as_str()]), Some(&tables), &[]);
        assert_eq!(p.taps, std::slice::from_ref(&stale));
        let mut both = vec![live_tap.clone(), stale.clone()];
        both.sort();
        assert_eq!(p.tables, both);
        let p = sweep_plan(&set(&[stale.as_str(), live_tap.as_str()]), Some(&tables), std::slice::from_ref(&live_key));
        assert_eq!((p.taps, p.tables), (vec![stale.clone()], vec![stale.clone()]));
        // Tables unreadable: no table touched.
        assert_eq!(sweep_plan(&set(&[stale.as_str()]), None, &[]), SweepPlan { taps: vec![stale.clone()], tables: vec![] });
        // Nothing of ours here: nothing to do.
        assert_eq!(sweep_plan(&BTreeSet::new(), Some(&set(&["k2_host_fw"])), &[]), SweepPlan::default());
    }

    /// A sweep keeps a table whose tap it couldn't
    /// delete (the tap is never left without its to_host drop), and the
    /// host table goes with no valid config only once no VM tap is left
    /// and no uplink still forwards, at a release as at root start.
    #[test]
    fn a_swept_table_stays_with_its_tap_and_the_host_table_goes_last() {
        let set = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<BTreeSet<String>>();
        let tables = vec!["k2v000000000001".to_string(), "k2v000000000002".to_string()];
        let (drop, keep) = tables_to_drop(&tables, &set(&["eno1", "k2v000000000002"]));
        assert_eq!((drop, keep), (vec![tables[0].clone()], vec![tables[1].clone()]));
        assert_eq!(tables_to_drop(&tables, &set(&["eno1"])).0, tables);
        // Flows go for a tap taken and a table left, each alone, but not
        // for a tap still there nor for a mark a live VM has.
        let flush = |taps: &[&str], drop: &[&str], links: &[&str], live: &[String]| -> Vec<String> {
            let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
            to_flush(&v(taps), &v(drop), &set(links), live).into_iter().collect()
        };
        assert_eq!(flush(&["k2v000000010001"], &["k2v000000020002"], &["eno1"], &[]), ["k2v000000010001", "k2v000000020002"]);
        assert!(flush(&["k2v000000010001"], &[], &["k2v000000010001"], &[]).is_empty());
        let key = format!("{}-g1", "ab".repeat(16));
        let live_tap = tap_name(&key);
        let same_mark = format!("{}{}", &live_tap[..11], if live_tap.ends_with("ffff") { "0000" } else { "ffff" });
        assert!(flush(&[], &[&same_mark], &["eno1"], std::slice::from_ref(&key)).is_empty());
        assert_eq!(flush(&[], &[&same_mark], &["eno1"], &[]), std::slice::from_ref(&same_mark));
        assert!(retire_host(false, false, false, true));
        assert!(!retire_host(true, false, false, true), "a valid config keeps it");
        assert!(!retire_host(false, true, false, true), "a VM tap keeps it");
        assert!(!retire_host(false, false, true, true), "an uplink still forwarding keeps it");
        assert!(!retire_host(false, false, false, false), "nothing to remove");
    }

    #[test]
    fn foreign_forward_drops_are_found_and_ours_are_not() {
        let j = r#"{"nftables":[{"metainfo":{"version":"1.0.9"}},
            {"chain":{"family":"inet","table":"k2_host_fw","name":"input","hook":"input","prio":10,"policy":"drop"}},
            {"chain":{"family":"inet","table":"k2vm_host","name":"forward","hook":"forward","prio":0,"policy":"drop"}},
            {"chain":{"family":"inet","table":"k2vf29c4549775c","name":"forward","hook":"forward","prio":0,"policy":"accept"}},
            {"chain":{"family":"inet","table":"k2vf29c4549775c","name":"from_vm"}},
            {"chain":{"family":"ip","table":"filter","name":"FORWARD","hook":"forward","prio":0,"policy":"drop"}},
            {"chain":{"family":"ip","table":"filter","name":"DOCKER-USER"}}]}"#;
        assert_eq!(foreign_forward_drops(j).unwrap(), vec!["ip filter chain FORWARD (policy drop)".to_string()]);
        assert!(foreign_forward_drops("nope").is_err());
        let t = r#"{"nftables":[{"metainfo":{}},{"table":{"family":"inet","name":"k2_host_fw"}},{"table":{"family":"ip","name":"filter"}},{"table":{"family":"inet","name":"k2vm_host"}}]}"#;
        assert_eq!(Tables::parse(t).unwrap().inet(), ["k2_host_fw", "k2vm_host"].iter().map(|s| s.to_string()).collect());
    }

    /// A VM's table is two for nft, inet and arp, and one for the watch.
    #[test]
    fn a_vm_table_s_two_halves_are_checked_as_one() {
        let p = cfg().check(16).unwrap();
        let t = "k2vf29c4549775c";
        let whole = vm_json(t, 0);
        let half = |arp: bool| {
            edit(&whole, |i| {
                i.retain(|x| x.get("metainfo").is_some() || ["chain", "rule", "set"].iter().any(|k| x.get(k).is_some_and(|o| (o["name"] == FROM_TAP_ARP || o["chain"] == FROM_TAP_ARP) == arp)))
            })
        };
        let joined = join_listings(&half(false), &half(true)).unwrap();
        assert_eq!(joined.matches("metainfo").count(), 1);
        table_holds(&joined, t, &p.vm_shape().unwrap(), &p.must_block()).unwrap();
        assert!(table_holds(&half(false), t, &p.vm_shape().unwrap(), &p.must_block()).unwrap_err().contains("chain from_tap_arp is gone"));
    }

    /// A VM's seat is read off its tap's address: only a VM tap's, only a
    /// gateway in the VM range.
    #[test]
    fn a_seat_is_read_off_the_tap_s_address() {
        let a = |n: &str, ip: &str| (n.to_string(), ip.parse::<IpAddr>().unwrap());
        let addrs = [
            a("eno1", "10.213.0.9"),
            a("k2vf29c4549775c", "10.213.0.21"),
            a("k2v0123456789ab", "10.213.0.1"),
            a("k2v00000000000a", "10.213.0.6"),
            a("k2v00000000000b", "203.0.113.5"),
        ];
        let seats = seats_in(Cidr::parse("10.213.0.0/16").unwrap(), &addrs);
        assert_eq!(seats.into_iter().collect::<Vec<_>>(), [("k2v0123456789ab".to_string(), 0), ("k2vf29c4549775c".to_string(), 5)]);
    }

    #[test]
    fn root_runs_exactly_these_commands() {
        let u = VmUids {
            vmm: 2_000_000_001,
            worker: 2_000_000_002,
            gid: 2_000_000_000,
        };
        assert_eq!(
            tap_argvs("k2vf29c4549775c", u),
            vec![strs(&["tuntap", "add", "dev", "k2vf29c4549775c", "mode", "tap", "user", "2000000001"])]
        );
        assert_eq!(
            addr_argv("k2vf29c4549775c", "10.213.0.21".parse().unwrap()),
            strs(&["addr", "add", "10.213.0.21/30", "dev", "k2vf29c4549775c"])
        );
        assert_eq!(link_argv("k2vf29c4549775c", true), strs(&["link", "set", "dev", "k2vf29c4549775c", "up"]));
        assert_eq!(link_argv("k2vf29c4549775c", false), strs(&["link", "set", "dev", "k2vf29c4549775c", "down"]));
        assert_eq!(del_argv("k2vf29c4549775c"), strs(&["link", "del", "dev", "k2vf29c4549775c"]));
        let s: Vec<String> = tap_sysctls("k2vf29c4549775c").iter().map(|(p, v)| format!("{}={v}", p.display())).collect();
        assert_eq!(
            s,
            [
                "/proc/sys/net/ipv6/conf/k2vf29c4549775c/disable_ipv6=1",
                "/proc/sys/net/ipv4/conf/k2vf29c4549775c/proxy_arp=0",
                "/proc/sys/net/ipv4/conf/k2vf29c4549775c/accept_redirects=0",
                "/proc/sys/net/ipv4/conf/k2vf29c4549775c/send_redirects=0",
                "/proc/sys/net/ipv4/conf/k2vf29c4549775c/accept_source_route=0",
                "/proc/sys/net/ipv4/conf/k2vf29c4549775c/arp_ignore=1",
                "/proc/sys/net/ipv4/conf/k2vf29c4549775c/arp_announce=2",
                "/proc/sys/net/ipv4/conf/k2vf29c4549775c/forwarding=0",
            ]
        );
        assert_eq!(forwarding_path("eno1"), Path::new("/proc/sys/net/ipv4/conf/eno1/forwarding"));
    }

    /// Root flushes an ended VM's flows by its mark, all 32 bits of it,
    /// with ctnetlink's filtered flush (no tuple), and waits for the
    /// kernel's own ack.
    #[test]
    fn the_flush_asks_for_one_mark_and_waits_for_the_ack() {
        let m = ct_flush_msg(0xf29c_4549, 7);
        assert_eq!(m.len(), 36);
        assert_eq!(u32::from_ne_bytes(m[0..4].try_into().unwrap()), 36);
        assert_eq!(u16::from_ne_bytes(m[4..6].try_into().unwrap()), 0x0102, "ctnetlink, IPCTNL_MSG_CT_DELETE");
        assert_eq!(u16::from_ne_bytes(m[6..8].try_into().unwrap()), 1 | 4, "a request, acked");
        assert_eq!(u32::from_ne_bytes(m[8..12].try_into().unwrap()), 7);
        assert_eq!(m[16..20], [2, 0, 0, 0], "nfgenmsg version 0");
        // CTA_MARK (8) and CTA_MARK_MASK (21), big-endian values; no
        // CTA_TUPLE_*, so it is the flush, filtered.
        assert_eq!(u16::from_ne_bytes(m[20..22].try_into().unwrap()), 8);
        assert_eq!(u16::from_ne_bytes(m[22..24].try_into().unwrap()), 8);
        assert_eq!(m[24..28], [0xf2, 0x9c, 0x45, 0x49]);
        assert_eq!(u16::from_ne_bytes(m[28..30].try_into().unwrap()), 8);
        assert_eq!(u16::from_ne_bytes(m[30..32].try_into().unwrap()), 21);
        assert_eq!(m[32..36], [0xff; 4], "the mask: every bit");
        let answer = |seq: u32, err: i32| {
            let mut a = Vec::new();
            a.extend_from_slice(&36u32.to_ne_bytes());
            a.extend_from_slice(&2u16.to_ne_bytes());
            a.extend_from_slice(&0u16.to_ne_bytes());
            a.extend_from_slice(&seq.to_ne_bytes());
            a.extend_from_slice(&0u32.to_ne_bytes());
            a.extend_from_slice(&err.to_ne_bytes());
            a.extend_from_slice(&m[..16]);
            a
        };
        assert_eq!(ct_flush_answer(&answer(7, 0), 7), Some(Ok(())));
        assert_eq!(ct_flush_answer(&answer(7, -95), 7), Some(Err(95)), "EOPNOTSUPP: no conntrack marks here");
        assert_eq!(ct_flush_answer(&answer(6, 0), 7), None, "another request's");
        assert_eq!(ct_flush_answer(&answer(7, 0)[..20], 7), None, "cut short");
        let mut two = answer(6, 0);
        two.extend(answer(7, -1));
        assert_eq!(ct_flush_answer(&two, 7), Some(Err(1)));
        assert_eq!(ct_flush_answer(&answer(7, i32::MIN), 7), Some(Err(i32::MAX)));
        let mut huge = answer(7, 0);
        huge[0..4].copy_from_slice(&u32::MAX.to_ne_bytes());
        assert_eq!(ct_flush_answer(&huge, 7), None, "a length past the buffer");
    }

    /// The table loads before the tap exists, so the lock-free guard never
    /// finds a VM tap without its table mid-start; the tap's forwarding
    /// comes last.
    #[test]
    fn a_vm_s_table_loads_before_its_tap_exists() {
        let p = cfg().check(16).unwrap();
        let n = p.vm(&format!("{}-g1", "ab".repeat(16)), 3, vec![]);
        let names = n.names().unwrap();
        let u = VmUids {
            vmm: 2_000_000_001,
            worker: 2_000_000_002,
            gid: 2_000_000_000,
        };
        let steps = up_plan(&names, vm_table(&n).unwrap(), tap_argvs(&names.tap, u));
        let at = |want: &dyn Fn(&UpStep) -> bool| steps.iter().position(want).expect("the step is there");
        let table = at(&|s| matches!(s, UpStep::Table(_)));
        let tap = at(&|s| matches!(s, UpStep::Ip(a) if a[..2] == ["tuntap", "add"]));
        let first_sysctl = at(&|s| matches!(s, UpStep::Sysctl(..)));
        let up = at(&|s| *s == UpStep::Ip(link_argv(&names.tap, true)));
        let uplink = at(&|s| *s == UpStep::Uplink);
        let fwd = at(&|s| *s == UpStep::Sysctl(forwarding_path(&names.tap), "1"));
        assert_eq!(table, 0, "the table first: {steps:?}");
        assert!(table < tap && tap < first_sysctl && first_sysctl < up && up < uplink && uplink < fwd, "{steps:?}");
        assert_eq!(fwd, steps.len() - 1, "the tap's forwarding last");
        assert_eq!(steps.iter().filter(|s| matches!(s, UpStep::Table(_))).count(), 1);
    }

    /// A VM going down takes its tap, then
    /// its table; a guard that listed the tap before and the tables after
    /// doesn't count that table as lost. A tap still there does.
    #[test]
    fn the_guard_forgets_a_table_whose_tap_went_with_it() {
        let set = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<BTreeSet<String>>();
        let bad = vec![("k2v000000000001".to_string(), "gone".to_string()), ("k2v000000000002".to_string(), "gone".to_string())];
        assert_eq!(still_bad(bad.clone(), &set(&["k2v000000000002"])), vec![bad[1].clone()]);
        assert!(still_bad(bad.clone(), &set(&[])).is_empty());
        let host = vec![(HOST_TABLE.to_string(), "gone".to_string())];
        assert_eq!(still_bad(host.clone(), &set(&[])), host, "the host table always counts");
    }

    #[test]
    fn a_lost_table_closes_everything_and_a_closed_vm_reopens_only_by_a_reload() {
        let ok = |t: &str| TapState {
            tap: t.into(),
            table: true,
            up: true,
            forwarding: true,
        };
        let a = "k2vf29c4549775c";
        assert_eq!(fix_for(&[], false, false, true), Fix::Nothing, "no VM: nothing to guard");
        assert_eq!(fix_for(&[ok(a)], true, true, false), Fix::Nothing);
        assert_eq!(fix_for(&[ok(a)], true, true, true), Fix::Rerender);
        assert_eq!(
            fix_for(&[TapState { table: false, ..ok(a) }], false, true, false),
            Fix::CloseAndReload {
                missing: vec![a.into(), HOST_TABLE.into()]
            }
        );
        assert_eq!(
            fix_for(&[ok(a)], false, true, true),
            Fix::CloseAndReload {
                missing: vec![HOST_TABLE.into()]
            }
        );
        // Closed (a root start; a failed reload): tables there, links down.
        assert_eq!(fix_for(&[TapState { up: false, ..ok(a) }], true, true, false), Fix::Reopen);
        assert_eq!(fix_for(&[TapState { forwarding: false, ..ok(a) }], true, true, false), Fix::Reopen);
        assert_eq!(fix_for(&[ok(a)], true, false, false), Fix::Reopen);
    }
}
