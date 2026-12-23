//! The service's settings (TOML) and its two key files.
//!
//! Fail closed: a config someone else can write, a listen address that
//! isn't loopback or a Unix socket, an unknown setting, or a key file that
//! isn't 0600 and ours stops the service before it listens.

use std::io::Read;
use std::net::SocketAddr;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use k2_node::admin::vm::VmSize;
use k2_node_proto::crypto::SigningKey;
use serde::Deserialize;
use zeroize::{Zeroize, Zeroizing};

use crate::sched::Capacity;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// `127.0.0.1:8787`, `[::1]:8787` or `unix:/run/k5c/k5c.sock`.
    pub listen: String,
    pub data_dir: PathBuf,
    /// Root's executor.
    #[serde(default = "default_executor")]
    pub executor_socket: PathBuf,
    /// This host as root's `[microvm] host` names it.
    pub host_id: String,
    pub grant_key_file: PathBuf,
    /// The kid root pinned for that key.
    pub grant_kid: String,
    pub pepper_file: PathBuf,
    /// The image version every run gets.
    pub image: String,
    pub capacity: CapacityCfg,
    #[serde(default)]
    pub limits: Limits,
    #[serde(default)]
    pub prices: Prices,
}

/// What all VMs together may use.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapacityCfg {
    /// Memory is never oversold.
    pub mem_mib: u64,
    /// The host's CPU threads for VMs; each is sold `cpu_oversub` times.
    pub vcpus: u64,
    #[serde(default = "default_oversub")]
    pub cpu_oversub: u64,
    /// What one VM costs beside its own memory, counted only while root's
    /// Ready doesn't say each size's memory (a k2-node that doesn't); then
    /// root's `mem_overhead_mib`.
    #[serde(default = "default_overhead")]
    pub vm_overhead_mib: u64,
    /// VMs at once: root's `[microvm] max_vms`, which its Ready doesn't
    /// say. The default is root's own.
    #[serde(default = "default_max_vms")]
    pub max_vms: u64,
    /// XL VMs at once (0: none here), so they can't take all the memory
    /// the smaller sizes share. Each still needs its memory too.
    #[serde(default = "default_max_xl")]
    pub max_xl: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Limits {
    /// Per account: VMs at once, runs waiting, requests a minute.
    pub running: usize,
    pub queued: usize,
    pub requests_per_min: u32,
    /// Per run.
    pub source_bytes: u64,
    pub log_bytes: u64,
    /// Sources on disk at once, uploads going on included: in all, and per
    /// account. A source goes once its VM has it, or at its run's end.
    pub source_disk_bytes: u64,
    pub source_disk_per_account: u64,
    /// Logs on disk at once, in all and per account: past either, the
    /// oldest ended runs' logs go before `keep_hours` ([`crate::logdisk`]).
    pub log_disk_bytes: u64,
    pub log_disk_per_account: u64,
    /// Free space the data dir's file system keeps: below it, no new run
    /// and no upload is taken, and no log grows.
    pub min_free_bytes: u64,
    /// A run's source and log are deleted this long after its end.
    pub keep_hours: u64,
    /// A run's record is deleted this long after its end (1-3650). The
    /// ledger is never deleted.
    pub keep_run_days: u64,
    /// Ended runs' records kept per account, the newest: with the bound on
    /// argv, what an account can fill the database with.
    pub keep_runs: usize,
    /// The whole service.
    pub max_connections: usize,
    /// Long requests at once per account (log streams and uploads), so one
    /// account can't hold every connection.
    pub streams_per_account: usize,
    /// Connections at once per account, whatever they ask or don't: from
    /// the first request with its token until the connection closes.
    pub connections_per_account: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            running: 7,
            queued: 50,
            requests_per_min: 600,
            source_bytes: 2 << 30,
            log_bytes: 64 << 20,
            source_disk_bytes: 64 << 30,
            source_disk_per_account: 16 << 30,
            log_disk_bytes: 128 << 30,
            log_disk_per_account: 16 << 30,
            min_free_bytes: 64 << 30,
            keep_hours: 24,
            keep_run_days: 30,
            keep_runs: 10_000,
            max_connections: 256,
            streams_per_account: 16,
            connections_per_account: 32,
        }
    }
}

/// Micro-dollars per hour. `xl` is twice `l`, set or not.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Prices {
    pub s: u64,
    pub m: u64,
    pub l: u64,
    pub xl: Option<u64>,
}

impl Prices {
    pub fn of(&self, size: VmSize) -> u64 {
        match size {
            VmSize::S => self.s,
            VmSize::M => self.m,
            VmSize::L => self.l,
            VmSize::Xl => self.xl.unwrap_or(self.l.saturating_mul(2)),
        }
    }
}

fn default_executor() -> PathBuf {
    "/run/k2-node-admin.sock".into()
}
fn default_oversub() -> u64 {
    2
}
fn default_overhead() -> u64 {
    128
}
fn default_max_vms() -> u64 {
    u64::from(k2_node::admin::vmlease::DEFAULT_MAX_VMS)
}
fn default_max_xl() -> u64 {
    4
}

/// Where the service listens: never an address another machine can reach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listen {
    Tcp(SocketAddr),
    Unix(PathBuf),
}

impl Listen {
    pub fn parse(s: &str) -> Result<Self, String> {
        if let Some(p) = s.strip_prefix("unix:") {
            return plain_path("listen: unix:", Path::new(p)).map(|_| Listen::Unix(p.into()));
        }
        let a: SocketAddr = s.parse().map_err(|_| "listen: a loopback address with a port, or unix:/path".to_string())?;
        if !a.ip().is_loopback() {
            return Err(format!("listen: {a} isn't a loopback address; TLS ends in front of this service"));
        }
        Ok(Listen::Tcp(a))
    }
}

/// Absolute, and no `..`: the same file wherever the service is started.
fn plain_path(what: &str, p: &Path) -> Result<(), String> {
    if !p.is_absolute() || p.components().any(|c| c == std::path::Component::ParentDir) {
        return Err(format!("{what}: an absolute path without .."));
    }
    Ok(())
}

/// The largest config or key file.
const FILE_MAX: u64 = 64 * 1024;

pub(crate) fn euid() -> u32 {
    // SAFETY: a plain getter.
    unsafe { libc::geteuid() }
}

/// A small regular file, opened without following a link and checked on
/// the opened file. The error never holds its content.
fn read_checked(p: &Path, ok: impl Fn(u32, u32) -> Result<(), String>) -> Result<String, String> {
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let m = f.metadata().map_err(|e| format!("{}: {e}", p.display()))?;
    if !m.is_file() {
        return Err(format!("{}: not a regular file", p.display()));
    }
    ok(m.uid(), m.mode() & 0o7777).map_err(|e| format!("{}: {e}", p.display()))?;
    let mut s = String::new();
    f.take(FILE_MAX + 1).read_to_string(&mut s).map_err(|_| format!("{}: unreadable or not text", p.display()))?;
    // Never a part of it: what is cut off could be the prices.
    if s.len() as u64 > FILE_MAX {
        return Err(format!("{}: over {FILE_MAX} bytes", p.display()));
    }
    Ok(s)
}

/// A key file: ours, and exactly 0600.
fn read_secret(p: &Path) -> Result<String, String> {
    read_checked(p, |uid, mode| {
        if uid != euid() {
            return Err(format!("owned by uid {uid}; it must be this service's own"));
        }
        if mode != 0o600 {
            return Err(format!("mode {mode:o}; it must be 600"));
        }
        Ok(())
    })
}

impl Config {
    /// Root's file, or our own, that nobody else can write.
    pub fn load(p: &Path) -> Result<Self, String> {
        let text = read_checked(p, |uid, mode| {
            if uid != 0 && uid != euid() {
                return Err(format!("owned by uid {uid}; it must be root's or this service's own"));
            }
            if mode & 0o022 != 0 {
                return Err(format!("mode {mode:o}: others can write it"));
            }
            Ok(())
        })?;
        let c: Config = toml::from_str(&text).map_err(|e| format!("{}: {}", p.display(), e.message()))?;
        c.check().map_err(|e| format!("{}: {e}", p.display()))?;
        Ok(c)
    }

    fn check(&self) -> Result<(), String> {
        Listen::parse(&self.listen)?;
        for (what, p) in [("data_dir", &self.data_dir), ("executor_socket", &self.executor_socket), ("grant_key_file", &self.grant_key_file), ("pepper_file", &self.pepper_file)] {
            plain_path(what, p)?;
        }
        // Bounds far past any host, so no sum of these can overflow.
        for (what, n, max) in [("mem_mib", self.capacity.mem_mib, 1 << 30), ("vcpus", self.capacity.vcpus, 1 << 20), ("vm_overhead_mib", self.capacity.vm_overhead_mib, 1 << 20)] {
            if !(1..=max).contains(&n) {
                return Err(format!("capacity.{what}: 1-{max}"));
            }
        }
        if !(1..=u64::from(k2_node::admin::vmlease::MAX_VMS_MAX)).contains(&self.capacity.max_vms) {
            return Err(format!("capacity.max_vms: 1-{} (root's [microvm] max_vms)", k2_node::admin::vmlease::MAX_VMS_MAX));
        }
        if self.capacity.max_xl > u64::from(k2_node::admin::vmlease::MAX_VMS_MAX) {
            return Err(format!("capacity.max_xl: 0-{}", k2_node::admin::vmlease::MAX_VMS_MAX));
        }
        if !(1..=8).contains(&self.capacity.cpu_oversub) {
            return Err("capacity.cpu_oversub: 1-8".into());
        }
        if self.limits.running == 0 || self.limits.queued == 0 || self.limits.requests_per_min == 0 || self.limits.max_connections == 0 {
            return Err("limits: running, queued, requests_per_min and max_connections are at least 1".into());
        }
        if !(1..=8760).contains(&self.limits.keep_hours) {
            return Err("limits.keep_hours: 1-8760".into());
        }
        let l = &self.limits;
        if !(1..=l.source_disk_per_account).contains(&l.source_bytes) || l.source_disk_per_account > l.source_disk_bytes {
            return Err("limits: 1 <= source_bytes <= source_disk_per_account <= source_disk_bytes".into());
        }
        if !(1..=l.log_disk_per_account).contains(&l.log_bytes) || l.log_disk_per_account > l.log_disk_bytes {
            return Err("limits: 1 <= log_bytes <= log_disk_per_account <= log_disk_bytes".into());
        }
        if l.streams_per_account == 0 {
            return Err("limits.streams_per_account: at least 1".into());
        }
        if l.connections_per_account == 0 {
            return Err("limits.connections_per_account: at least 1".into());
        }
        if !(1..=3650).contains(&self.limits.keep_run_days) {
            return Err("limits.keep_run_days: 1-3650".into());
        }
        if !(1..=1_000_000).contains(&l.keep_runs) {
            return Err("limits.keep_runs: 1-1000000".into());
        }
        let prices = VmSize::ALL.map(|s| self.prices.of(s));
        if prices.iter().any(|p| *p > 1_000_000_000) {
            return Err("prices: micro-dollars per hour, at most 1000 dollars".into());
        }
        if prices[3] != 2 * prices[2] {
            return Err("prices.xl: twice l".into());
        }
        Ok(())
    }

    pub fn cap(&self) -> Capacity {
        Capacity {
            mem_mib: self.capacity.mem_mib,
            vcpus: self.capacity.vcpus * self.capacity.cpu_oversub,
            overhead_mib: self.capacity.vm_overhead_mib,
            max_vms: self.capacity.max_vms,
            max_xl: self.capacity.max_xl,
        }
    }

    /// The data dir: made 0700, and refused unless it is ours and closed to
    /// everyone else. So the admin commands run as the service's user too,
    /// and never leave root's files in it.
    pub fn open_data_dir(&self) -> Result<(), String> {
        let d = &self.data_dir;
        if !d.exists() {
            k2_node::util::mkdir_mode(d, 0o700)?;
        }
        let m = std::fs::symlink_metadata(d).map_err(|e| format!("{}: {e}", d.display()))?;
        if !m.is_dir() || m.uid() != euid() || m.mode() & 0o077 != 0 {
            return Err(format!("{}: must be a folder of this user's, mode 700 (run this as the service's user)", d.display()));
        }
        for sub in ["src", "logs"] {
            k2_node::util::mkdir_mode(&d.join(sub), 0o700)?;
        }
        Ok(())
    }

    pub fn db(&self) -> PathBuf {
        self.data_dir.join("k5c.sqlite")
    }

    pub fn grant_key(&self) -> Result<SigningKey, String> {
        // A parse error could quote the file: say only that it failed.
        SigningKey::from_pkcs8_pem(&Zeroizing::new(read_secret(&self.grant_key_file)?)).map_err(|_| format!("{}: not a P-256 PKCS#8 PEM key", self.grant_key_file.display()))
    }

    pub fn pepper(&self) -> Result<Pepper, String> {
        let s = Zeroizing::new(read_secret(&self.pepper_file)?);
        let s = s.trim();
        // 32 random bytes, as hex: 32 characters could be half of that.
        if s.len() < 64 {
            return Err(format!("{}: at least 64 characters (try: openssl rand -hex 32)", self.pepper_file.display()));
        }
        Ok(Pepper(s.as_bytes().to_vec()))
    }
}

/// The key of every token's HMAC. No `Debug`, so it can't be printed;
/// wiped when dropped.
pub struct Pepper(pub(crate) Vec<u8>);

impl Drop for Pepper {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn text(listen: &str) -> String {
        format!(
            "listen = \"{listen}\"\ndata_dir = \"/var/lib/k5c\"\nhost_id = \"h1\"\ngrant_key_file = \"/etc/k5c/grant.pem\"\ngrant_kid = \"k1\"\npepper_file = \"/etc/k5c/pepper\"\nimage = \"2026.12.17-1\"\n[capacity]\nmem_mib = 65536\nvcpus = 48\n"
        )
    }

    fn file(tag: &str, body: &str, mode: u32) -> PathBuf {
        let p = k2_node::util::temp_dir(tag).join("f");
        std::fs::write(&p, body).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        p
    }

    #[test]
    fn the_defaults_are_the_contract_s() {
        let c = Config::load(&file("cfg-ok", &text("127.0.0.1:8787"), 0o600)).unwrap();
        assert_eq!((c.limits.running, c.limits.queued, c.limits.source_bytes), (7, 50, 2 << 30));
        assert_eq!(c.cap(), Capacity { mem_mib: 65536, vcpus: 96, overhead_mib: 128, max_vms: 32, max_xl: 4 });
        assert_eq!(c.capacity.max_vms, u64::from(k2_node::admin::vmlease::DEFAULT_MAX_VMS), "root's own default");
        for bad in ["0", "16385"] {
            let t = text("127.0.0.1:1").replace("vcpus = 48\n", &format!("vcpus = 48\nmax_vms = {bad}\n"));
            assert!(Config::load(&file("cfg-max-vms", &t, 0o600)).unwrap_err().contains("max_vms"), "{bad}");
        }
        assert_eq!((c.prices.of(VmSize::L), c.prices.of(VmSize::Xl)), (0, 0));
        assert_eq!(c.capacity.max_xl, 4);
        assert_eq!((c.limits.keep_hours, c.limits.keep_run_days), (24, 30), "logs a day, records a month");
        for (days, ok) in [("0", false), ("1", true), ("3650", true), ("3651", false)] {
            let t = format!("{}[limits]\nkeep_run_days = {days}\n", text("127.0.0.1:1"));
            let r = Config::load(&file("cfg-keep-days", &t, 0o600));
            assert_eq!(r.is_ok(), ok, "{days}: {:?}", r.err());
            if !ok {
                assert!(r.unwrap_err().contains("keep_run_days"), "{days}");
            }
        }
        assert_eq!(c.executor_socket, Path::new("/run/k2-node-admin.sock"));
    }

    /// Settings that would stop every run, overflow a sum or mean another
    /// file are refused at the start.
    #[test]
    fn settings_that_can_t_work_are_refused() {
        let load = |t: &str| Config::load(&file("cfg-bounds", t, 0o600));
        let base = text("127.0.0.1:1");
        for (from, to, what) in [
            ("mem_mib = 65536", "mem_mib = 0", "mem_mib"),
            ("vcpus = 48", "vcpus = 0", "vcpus"),
            ("vcpus = 48", "vcpus = 9223372036854775807", "vcpus"),
            ("vcpus = 48", "vcpus = 48\nvm_overhead_mib = 0", "vm_overhead_mib"),
            ("vcpus = 48", "vcpus = 48\nvm_overhead_mib = 9223372036854775807", "vm_overhead_mib"),
            ("vcpus = 48", "vcpus = 48\n[limits]\nqueued = 0", "queued"),
            ("vcpus = 48", "vcpus = 48\n[limits]\nkeep_hours = 0", "keep_hours"),
            ("vcpus = 48", "vcpus = 48\n[limits]\nkeep_runs = 0", "keep_runs"),
            ("vcpus = 48", "vcpus = 48\n[limits]\nlog_bytes = 0", "log_bytes"),
            ("vcpus = 48", "vcpus = 48\n[limits]\nlog_disk_per_account = 1000000", "log_disk_per_account"),
            ("vcpus = 48", "vcpus = 48\n[limits]\nlog_disk_bytes = 1000000000", "log_disk_bytes"),
            ("vcpus = 48", "vcpus = 48\n[limits]\nkeep_hours = 9223372036854775807", "keep_hours"),
            ("vcpus = 48", "vcpus = 48\n[limits]\nsource_bytes = 9223372036854775807", "source_bytes"),
            ("vcpus = 48", "vcpus = 48\n[limits]\nstreams_per_account = 0", "streams_per_account"),
            ("vcpus = 48", "vcpus = 48\n[limits]\nconnections_per_account = 0", "connections_per_account"),
            ("\"/etc/k5c/pepper\"", "\"pepper\"", "pepper_file"),
            ("\"/etc/k5c/grant.pem\"", "\"/etc/k5c/../grant.pem\"", "grant_key_file"),
            ("\"/var/lib/k5c\"", "\"/var/lib/../k5c\"", "data_dir"),
            ("host_id", "executor_socket = \"run/x.sock\"\nhost_id", "executor_socket"),
            ("127.0.0.1:1", "unix:/run/../x.sock", "listen"),
        ] {
            assert!(base.contains(from), "{from}");
            let e = load(&base.replacen(from, to, 1)).err().unwrap_or_else(|| panic!("taken: {to}"));
            assert!(e.contains(what), "{to}: {e}");
        }
        // Over the size limit: refused, never read in part.
        let long = format!("{base}#{}\n[prices]\ns = 18000\n", "x".repeat(64 * 1024));
        assert!(load(&long).unwrap_err().contains("over 65536 bytes"));
    }

    /// XL costs twice L, said or not; any other XL price is refused, and so
    /// is an XL cap past root's bound.
    #[test]
    fn xl_costs_twice_l_and_its_cap_is_bounded() {
        let load = |extra: &str| Config::load(&file("cfg-xl", &format!("{}{extra}", text("127.0.0.1:1")), 0o600));
        let c = load("[prices]\ns = 18000\nm = 36000\nl = 72000\n").unwrap();
        assert_eq!(VmSize::ALL.map(|s| c.prices.of(s)), [18000, 36000, 72000, 144000]);
        assert_eq!(load("[prices]\nl = 72000\nxl = 144000\n").unwrap().prices.of(VmSize::Xl), 144000);
        for bad in ["xl = 144001", "xl = 72000", "xl = 0"] {
            assert!(load(&format!("[prices]\nl = 72000\n{bad}\n")).unwrap_err().ends_with(": prices.xl: twice l"), "{bad}");
        }
        assert!(load("[prices]\nl = 600000000\n").unwrap_err().contains("at most 1000 dollars"), "XL's price is bounded too");
        for (cap, ok) in [("0", true), ("5", true), ("16384", true), ("16385", false)] {
            let r = Config::load(&file("cfg-max-xl", &text("127.0.0.1:1").replace("vcpus = 48\n", &format!("vcpus = 48\nmax_xl = {cap}\n")), 0o600));
            assert_eq!(r.is_ok(), ok, "{cap}: {:?}", r.as_ref().err());
            if let Ok(c) = r {
                assert_eq!(c.cap().max_xl, cap.parse::<u64>().unwrap());
            } else {
                assert!(r.unwrap_err().contains("capacity.max_xl"), "{cap}");
            }
        }
    }

    #[test]
    fn a_config_others_can_write_or_a_link_is_refused() {
        for mode in [0o620, 0o602, 0o666] {
            assert!(Config::load(&file("cfg-mode", &text("127.0.0.1:1"), mode)).unwrap_err().contains("others can write"), "{mode:o}");
        }
        assert!(Config::load(&file("cfg-644", &text("127.0.0.1:1"), 0o644)).is_ok(), "readable is fine");
        let p = file("cfg-link", &text("127.0.0.1:1"), 0o600);
        let l = p.with_file_name("link");
        std::os::unix::fs::symlink(&p, &l).unwrap();
        assert!(Config::load(&l).is_err());
        assert!(Config::load(&file("cfg-unknown", &format!("surprise = 1\n{}", text("127.0.0.1:1")), 0o600)).is_err());
    }

    #[test]
    fn only_loopback_or_a_unix_socket_may_listen() {
        for ok in ["127.0.0.1:8787", "[::1]:8787", "unix:/run/k5c.sock"] {
            assert!(Listen::parse(ok).is_ok(), "{ok}");
        }
        for bad in ["0.0.0.0:8787", "[::]:8787", "192.168.1.4:80", "8.8.8.8:80", "localhost:80", "unix:run.sock", "127.0.0.1", ""] {
            assert!(Listen::parse(bad).is_err(), "{bad}");
            assert!(Config::load(&file("cfg-listen", &text(bad), 0o600)).is_err(), "{bad}");
        }
    }

    #[test]
    fn key_files_must_be_0600_and_errors_don_t_quote_them() {
        let mut c: Config = toml::from_str(&text("127.0.0.1:1")).unwrap();
        let pem = SigningKey::generate().unwrap().to_pkcs8_pem().unwrap();
        c.grant_key_file = file("key-ok", &pem, 0o600);
        c.grant_key().unwrap();
        c.pepper_file = file("pep-ok", &"ab".repeat(32), 0o600);
        c.pepper().ok().unwrap();
        for mode in [0o640, 0o644, 0o400, 0o700] {
            c.grant_key_file = file("key-mode", &pem, mode);
            assert!(c.grant_key().unwrap_err().contains("must be 600"), "{mode:o}");
            c.pepper_file = file("pep-mode", &"ab".repeat(32), mode);
            assert!(c.pepper().err().unwrap().contains("must be 600"), "{mode:o}");
        }
        let broken = pem.replace("MIG", "SECRETBODY");
        c.grant_key_file = file("key-bad", &broken, 0o600);
        assert!(!c.grant_key().unwrap_err().contains("SECRETBODY"));
        c.pepper_file = file("pep-63", &"a".repeat(63), 0o600);
        assert!(c.pepper().err().unwrap().contains("at least 64"));
        c.pepper_file = file("pep-short", "short", 0o600);
        assert!(!c.pepper().err().unwrap().contains("short\""));
    }
}
