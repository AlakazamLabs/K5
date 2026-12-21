//! The ids of a pool VM, root side: every VM gets **three ids of its own**,
//! leased together for its life and never shared with another VM:
//! - `vmm`: the uid Firecracker runs as (the jailer drops to it);
//! - `worker`: the uid of its frame worker (`k2-node vm-worker`), a
//!   sibling, so a VMM escape and a worker compromise never share a uid;
//! - `gid`: the VM's **private group** (both uids' group). A group shared
//!   across VMs would let one VMM read another's group-readable files.
//!
//! The ids come from a dedicated range ([`VmIdRange`], root's `jobs.toml`),
//! far from the tenant and pool-user ranges and from systemd's dynamic
//! users, three per index. Indices are handed out **round the range** from
//! a cursor, so an index comes back as late as possible, and only once it
//! is **proven free** ([`prove_free`]): its last VM's unit isn't live, no
//! process runs as either uid (leftovers are killed first), and its last
//! jail tree is gone (Release deletes it; the VMM is chrooted there and the
//! worker opens no file, so their files can be nowhere else). An index that
//! isn't proven free is held, with the reason, and skipped. No id of the
//! range may be named in the passwd or group databases either.
//!
//! Two more rules:
//! - **A lost file never fails open.** With no lease file, root refuses
//!   ([`VM_LEASES_LOST`], [`read_leases_checked`]) while any `k2vm-*` unit
//!   is loaded or the jail base holds anything, until an operator resets
//!   it. And an index the file doesn't know is handed out only when no
//!   process runs as either of its uids.
//! - **What outlives the VM isn't theirs.** A lease records the files the
//!   VM used outside its jail that are kept (the account's cache images,
//!   [`set_kept`]); Release gives them back to root, and the index is not
//!   free while any of them is still owned by one of its ids. Otherwise a
//!   later VM with the same ids would own another account's cache file.
//!
//! A key can't have two VMs ([`lease`] refuses it): not while a lease for
//! it is unreleased, its unit is live in any state, or its jail dir exists.
//! The caller holds the executor's VM lock across [`lease`] and
//! [`write_leases`], and writes the file (0600, fsynced, its directory too)
//! before it makes anything with the ids.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use k2_node_proto::admin::AdminRefusal;
use serde::{Deserialize, Serialize};

use super::vm::{VmUids, VM_UNIT_PREFIX};

/// Root's lease state, in the executor's state dir.
pub const LEASE_FILE: &str = "vm-leases.json";
/// Ids per index: the VMM's uid, the worker's uid, the private gid.
pub const IDS_PER_VM: u32 = 3;
/// The range's default start: above every id a distribution, systemd or
/// a subordinate-id range (`/etc/subuid`, from 100000 in 65536 blocks for
/// the first ~30,000 users) hands out, and below 2^31 (some tools treat
/// ids as signed).
pub const DEFAULT_FIRST: u32 = 2_000_000_000;
/// Default indices: far more than VMs ever run on one host at once, so
/// the cursor takes days to come round.
pub const DEFAULT_SLOTS: u32 = 100_000;
/// The lowest start root accepts.
pub const FIRST_MIN: u32 = 1_000_000;
/// VMs running at once by default (`[microvm] max_vms`).
/// It fits any vm_range of a /24 or more (64 /30s), and at the default
/// 4,096 flows a VM plus the host's 65,536 it needs a conntrack table of
/// 196,608, below the 262,144 a large host has by default.
pub const DEFAULT_MAX_VMS: u32 = 32;
/// The most `max_vms` may be: a /16's /30s.
pub const MAX_VMS_MAX: u32 = 16_384;

/// No index is free (every one is leased or held).
pub const VM_IDS_EXHAUSTED: &str = "vm_ids_exhausted";
/// The key already has a VM, a unit or a jail dir.
pub const VM_KEY_IN_USE: &str = "vm_key_in_use";
/// The range in root's config is not usable.
pub const VM_IDS_BAD_RANGE: &str = "vm_ids_bad_range";
/// The lease file is gone while VMs may still run: an operator resets it.
pub const VM_LEASES_LOST: &str = "vm_leases_lost";
/// `[microvm] max_vms` VMs already run here.
pub const VM_HOST_FULL: &str = "vm_host_full";

/// The dedicated id range (root's `[microvm] ids`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VmIdRange {
    pub first: u32,
    pub slots: u32,
}

impl Default for VmIdRange {
    fn default() -> Self {
        VmIdRange {
            first: DEFAULT_FIRST,
            slots: DEFAULT_SLOTS,
        }
    }
}

impl VmIdRange {
    /// At least two indices, from [`FIRST_MIN`], every id below 2^31.
    pub fn check(&self) -> Result<(), AdminRefusal> {
        let last = (self.first as u64) + (self.slots as u64) * (IDS_PER_VM as u64) - 1;
        if self.first < FIRST_MIN || self.slots < 2 || last > i32::MAX as u64 {
            return Err(AdminRefusal::new(
                VM_IDS_BAD_RANGE,
                format!("[microvm] ids: first ≥ {FIRST_MIN}, at least 2 slots, all ids below 2^31"),
            ));
        }
        Ok(())
    }

    /// The three ids of `index`.
    pub fn ids(&self, index: u32) -> VmUids {
        let base = self.first + index * IDS_PER_VM;
        VmUids {
            vmm: base,
            worker: base + 1,
            gid: base + 2,
        }
    }

    pub fn contains(&self, id: u32) -> bool {
        id >= self.first && ((id - self.first) as u64) < (self.slots as u64) * (IDS_PER_VM as u64)
    }
}

/// One index as root keeps it. A field here is a promise to every k2-node
/// a host may be put back to: readers that refuse a field they don't know
/// are in use, so what this one adds is kept elsewhere (a VM's seat is on
/// its tap, [`super::vmnethost::VmNetHost::seats`]). This reader takes
/// fields it doesn't know.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmLease {
    /// The VM's key, its unit and its jail tree.
    pub key: String,
    pub unit: String,
    pub jail: PathBuf,
    pub leased_at: i64,
    /// Release ran (the VM is gone, its disks and jail deleted).
    #[serde(default)]
    pub released: bool,
    /// Why it wasn't proven free the last time it was looked at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<String>,
    /// Files the VM used outside its jail that outlive it (the account's
    /// cache images): none may stay owned by its ids.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept: Vec<PathBuf>,
    /// Each kept file's size when it was attached: Release truncates one
    /// that grew back to it (the VMM owns it while it runs).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub kept_sizes: BTreeMap<PathBuf, u64>,
    /// Whose VM it is, from its grant: `VmStop` and `VmRelease` must name
    /// both. Empty never matches.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub account: String,
    /// The workspace's cache key: a hash of the server's controller
    /// fingerprint and its workspace id ([`k2_node_proto::cache::ws_key`]),
    /// so it names the server too.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ws_key: String,
}

impl VmLease {
    /// The kept files with their attach-time sizes.
    pub fn kept_sized(&self) -> Vec<(PathBuf, u64)> {
        self.kept
            .iter()
            .map(|k| (k.clone(), self.kept_sizes.get(k).copied().unwrap_or(u64::MAX)))
            .collect()
    }
}

/// [`LEASE_FILE`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmLeaseFile {
    /// Where the next search starts.
    #[serde(default)]
    pub cursor: u32,
    /// Leases by index.
    #[serde(default)]
    pub leases: BTreeMap<u32, VmLease>,
}

impl VmLeaseFile {
    /// The unreleased lease of `key`, if any.
    pub fn live(&self, key: &str) -> Option<(u32, &VmLease)> {
        self.leases.iter().find(|(_, l)| !l.released && l.key == key).map(|(i, l)| (*i, l))
    }
}

/// May another VM run here? Refused ([`VM_HOST_FULL`]) when `max_vms`
/// live VMs hold a lease besides `key`'s.
pub fn room_for(f: &VmLeaseFile, key: &str, max_vms: u32) -> Result<(), AdminRefusal> {
    let others = f.leases.values().filter(|l| !l.released && l.key != key).count();
    if others as u64 >= u64::from(max_vms) {
        return Err(full(max_vms));
    }
    Ok(())
}

fn full(max_vms: u32) -> AdminRefusal {
    AdminRefusal::new(VM_HOST_FULL, format!("{max_vms} VMs already run here ([microvm] max_vms)"))
}

/// A seat (its /30 of `vm_range`) for a VM with a network: of the seats
/// below `max_vms` that no VM tap has (`up`), the one whose last VM left
/// longest ago (never used first, then the lowest). So a seat comes back
/// as late as the others allow, not to the next start (the VM's conntrack
/// mark and the flush at its release are what keep an ended VM's flows
/// from the next one, this only adds time). `left`: when each seat's last
/// VM left, as far as this process knows.
pub fn free_seat(max_vms: u32, up: &std::collections::BTreeSet<u32>, left: &BTreeMap<u32, std::time::Instant>) -> Result<u32, AdminRefusal> {
    (0..max_vms)
        .filter(|s| !up.contains(s))
        .min_by_key(|s| (left.get(s).copied(), *s))
        .ok_or_else(|| full(max_vms))
}

/// A VM's unit as root's sweep sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitRun {
    /// Not loaded.
    Gone,
    /// Loaded, but its process is over: exited (`RemainAfterExit` keeps
    /// it loaded), failed or inactive. It stays loaded until something
    /// stops it.
    Ended,
    /// Loaded and running, starting or stopping.
    Running,
}

/// What a lease looks at (the real one is root's; tests fake it).
pub trait VmProbe {
    /// The unit is loaded, in any state (unknown = live).
    fn unit_live(&self, unit: &str) -> bool;
    /// The unit as root sees it; `Err` when root can't read its state.
    /// Root's sweep releases a VM only when neither of its units runs and
    /// both are read; it stops an ended one first.
    fn unit_state(&self, unit: &str) -> Result<UnitRun, String> {
        Ok(if self.unit_live(unit) { UnitRun::Running } else { UnitRun::Gone })
    }
    /// Tell the units to stop (and forget a failure), without waiting.
    fn stop(&self, units: &[String]);
    /// Every process running as `uid`; an error if they can't be read:
    /// never none, which would prove a VM gone.
    fn pids(&self, uid: u32) -> Result<Vec<i32>, String>;
    /// SIGKILL `pid` if it still runs as `uid`.
    fn kill(&self, pid: i32, uid: u32);
    /// The path exists (no link followed; unknown = exists).
    fn exists(&self, path: &Path) -> bool;
    /// The passwd or group database names this id.
    fn id_named(&self, id: u32) -> bool;
    /// The path's owner and group, not following a link (`None`: missing;
    /// an error if they can't be read).
    fn owner(&self, path: &Path) -> Result<Option<(u32, u32)>, String>;
    /// Any `k2vm-*` unit is loaded, in any state (unknown = yes).
    fn any_vm_unit_loaded(&self) -> bool;
    /// The directory has any entry (missing = no; unknown = yes).
    fn has_entries(&self, dir: &Path) -> bool;
}

/// May `index` (last held by `l`) be used again? `Err(why)` if not.
pub fn prove_free(range: &VmIdRange, index: u32, l: &VmLease, probe: &dyn VmProbe) -> Result<(), String> {
    if !l.released {
        return Err(format!("{} is not released", l.key));
    }
    for unit in [l.unit.clone(), worker_unit(&l.key)] {
        if probe.unit_live(&unit) {
            return Err(format!("its last unit {unit} is still loaded"));
        }
    }
    let ids = range.ids(index);
    for uid in [ids.vmm, ids.worker] {
        let pids = probe.pids(uid)?;
        if !pids.is_empty() {
            for p in &pids {
                probe.kill(*p, uid);
            }
            let left = probe.pids(uid)?;
            if !left.is_empty() {
                return Err(format!("uid {uid} still runs process(es) {left:?}"));
            }
        }
    }
    if probe.exists(&l.jail) {
        return Err(format!("its last jail {} is still there", l.jail.display()));
    }
    for k in &l.kept {
        if let Some((uid, gid)) = probe.owner(k)? {
            if [ids.vmm, ids.worker].contains(&uid) || gid == ids.gid {
                return Err(format!("kept file {} is still owned by its ids", k.display()));
            }
        }
    }
    Ok(())
}

/// The jail tree of `key` under root's jail base (the jailer's layout).
pub fn jail_dir(jail_base: &Path, key: &str) -> PathBuf {
    jail_base.join("firecracker").join(key)
}

/// Lease an index for the VM of `key`. Refuses a key that has a VM
/// (unreleased lease, a loaded `k2vm-<key>` unit, or its jail dir), then
/// takes the first index from the cursor that is unused or proven free,
/// with no id named in passwd/group. Marks held indices with why.
pub fn lease(f: &mut VmLeaseFile, range: &VmIdRange, jail_base: &Path, key: &str, now: i64, probe: &dyn VmProbe) -> Result<(u32, VmUids), AdminRefusal> {
    range.check()?;
    if !super::vm::valid_vm_key(key) {
        return Err(AdminRefusal::new(k2_node_proto::admin::code::BAD_ARGS, "vm key: 1-64 of letters, digits and -"));
    }
    let unit = format!("{VM_UNIT_PREFIX}{key}.service");
    let jail = jail_dir(jail_base, key);
    if f.live(key).is_some() {
        return Err(AdminRefusal::new(VM_KEY_IN_USE, format!("{key} already has a VM")));
    }
    if probe.unit_live(&unit) {
        return Err(AdminRefusal::new(VM_KEY_IN_USE, format!("{unit} is loaded")));
    }
    if probe.exists(&jail) {
        return Err(AdminRefusal::new(VM_KEY_IN_USE, format!("{} exists", jail.display())));
    }
    let start = f.cursor % range.slots;
    // While nobody can say what runs, no index is free: said once, not
    // found out for each.
    probe.pids(range.ids(start).vmm).map_err(|e| AdminRefusal::new(k2_node_proto::admin::code::FAILED, e))?;
    for step in 0..range.slots {
        let i = (start + step) % range.slots;
        let ids = range.ids(i);
        if let Some(l) = f.leases.get(&i) {
            match prove_free(range, i, l, probe) {
                Ok(()) => {}
                Err(why) => {
                    if l.released {
                        f.leases.get_mut(&i).expect("present").held = Some(why);
                    }
                    continue;
                }
            }
        } else if [ids.vmm, ids.worker].iter().any(|u| probe.pids(*u).map_or(true, |p| !p.is_empty())) {
            // Not in the file, yet something runs as it: the file lost it.
            continue;
        }
        if [ids.vmm, ids.worker, ids.gid].iter().any(|id| probe.id_named(*id)) {
            continue;
        }
        f.leases.insert(
            i,
            VmLease {
                key: key.to_string(),
                unit,
                jail,
                leased_at: now,
                released: false,
                held: None,
                kept: Vec::new(),
                kept_sizes: BTreeMap::new(),
                account: String::new(),
                ws_key: String::new(),
            },
        );
        f.cursor = (i + 1) % range.slots;
        return Ok((i, ids));
    }
    Err(AdminRefusal::new(VM_IDS_EXHAUSTED, "no VM id index is free"))
}

/// Release ran for `key`: its index may come back once proven free.
pub fn release(f: &mut VmLeaseFile, key: &str) -> Option<u32> {
    let (i, _) = f.live(key)?;
    let l = f.leases.get_mut(&i).expect("present");
    l.released = true;
    Some(i)
}

/// The files `key`'s VM keeps outside its jail (from its plan's kept
/// disks) and their sizes, recorded before the VM starts.
pub fn set_kept(f: &mut VmLeaseFile, key: &str, kept: Vec<(PathBuf, u64)>) -> bool {
    let Some((i, _)) = f.live(key) else { return false };
    let l = f.leases.get_mut(&i).expect("present");
    l.kept = kept.iter().map(|(p, _)| p.clone()).collect();
    l.kept_sizes = kept.into_iter().collect();
    true
}

/// The frame worker's unit for `key` (it lives and dies with the VM's).
pub fn worker_unit(key: &str) -> String {
    format!("{}{key}.service", super::vm::WORKER_UNIT_PREFIX)
}

/// Record whose VM `key` is (its grant's account and ws_key).
pub fn set_owner(f: &mut VmLeaseFile, key: &str, account: &str, ws_key: &str) -> bool {
    let Some((i, _)) = f.live(key) else { return false };
    let l = f.leases.get_mut(&i).expect("present");
    l.account = account.to_string();
    l.ws_key = ws_key.to_string();
    true
}

/// [`read_leases`], but a missing file is accepted as empty only when no
/// VM can be running: no `k2vm-*` unit loaded and nothing in the jail base.
pub fn read_leases_checked(path: &Path, jail_base: &Path, probe: &dyn VmProbe) -> Result<VmLeaseFile, AdminRefusal> {
    leases_checked(path, Some(jail_base), probe)
}

/// [`read_leases_checked`] for root with no `[microvm]` (so no jail base
/// to look in): a missing file is accepted as empty
/// only while no `k2vm-*` unit is loaded.
pub fn read_leases_unconfigured(path: &Path, probe: &dyn VmProbe) -> Result<VmLeaseFile, AdminRefusal> {
    leases_checked(path, None, probe)
}

fn leases_checked(path: &Path, jail_base: Option<&Path>, probe: &dyn VmProbe) -> Result<VmLeaseFile, AdminRefusal> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => read_leases(path).map_err(|e| AdminRefusal::new(k2_node_proto::admin::code::FAILED, e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if probe.any_vm_unit_loaded() || jail_base.is_some_and(|j| probe.has_entries(&j.join("firecracker"))) {
                Err(AdminRefusal::new(
                    VM_LEASES_LOST,
                    format!(
                        "{} is missing while VMs may run (a k2vm unit is loaded or the jail base isn't empty): an operator must reset it",
                        path.display()
                    ),
                ))
            } else {
                Ok(VmLeaseFile::default())
            }
        }
        Err(e) => Err(AdminRefusal::new(k2_node_proto::admin::code::FAILED, format!("{}: {e}", path.display()))),
    }
}

pub fn read_leases(path: &Path) -> Result<VmLeaseFile, String> {
    match std::fs::read(path) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(VmLeaseFile::default()),
        Err(e) => Err(format!("read {}: {e}", path.display())),
    }
}

/// 0600, the file fsynced before the rename and the directory after, so a
/// crash never brings back an older lease set.
pub fn write_leases(path: &Path, f: &VmLeaseFile) -> Result<(), String> {
    let b = serde_json::to_vec_pretty(f).map_err(|e| e.to_string())?;
    crate::util::atomic_write(path, &b, 0o600)?;
    let dir = path.parent().ok_or_else(|| format!("{} has no parent", path.display()))?;
    std::fs::File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(|e| format!("sync {}: {e}", dir.display()))
}

/// The machine, as root sees it.
pub struct SystemVmProbe;

impl VmProbe for SystemVmProbe {
    fn unit_live(&self, unit: &str) -> bool {
        match super::jobs::unit_status(unit) {
            Ok(s) => s.loaded,
            Err(_) => true,
        }
    }

    fn unit_state(&self, unit: &str) -> Result<UnitRun, String> {
        super::jobs::unit_status(unit).map(|s| match (s.loaded, s.ended()) {
            (false, _) => UnitRun::Gone,
            (true, true) => UnitRun::Ended,
            (true, false) => UnitRun::Running,
        })
    }

    fn stop(&self, units: &[String]) {
        super::vmops::stop_units(units);
    }

    fn pids(&self, uid: u32) -> Result<Vec<i32>, String> {
        super::tenants::pids_checked(uid)
    }

    fn kill(&self, pid: i32, uid: u32) {
        super::tenants::kill_if_still(pid, uid);
        for _ in 0..20 {
            if super::tenants::pids_checked(uid).is_ok_and(|p| !p.contains(&pid)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    fn exists(&self, path: &Path) -> bool {
        match std::fs::symlink_metadata(path) {
            Ok(_) => true,
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        }
    }

    fn owner(&self, path: &Path) -> Result<Option<(u32, u32)>, String> {
        use std::os::unix::fs::MetadataExt;
        match std::fs::symlink_metadata(path) {
            Ok(m) => Ok(Some((m.uid(), m.gid()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    fn any_vm_unit_loaded(&self) -> bool {
        let (vm, worker) = (format!("{VM_UNIT_PREFIX}*"), format!("{}*", super::vm::WORKER_UNIT_PREFIX));
        match super::jobs::systemctl(&["list-units", "--all", "--plain", "--no-legend", &vm, &worker]) {
            Ok(out) => out.lines().any(|l| !l.trim().is_empty()),
            Err(_) => true,
        }
    }

    fn has_entries(&self, dir: &Path) -> bool {
        match std::fs::read_dir(dir) {
            Ok(mut d) => d.next().is_some(),
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        }
    }

    fn id_named(&self, id: u32) -> bool {
        let mut buf = vec![0 as libc::c_char; 16 * 1024];
        // SAFETY: the reentrant lookups write into structs and a buffer we
        // own, alive for each call.
        unsafe {
            let mut pw: libc::passwd = std::mem::zeroed();
            let mut pr: *mut libc::passwd = std::ptr::null_mut();
            let e = libc::getpwuid_r(id, &mut pw, buf.as_mut_ptr(), buf.len(), &mut pr);
            if e != 0 || !pr.is_null() {
                return true; // named, or unknown: keep it out
            }
            let mut gr: libc::group = std::mem::zeroed();
            let mut gp: *mut libc::group = std::ptr::null_mut();
            let e = libc::getgrgid_r(id, &mut gr, buf.as_mut_ptr(), buf.len(), &mut gp);
            e != 0 || !gp.is_null()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::{BTreeSet, HashMap};

    #[derive(Default)]
    struct Fake {
        live_units: BTreeSet<String>,
        pids: RefCell<HashMap<u32, Vec<i32>>>,
        unkillable: BTreeSet<u32>,
        paths: BTreeSet<PathBuf>,
        named: BTreeSet<u32>,
        owners: HashMap<PathBuf, (u32, u32)>,
        any_unit: bool,
        jail_entries: bool,
        /// `/proc` can't be read.
        no_proc: bool,
        /// Paths whose owner can't be read.
        no_owner: BTreeSet<PathBuf>,
    }

    impl VmProbe for Fake {
        fn unit_live(&self, unit: &str) -> bool {
            self.live_units.contains(unit)
        }
        fn stop(&self, _units: &[String]) {}
        fn pids(&self, uid: u32) -> Result<Vec<i32>, String> {
            if self.no_proc {
                return Err("planted: /proc".into());
            }
            Ok(self.pids.borrow().get(&uid).cloned().unwrap_or_default())
        }
        fn kill(&self, _pid: i32, uid: u32) {
            if !self.unkillable.contains(&uid) {
                self.pids.borrow_mut().remove(&uid);
            }
        }
        fn exists(&self, path: &Path) -> bool {
            self.paths.contains(path)
        }
        fn id_named(&self, id: u32) -> bool {
            self.named.contains(&id)
        }
        fn owner(&self, path: &Path) -> Result<Option<(u32, u32)>, String> {
            if self.no_owner.contains(path) {
                return Err("planted: owner".into());
            }
            Ok(self.owners.get(path).copied())
        }
        fn any_vm_unit_loaded(&self) -> bool {
            self.any_unit
        }
        fn has_entries(&self, _dir: &Path) -> bool {
            self.jail_entries
        }
    }

    /// What can't be read proves nothing free: no index goes out while the
    /// processes can't be read, and one whose kept file's owner can't be
    /// read stays held.
    #[test]
    fn what_can_t_be_read_never_proves_an_index_free() {
        let r = small();
        let mut p = Fake::default();
        let mut f = VmLeaseFile::default();
        let (i, _) = lease(&mut f, &r, base(), "a-g1", 1, &p).unwrap();
        let k = PathBuf::from("/srv/k2-vm/caches/a");
        set_kept(&mut f, "a-g1", vec![(k.clone(), 1)]);
        release(&mut f, "a-g1");
        let l = f.leases[&i].clone();
        assert_eq!(prove_free(&r, i, &l, &p), Ok(()));
        p.no_proc = true;
        assert!(prove_free(&r, i, &l, &p).unwrap_err().contains("/proc"));
        let before = f.clone();
        let e = lease(&mut f, &r, base(), "b-g1", 2, &p).unwrap_err();
        assert!(e.message.contains("/proc"), "{e:?}");
        assert_eq!(f, before, "no lease is made");
        p.no_proc = false;
        p.no_owner.insert(k);
        assert!(prove_free(&r, i, &l, &p).unwrap_err().contains("owner"));
        // The machine's own probe: a path that is there and can't be read.
        let f = std::env::temp_dir().join(format!("k2-vmlease-owner-{}", std::process::id()));
        std::fs::write(&f, "").unwrap();
        assert!(SystemVmProbe.owner(&f).unwrap().is_some());
        assert!(SystemVmProbe.owner(&f.join("x")).is_err(), "not a folder");
        std::fs::remove_file(&f).unwrap();
        assert_eq!(SystemVmProbe.owner(&f), Ok(None));
    }

    #[test]
    fn a_lost_file_never_hands_out_a_live_vms_ids() {
        let r = small();
        let dir = std::env::temp_dir().join(format!("k2-vmlease-lost-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(LEASE_FILE);
        let mut p = Fake::default();
        let mut f = VmLeaseFile::default();
        let (_, live) = lease(&mut f, &r, base(), "a-g1", 1, &p).unwrap();
        write_leases(&path, &f).unwrap();
        // Its VM runs: a unit is loaded, the jail is there, the VMM and the
        // worker run as its uids. Then the file is deleted.
        p.any_unit = true;
        p.jail_entries = true;
        p.pids.borrow_mut().insert(live.vmm, vec![10]);
        p.pids.borrow_mut().insert(live.worker, vec![11]);
        p.unkillable = [live.vmm, live.worker].into();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(read_leases_checked(&path, base(), &p).unwrap_err().code, VM_LEASES_LOST);
        // Even read without the check (an empty set), the next lease skips
        // the index whose uids still run.
        let mut empty = VmLeaseFile::default();
        let (i, ids) = lease(&mut empty, &r, base(), "b-g1", 2, &p).unwrap();
        assert_ne!(i, 0);
        assert_ne!(ids, live);
        // With no VM anywhere, a missing file is simply empty.
        let quiet = Fake::default();
        assert_eq!(read_leases_checked(&path, base(), &quiet).unwrap(), VmLeaseFile::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Root with no `[microvm]` (no jail base to look in) reads the file
    /// checked too: lost while a VM unit is loaded is refused, so its start
    /// removes nothing of a live VM's network.
    #[test]
    fn with_no_config_a_lost_file_while_a_unit_is_loaded_is_refused() {
        let dir = std::env::temp_dir().join(format!("k2-vmlease-unconf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(LEASE_FILE);
        let loaded = Fake {
            any_unit: true,
            ..Default::default()
        };
        assert_eq!(read_leases_unconfigured(&path, &loaded).unwrap_err().code, VM_LEASES_LOST);
        // The jail base isn't looked at (there is none without [microvm]).
        let jail = Fake {
            jail_entries: true,
            ..Default::default()
        };
        assert_eq!(read_leases_unconfigured(&path, &jail).unwrap(), VmLeaseFile::default());
        assert_eq!(read_leases_unconfigured(&path, &Fake::default()).unwrap(), VmLeaseFile::default());
        // A file there is read as is.
        let mut f = VmLeaseFile::default();
        lease(&mut f, &small(), base(), "a-g1", 1, &Fake::default()).unwrap();
        write_leases(&path, &f).unwrap();
        assert_eq!(read_leases_unconfigured(&path, &loaded).unwrap(), f);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_kept_file_still_owned_by_the_ids_holds_the_index() {
        let r = small();
        let mut f = VmLeaseFile::default();
        let mut p = Fake::default();
        let (_, ids) = lease(&mut f, &r, base(), "a-g1", 1, &p).unwrap();
        let cache = PathBuf::from("/srv/k2-vm/caches/acct-1/0123456789abcdef/cargo.ext4");
        assert!(set_kept(&mut f, "a-g1", vec![(cache.clone(), 2048)]));
        assert_eq!(f.live("a-g1").unwrap().1.kept_sized(), vec![(cache.clone(), 2048)]);
        release(&mut f, "a-g1");
        for (uid, gid) in [(ids.vmm, 0), (ids.worker, 0), (0, ids.gid)] {
            p.owners.insert(cache.clone(), (uid, gid));
            f.cursor = 0;
            for k in ["b-g1", "c-g1", "d-g1"] {
                let _ = lease(&mut f, &r, base(), k, 2, &p);
            }
            assert!(f.leases[&0].held.as_deref().unwrap().contains("kept file"), "{uid}/{gid}");
            assert_eq!(f.leases[&0].key, "a-g1");
            for k in ["b-g1", "c-g1", "d-g1"] {
                release(&mut f, k);
            }
        }
        // Given back to root: the index is free again.
        p.owners.insert(cache, (0, 0));
        f.cursor = 0;
        assert_eq!(lease(&mut f, &r, base(), "e-g1", 3, &p).unwrap(), (0, ids));
    }

    fn small() -> VmIdRange {
        VmIdRange {
            first: 2_000_000_000,
            slots: 4,
        }
    }
    fn base() -> &'static Path {
        Path::new("/srv/k2-vm/jail")
    }

    #[test]
    fn every_vm_gets_three_ids_no_other_vm_has() {
        let r = VmIdRange::default();
        r.check().unwrap();
        let mut seen = BTreeSet::new();
        for i in [0, 1, 2, 77, r.slots - 1] {
            let ids = r.ids(i);
            assert!(ids.vmm != ids.worker && ids.worker != ids.gid && ids.vmm != ids.gid);
            for id in [ids.vmm, ids.worker, ids.gid] {
                assert!(r.contains(id));
                assert!(seen.insert(id), "id {id} shared");
                assert!(id <= i32::MAX as u32);
            }
        }
        assert!(!r.contains(r.first - 1) && !r.contains(r.first + r.slots * IDS_PER_VM));
        // Far from the tenant range.
        assert!(!r.contains(k2_node_proto::share::TENANT_UID_LAST));
    }

    #[test]
    fn bad_ranges_are_refused() {
        for r in [
            VmIdRange { first: 1000, slots: 10 },
            VmIdRange {
                first: 2_000_000_000,
                slots: 1,
            },
            VmIdRange {
                first: 2_147_000_000,
                slots: 1_000_000,
            },
        ] {
            assert_eq!(r.check().unwrap_err().code, VM_IDS_BAD_RANGE, "{r:?}");
        }
    }

    #[test]
    fn two_live_leases_never_share_an_id() {
        let mut f = VmLeaseFile::default();
        let p = Fake::default();
        let (i1, a) = lease(&mut f, &small(), base(), "k1-g1", 1, &p).unwrap();
        let (i2, b) = lease(&mut f, &small(), base(), "k2-g1", 2, &p).unwrap();
        assert_ne!(i1, i2);
        let ids: BTreeSet<u32> = [a.vmm, a.worker, a.gid, b.vmm, b.worker, b.gid].into();
        assert_eq!(ids.len(), 6);
    }

    #[test]
    fn a_key_has_at_most_one_vm() {
        let mut f = VmLeaseFile::default();
        let mut p = Fake::default();
        lease(&mut f, &small(), base(), "k1-g1", 1, &p).unwrap();
        assert_eq!(lease(&mut f, &small(), base(), "k1-g1", 2, &p).unwrap_err().code, VM_KEY_IN_USE);
        // A loaded unit or a jail dir for the key, with no lease of ours.
        p.live_units.insert("k2vm-k9-g1.service".into());
        assert_eq!(lease(&mut f, &small(), base(), "k9-g1", 3, &p).unwrap_err().code, VM_KEY_IN_USE);
        p.live_units.clear();
        p.paths.insert(jail_dir(base(), "k8-g1"));
        assert_eq!(lease(&mut f, &small(), base(), "k8-g1", 4, &p).unwrap_err().code, VM_KEY_IN_USE);
        // A bad key never reaches a path.
        assert!(lease(&mut f, &small(), base(), "../x", 5, &p).is_err());
    }

    #[test]
    fn indices_go_round_and_come_back_only_proven_free() {
        let r = small();
        let mut f = VmLeaseFile::default();
        let mut p = Fake::default();
        let (i0, ids0) = lease(&mut f, &r, base(), "a-g1", 1, &p).unwrap();
        assert_eq!(i0, 0);
        release(&mut f, "a-g1").unwrap();
        // The cursor moves on: the next VM gets index 1, not 0 again.
        assert_eq!(lease(&mut f, &r, base(), "b-g1", 2, &p).unwrap().0, 1);
        assert_eq!(lease(&mut f, &r, base(), "c-g1", 3, &p).unwrap().0, 2);
        assert_eq!(lease(&mut f, &r, base(), "d-g1", 4, &p).unwrap().0, 3);
        // Round again: index 0 is released, but its jail is still there.
        p.paths.insert(jail_dir(base(), "a-g1"));
        assert_eq!(lease(&mut f, &r, base(), "e-g1", 5, &p).unwrap_err().code, VM_IDS_EXHAUSTED);
        assert!(f.leases[&0].held.as_deref().unwrap().contains("jail"));
        // Jail gone, but a process of its VMM uid that won't die.
        p.paths.clear();
        p.pids.borrow_mut().insert(ids0.vmm, vec![42]);
        p.unkillable.insert(ids0.vmm);
        assert_eq!(lease(&mut f, &r, base(), "e-g1", 6, &p).unwrap_err().code, VM_IDS_EXHAUSTED);
        assert!(f.leases[&0].held.as_deref().unwrap().contains("still runs"));
        // A leftover that does die is killed, and the index is free.
        p.unkillable.clear();
        let (i, ids) = lease(&mut f, &r, base(), "e-g1", 7, &p).unwrap();
        assert_eq!((i, ids), (0, ids0));
        assert!(p.pids(ids0.vmm).unwrap().is_empty());
        assert_eq!(f.leases[&0].key, "e-g1");
        assert_eq!(f.leases[&0].held, None);
    }

    #[test]
    fn a_loaded_unit_or_a_named_id_keeps_an_index_out() {
        let r = small();
        let mut f = VmLeaseFile::default();
        let mut p = Fake::default();
        lease(&mut f, &r, base(), "a-g1", 1, &p).unwrap();
        release(&mut f, "a-g1");
        f.cursor = 0;
        p.live_units.insert("k2vm-a-g1.service".into());
        assert_eq!(lease(&mut f, &r, base(), "b-g1", 2, &p).unwrap().0, 1);
        // Index 2's gid is named in /etc/group: skipped.
        p.named.insert(r.ids(2).gid);
        assert_eq!(lease(&mut f, &r, base(), "c-g1", 3, &p).unwrap().0, 3);
    }

    /// A VM past max_vms is refused with a stable code; a released VM
    /// makes room.
    #[test]
    fn a_vm_past_max_vms_has_no_room() {
        let r = VmIdRange {
            first: 2_000_000_000,
            slots: 100,
        };
        let p = Fake::default();
        let mut f = VmLeaseFile {
            cursor: 57,
            ..Default::default()
        };
        for k in ["a-g1", "b-g1"] {
            lease(&mut f, &r, base(), k, 1, &p).unwrap();
            room_for(&f, k, 2).unwrap();
        }
        lease(&mut f, &r, base(), "c-g1", 3, &p).unwrap();
        assert_eq!(room_for(&f, "c-g1", 2).unwrap_err().code, VM_HOST_FULL);
        release(&mut f, "a-g1");
        room_for(&f, "c-g1", 2).unwrap();
    }

    /// A seat (its /30) doesn't go to the very next start: of the seats no
    /// tap has, the one never used, else the one whose VM left longest ago.
    #[test]
    fn seats_rotate_by_when_their_vm_left() {
        let t0 = std::time::Instant::now();
        let at = |s: u64| t0 + std::time::Duration::from_secs(s);
        let up = |v: &[u32]| v.iter().copied().collect::<std::collections::BTreeSet<u32>>();
        let mut left = BTreeMap::new();
        assert_eq!(free_seat(4, &up(&[]), &left).unwrap(), 0);
        left.insert(1, at(100));
        left.insert(0, at(200));
        assert_eq!(free_seat(4, &up(&[2]), &left).unwrap(), 3, "never used, though 0 is lower");
        assert_eq!(free_seat(4, &up(&[2, 3]), &left).unwrap(), 1, "left first, not the one just left");
        assert_eq!(free_seat(4, &up(&[1, 2, 3]), &left).unwrap(), 0);
        assert_eq!(free_seat(4, &up(&[0, 1, 2, 3, 900]), &left).unwrap_err().code, VM_HOST_FULL);
    }

    /// The lease file holds only the fields every k2-node reads that a host
    /// may be put back to (some refuse any other), and this reader takes a
    /// file with fields it doesn't know.
    #[test]
    fn the_lease_file_reads_both_ways_across_versions() {
        const FIELDS: [&str; 10] = ["key", "unit", "jail", "leased_at", "released", "held", "kept", "kept_sizes", "account", "ws_key"];
        let mut f = VmLeaseFile::default();
        let (i, _) = lease(&mut f, &small(), base(), "a-g1", 1, &Fake::default()).unwrap();
        set_kept(&mut f, "a-g1", vec![("/srv/c.ext4".into(), 7)]);
        set_owner(&mut f, "a-g1", "acct", "ws");
        release(&mut f, "a-g1");
        f.leases.get_mut(&i).unwrap().held = Some("why".into());
        let mut v = serde_json::to_value(&f).unwrap();
        assert_eq!(v.as_object().unwrap().keys().collect::<Vec<_>>(), ["cursor", "leases"]);
        let mut keys: Vec<&str> = v["leases"]["0"].as_object().unwrap().keys().map(String::as_str).collect();
        let mut want = FIELDS;
        keys.sort_unstable();
        want.sort_unstable();
        assert_eq!(keys, want, "a new field would strand a host that is put back");
        v["leases"]["0"]["seat"] = serde_json::json!(3);
        v["later"] = serde_json::json!({"x": 1});
        assert_eq!(serde_json::from_value::<VmLeaseFile>(v).unwrap(), f);
    }

    #[test]
    fn the_system_probe_sees_named_ids() {
        // root (0) is named everywhere; an id deep in the default range isn't.
        assert!(SystemVmProbe.id_named(0));
        assert!(!SystemVmProbe.id_named(DEFAULT_FIRST + 12_345));
        assert!(SystemVmProbe.exists(Path::new("/")));
        assert!(!SystemVmProbe.exists(Path::new("/nonexistent-k2-vm-jail")));
    }

    #[test]
    fn the_file_round_trips_strictly() {
        let mut f = VmLeaseFile::default();
        lease(&mut f, &small(), base(), "a-g1", 1, &Fake::default()).unwrap();
        let dir = std::env::temp_dir().join(format!("k2-vmlease-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(LEASE_FILE);
        write_leases(&p, &f).unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(read_leases(&p).unwrap(), f);
        std::fs::write(&p, b"{\"leases\": {\"0\": {}}}").unwrap();
        assert!(read_leases(&p).is_err(), "a lease without its key");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
