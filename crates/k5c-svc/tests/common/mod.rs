//! A stand-in for root's executor on a Unix socket, the guests of its VMs,
//! and a small HTTP client. Root's grant check is the real one
//! (`verify_grant`); the VMs are threads that speak the real guest wire.
#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use k2_node::admin::exec::{LocalRequest, LocalResponse};
use k2_node::admin::jobs::{JobAnswer, JobOp, UnitStatus};
use k2_node::admin::server::{read_frame, write_frame};
use k2_node::admin::vm::{ReadyMicroVm, VmNetwork, VmSize, VmStart};
use k2_node::admin::vmgrant::{verify_grant, GrantKey, UsedGrants};
use k2_node::admin::vmops::{VmRelease, VmStarted, VM_NOT_YOURS, VM_UNKNOWN};
use k2_node_proto::admin::AdminRefusal;
use k2_node_proto::crypto::{random_id, SigningKey};
use k5_guest_proto::{Decoder, Exit, Fail, GuestFrame, HostFrame, Ready, Start, PROTO, STDERR, STDOUT};
use k5c_svc::config::{Config, Listen};
use k5c_svc::http::{bind, serve, Bound};
use k5c_svc::kill;
use k5c_svc::service::{Service, Tuning};
use k5c_svc::store::{Mint, NewRun, Store, Vm};
use serde_json::Value;

pub const HOST: &str = "host-test";
pub const KID: &str = "k1";
/// What one VM holds beside its size's memory.
pub const OVERHEAD: u64 = 128;

// ── Root ──────────────────────────────────────────────────────────────

pub struct FakeVm {
    pub start: VmStart,
    pub stopping: u32,
    ch: UnixStream,
}

pub struct St {
    pub ready: Option<ReadyMicroVm>,
    pub keys: Vec<GrantKey>,
    used: UsedGrants,
    pub vms: HashMap<String, FakeVm>,
    /// The most memory (MiB) all VMs held at once, overhead included.
    pub max_mem: u64,
    pub max_vms: usize,
    pub starts: Vec<VmStart>,
    pub ops: Vec<String>,
    pub cancels: usize,
    /// How often a release says "stopping" first.
    pub stopping: u32,
    pub refuse: Option<&'static str>,
    /// How long root takes to answer a start, whose starts it was asked
    /// for, how many wait for its answer now and the most at once.
    pub start_delay: Duration,
    pub asked: Vec<String>,
    pub asking: usize,
    /// VMs that closed their stream by themselves.
    pub closed: usize,
    pub max_asking: usize,
    /// What root says of a VM's unit (it ended well, unless a test says),
    /// or that it can't, and how long that takes.
    pub unit: UnitStatus,
    pub unit_refused: bool,
    pub unit_delay: Duration,
    /// How long root takes to stop a VM.
    pub stop_delay: Duration,
    /// How long root takes to say it is ready.
    pub ready_delay: Duration,
    /// This many starts are refused as root does when `max_vms` VMs run:
    /// after the grant is checked and spent (vm_host_full).
    pub full: u32,
    /// Run `k5-guest`'s own session in this folder instead of a stand-in.
    pub real_guest: Option<PathBuf>,
    /// Why root refused a grant, if it ever did.
    pub bad_grants: Vec<String>,
}

#[derive(Clone)]
pub struct Root {
    pub sock: PathBuf,
    st: Arc<Mutex<St>>,
}

pub fn ready_vm() -> ReadyMicroVm {
    ReadyMicroVm {
        ready: true,
        kvm: true,
        clock_synced: true,
        sizes: vec![VmSize::S, VmSize::M, VmSize::L],
        networks: vec![VmNetwork::None, VmNetwork::Public],
        net_why: None,
        grant_kids: vec![KID.into()],
        why: None,
        memory: memory(OVERHEAD),
    }
}

/// Each size's memory as root says it, with this overhead.
pub fn memory(overhead_mib: u64) -> Vec<k2_node::admin::vm::VmMemory> {
    [VmSize::S, VmSize::M, VmSize::L].into_iter().map(|size| k2_node::admin::vm::VmMemory { size, guest_mib: size.mem_mib().into(), overhead_mib }).collect()
}

/// A loaded unit, as root's `VmStatus` gives it.
pub fn unit(active: &str, sub: &str, result: &str, main_code: i32, main_status: i32) -> UnitStatus {
    UnitStatus { loaded: true, active_state: active.into(), sub_state: sub.into(), result: result.into(), main_code, main_status, ..Default::default() }
}

impl Root {
    pub fn new(public_key: String) -> Root {
        // Short: macOS's temp paths are too long for a socket.
        let sock = PathBuf::from(format!("/tmp/k5cr-{}.sock", &random_id().unwrap()[..10]));
        let l = UnixListener::bind(&sock).unwrap();
        let st = St {
            ready: Some(ready_vm()),
            keys: vec![GrantKey { kid: KID.into(), public_key }],
            used: UsedGrants::default(),
            vms: HashMap::new(),
            max_mem: 0,
            max_vms: 0,
            starts: vec![],
            ops: vec![],
            cancels: 0,
            stopping: 0,
            refuse: None,
            start_delay: Duration::ZERO,
            asked: vec![],
            asking: 0,
            closed: 0,
            max_asking: 0,
            unit: unit("active", "exited", "success", 1, 0),
            unit_refused: false,
            unit_delay: Duration::ZERO,
            stop_delay: Duration::ZERO,
            ready_delay: Duration::ZERO,
            full: 0,
            real_guest: None,
            bad_grants: vec![],
        };
        let r = Root { sock, st: Arc::new(Mutex::new(st)) };
        let s = r.clone();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let s = s.clone();
                std::thread::spawn(move || s.one(c.unwrap()));
            }
        });
        r
    }

    pub fn st(&self) -> MutexGuard<'_, St> {
        self.st.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn one(&self, mut s: UnixStream) {
        let Ok(b) = read_frame(&mut s, 1 << 20) else { return };
        let Ok(LocalRequest::Job { job }) = serde_json::from_slice::<LocalRequest>(&b) else { panic!("not a job op") };
        let fds = if matches!(job, JobOp::VmStart(_)) { k2_node::admin::fdpass::recv_fds(&s).unwrap() } else { vec![] };
        if matches!(job, JobOp::VmStatus { .. }) {
            let d = self.st().unit_delay;
            std::thread::sleep(d);
        }
        if matches!(job, JobOp::VmStop { .. }) {
            let d = self.st().stop_delay;
            std::thread::sleep(d);
        }
        if matches!(job, JobOp::Ready) {
            let d = self.st().ready_delay;
            std::thread::sleep(d);
        }
        let start = matches!(job, JobOp::VmStart(_));
        if let JobOp::VmStart(o) = &job {
            let mut st = self.st();
            st.asked.push(o.start.account.clone());
            st.asking += 1;
            st.max_asking = st.max_asking.max(st.asking);
            let d = st.start_delay;
            drop(st);
            std::thread::sleep(d);
        }
        let a = self.answer(job, fds).unwrap_or_else(|(c, m)| JobAnswer::Refused(AdminRefusal::new(&c, m)));
        if start {
            // Before it hears: its next ask can't come sooner.
            self.st().asking -= 1;
        }
        let _ = write_frame(&mut s, &serde_json::to_vec(&LocalResponse::Job(a)).unwrap());
    }

    fn answer(&self, job: JobOp, fds: Vec<std::os::fd::OwnedFd>) -> Result<JobAnswer, (String, String)> {
        let mut st = self.st();
        let refuse = |c: &str| Err((c.to_string(), "planted at /srv/jailer/secret-path".to_string()));
        match job {
            JobOp::Ready => {
                let microvm = st.ready.clone();
                Ok(JobAnswer::Ready { job_user: "k2job".into(), stdin: true, job_uid: false, gpus: vec![], gpu_usage: false, gens_wall: false, cpu_weight: false, netns: false, userns: false, fixed_src_mount: false, microvm })
            }
            JobOp::VmStart(o) => {
                st.ops.push(format!("VmStart {}", o.start.key));
                if let Some(c) = st.refuse {
                    return refuse(c);
                }
                let now = k2_node::util::now();
                let v = match verify_grant(&o.start, &o.grant, &st.keys, HOST, now, &st.used) {
                    Ok(v) => v,
                    Err(e) => {
                        st.bad_grants.push(e.code.clone());
                        return refuse(&e.code);
                    }
                };
                st.used.record(&o.start.key, v.expires_at(), now);
                if st.full > 0 {
                    st.full -= 1;
                    return refuse("vm_host_full");
                }
                let ch = UnixStream::from(fds.into_iter().next().expect("the channel"));
                let stopping = st.stopping;
                st.vms.insert(o.start.key.clone(), FakeVm { start: o.start.clone(), stopping, ch: ch.try_clone().unwrap() });
                let mem = st.vms.values().map(|v| v.start.size.mem_mib() as u64 + OVERHEAD).sum();
                st.max_mem = st.max_mem.max(mem);
                st.max_vms = st.max_vms.max(st.vms.len());
                st.starts.push(o.start);
                let r = self.clone();
                let real = st.real_guest.clone();
                std::thread::spawn(move || match real {
                    Some(dir) => real_guest(ch, dir),
                    None => r.guest(ch),
                });
                Ok(JobAnswer::VmStarted(VmStarted::default()))
            }
            JobOp::VmStatus { key } => {
                st.ops.push(format!("VmStatus {key}"));
                if st.unit_refused {
                    return refuse("failed");
                }
                Ok(JobAnswer::Status(st.unit.clone()))
            }
            JobOp::VmStop { key, account, ws_key } => {
                st.ops.push(format!("VmStop {key}"));
                let Some(v) = st.vms.get(&key) else { return refuse(VM_UNKNOWN) };
                if (&v.start.account, &v.start.ws_key) != (&account, &ws_key) {
                    return refuse(VM_NOT_YOURS);
                }
                let _ = v.ch.shutdown(std::net::Shutdown::Both);
                Ok(JobAnswer::Done { detail: serde_json::json!({}) })
            }
            JobOp::VmRelease { key, account, ws_key } => {
                st.ops.push(format!("VmRelease {key}"));
                let Some(v) = st.vms.get_mut(&key) else { return Ok(JobAnswer::VmRelease(VmRelease::Released { notes: vec![] })) };
                if (&v.start.account, &v.start.ws_key) != (&account, &ws_key) {
                    return refuse(VM_NOT_YOURS);
                }
                let _ = v.ch.shutdown(std::net::Shutdown::Both);
                if v.stopping > 0 {
                    v.stopping -= 1;
                    return Ok(JobAnswer::VmRelease(VmRelease::Stopping { why: "planted".into() }));
                }
                st.vms.remove(&key);
                Ok(JobAnswer::VmRelease(VmRelease::Released { notes: vec![] }))
            }
            other => panic!("an op this service never sends: {other:?}"),
        }
    }

    /// One VM's guest: what it does is its command's first word.
    fn guest(&self, mut ch: UnixStream) {
        let mut d = Decoder::<HostFrame>::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut start: Option<Start> = None;
        let mut source = 0usize;
        let mut ran = false;
        let mut cancelled = false;
        macro_rules! say {
            ($f:expr) => {
                if ch.write_all(&$f.encode().unwrap()).is_err() {
                    return;
                }
            };
        }
        let exit = |code: Option<i32>, signal: Option<i32>, oom: bool, timed_out: bool| GuestFrame::Exit(Exit { code, signal, oom_in_guest: oom, timed_out });
        // To Run, or for `hang` to Cancel or the end.
        loop {
            let Ok(n) = ch.read(&mut buf) else { return };
            if n == 0 || d.push(&buf[..n]).is_err() {
                return;
            }
            while let Ok(Some(f)) = d.next() {
                match f {
                    HostFrame::Start(s) => {
                        match s.argv[0].as_str() {
                            "noready" => {
                                let _ = ch.shutdown(std::net::Shutdown::Both);
                                return;
                            }
                            "mute" => {
                                start = Some(s);
                                continue;
                            }
                            // Ready and Exit in one write: the service reads
                            // both in one chunk.
                            "readyexit" => {
                                let mut b = GuestFrame::Ready(Ready { proto: PROTO, guest_version: "t".into() }).encode().unwrap();
                                b.extend(exit(Some(0), None, false, false).encode().unwrap());
                                if ch.write_all(&b).is_err() {
                                    return;
                                }
                                let _ = ch.set_read_timeout(Some(Duration::from_secs(20)));
                                let _ = ch.read(&mut buf);
                                return;
                            }
                            _ => {}
                        }
                        say!(GuestFrame::Ready(Ready { proto: PROTO, guest_version: "t".into() }));
                        // Gives up with a code of its choice.
                        if s.argv[0] == "failwith" {
                            say!(GuestFrame::Fail(Fail { code: s.argv[1].clone(), message: "mine".into() }));
                            return;
                        }
                        if s.argv[0] == "badsource" {
                            say!(GuestFrame::Fail(Fail { code: "source_bad".into(), message: "not a tar\u{1b}[0m".into() }));
                            return;
                        }
                        start = Some(s);
                    }
                    HostFrame::SourceChunk(b) => source += b.len(),
                    HostFrame::Run => ran = true,
                    HostFrame::Cancel => {
                        cancelled = true;
                        self.st().cancels += 1;
                    }
                    _ => {}
                }
            }
            let Some(s) = &start else { continue };
            let stays = matches!(s.argv[0].as_str(), "hang" | "mute");
            if cancelled || (ran && !stays) {
                break;
            }
        }
        let s = start.unwrap();
        let arg = |i: usize| s.argv.get(i).cloned().unwrap_or_default();
        let ms = |i: usize| Duration::from_millis(arg(i).parse().unwrap());
        match s.argv[0].as_str() {
            "exit" => say!(exit(Some(arg(1).parse().unwrap()), None, false, false)),
            "signal" => say!(exit(None, Some(arg(1).parse().unwrap()), false, false)),
            "oom" => say!(exit(Some(137), None, true, false)),
            "selftimeout" => say!(exit(None, Some(15), false, true)),
            "print" => {
                // The protocol refuses an Out frame with no output: none.
                for (stream, text) in [(STDOUT, arg(1)), (STDERR, arg(2))].into_iter().filter(|(_, t)| !t.is_empty()) {
                    say!(GuestFrame::Out(stream, text.into_bytes()));
                }
                say!(exit(Some(0), None, false, false));
            }
            "slow" => {
                say!(GuestFrame::Out(STDOUT, b"first\n".to_vec()));
                std::thread::sleep(ms(1));
                say!(GuestFrame::Out(STDOUT, b"second\n".to_vec()));
                say!(exit(Some(0), None, false, false));
            }
            "sleep" => {
                std::thread::sleep(ms(1));
                say!(exit(Some(0), None, false, false));
            }
            "source" => {
                say!(GuestFrame::Out(STDOUT, source.to_string().into_bytes()));
                say!(exit(Some(0), None, false, false));
            }
            "env" => {
                let v = s.env.iter().find(|(k, _)| *k == arg(1)).map(|(_, v)| v.len()).unwrap_or(0);
                say!(GuestFrame::Out(STDOUT, format!("{v} bytes").into_bytes()));
                say!(exit(Some(0), None, false, false));
            }
            "flood" => {
                for _ in 0..arg(1).parse::<usize>().unwrap() {
                    say!(GuestFrame::Out(STDOUT, vec![b'x'; 1000]));
                }
                say!(exit(Some(3), None, false, false));
            }
            // Bytes that aren't a frame, as a guest's root could write.
            "garbage" => {
                let _ = ch.write_all(&[0xff; 64]);
            }
            // Output, a pause, and as much again.
            "floodtwice" => {
                for _ in 0..2 {
                    for _ in 0..arg(1).parse::<usize>().unwrap() {
                        say!(GuestFrame::Out(STDOUT, vec![b'x'; 1000]));
                    }
                    std::thread::sleep(ms(2));
                }
                say!(exit(Some(3), None, false, false));
            }
            // Gone without a word after a while.
            "dieafter" => std::thread::sleep(ms(1)),
            "die" | "hang" | "mute" => {}
            other => panic!("an unknown test command {other}"),
        }
        // Keep the channel until the VM is stopped, as a worker would.
        if !matches!(s.argv[0].as_str(), "die" | "dieafter" | "garbage") {
            let _ = ch.set_read_timeout(Some(Duration::from_secs(20)));
            let _ = ch.read(&mut buf);
            let _ = ch.shutdown(std::net::Shutdown::Both);
            return;
        }
        let _ = ch.shutdown(std::net::Shutdown::Both);
        self.st().closed += 1;
    }
}

fn real_guest(ch: UnixStream, dir: PathBuf) {
    let cfg = k5_guest::session::Config {
        version: "test".into(),
        src: dir.join(random_id().unwrap()),
        env: vec![("PATH".into(), std::env::var("PATH").unwrap())],
        cgroup: None,
        reap_all: false,
        stats_every: Duration::from_millis(50),
        grace: Duration::from_millis(200),
    };
    k5_guest::session::serve(ch, &cfg);
}

// ── The service ───────────────────────────────────────────────────────

/// A folder with a config, a grant key and a pepper, and the root they go
/// with. `vms`: room for this many S.
pub struct Setup {
    pub dir: PathBuf,
    pub config: PathBuf,
    pub root: Root,
    pub pepper: String,
    pub key_pem: String,
}

pub fn write_0600(p: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(p, text).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600)).unwrap();
}

pub fn setup(tag: &str, vms: u64, extra: &str) -> Setup {
    let dir = k2_node::util::temp_dir(tag);
    let key = SigningKey::generate().unwrap();
    let root = Root::new(key.spki_pem());
    let key_pem = key.to_pkcs8_pem().unwrap();
    let pepper = k2_node_proto::crypto::hex(&k2_node_proto::crypto::random_bytes(32).unwrap());
    write_0600(&dir.join("grant.pem"), &key_pem);
    write_0600(&dir.join("pepper"), &pepper);
    let config = dir.join("k5c.toml");
    let d = dir.display();
    // A test's machine needn't keep the default's 64 GiB free, and a test
    // that waits asks far more often than a client may.
    let limits: String = [("min_free_bytes", 0), ("requests_per_min", 100_000)].iter().filter(|(k, _)| !extra.contains(k)).map(|(k, v)| format!("{k} = {v}\n")).collect();
    let extra = if extra.contains("[limits]\n") { extra.replacen("[limits]\n", &format!("[limits]\n{limits}"), 1) } else { format!("{extra}\n[limits]\n{limits}") };
    write_0600(
        &config,
        &format!(
            "listen = \"127.0.0.1:0\"\ndata_dir = \"{d}/data\"\nexecutor_socket = \"{}\"\nhost_id = \"{HOST}\"\ngrant_key_file = \"{d}/grant.pem\"\ngrant_kid = \"{KID}\"\npepper_file = \"{d}/pepper\"\nimage = \"2026.12.17-1\"\n[capacity]\nmem_mib = {}\nvcpus = 1000\nvm_overhead_mib = {OVERHEAD}\n{extra}\n",
            root.sock.display(),
            vms * (4096 + OVERHEAD)
        ),
    );
    Setup { dir, config, root, pepper, key_pem }
}

/// Clocks for tests.
pub fn quick() -> Tuning {
    let ms = Duration::from_millis;
    Tuning { boot: ms(700), grace: ms(300), heartbeat: ms(100), tick: ms(20), release_poll: ms(5), ready_age: ms(0), end_look: ms(400), ..Tuning::default() }
}

pub struct Test {
    pub svc: Arc<Service>,
    pub root: Root,
    pub api: Client,
    pub dir: PathBuf,
}

pub fn start(tag: &str, vms: u64, extra: &str, tune: Tuning) -> Test {
    start_on(tag, vms, extra, tune, |_| {})
}

/// `before` finds the data dir made and the service not yet started: what an
/// earlier one left there.
pub fn start_on(tag: &str, vms: u64, extra: &str, tune: Tuning, before: impl FnOnce(&Config)) -> Test {
    let s = setup(tag, vms, extra);
    let cfg = Config::load(&s.config).unwrap();
    let listen = Listen::parse(&cfg.listen).unwrap();
    cfg.open_data_dir().unwrap();
    kill::write(&cfg.data_dir, kill::State::Open).unwrap();
    before(&cfg);
    let svc = Service::start(cfg, tune).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let on = svc.clone();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.block_on(async move {
            let l = bind(&listen).unwrap();
            if let Bound::Tcp(t) = &l {
                tx.send(t.local_addr().unwrap()).unwrap();
            }
            serve(on, l).await;
        });
    });
    let addr = rx.recv().unwrap();
    let data = s.dir.join("data");
    let mut t = Test { svc, root: s.root, api: Client { addr, token: String::new() }, dir: data };
    t.api.token = t.account("u1").token;
    t
}

/// What a mint gives unless a test says otherwise.
pub fn mint_with(store: &Store, cfg: &Config, account: &str, scopes: &str, cap: Option<u64>, expires_at: Option<i64>, max: VmSize) -> String {
    let scopes: Vec<String> = scopes.split(',').map(String::from).collect();
    store.token_mint(&cfg.pepper().unwrap(), &Mint { account_id: account, scopes: &scopes, expires_at, cap_microusd: cap, max_size: max }, k2_node::util::now()).unwrap()
}

/// A run in the data dir of a service that isn't running, started and Ready.
pub fn left_running(cfg: &Config, id: &str, timeout_secs: u64) -> Store {
    let (store, now) = (Store::open(&cfg.db()).unwrap(), k2_node::util::now());
    let account = store.account_add("k5.dev", id, now).unwrap().id;
    let text = mint_with(&store, cfg, &account, "run,read", None, None, VmSize::L);
    let token = store.auth(&cfg.pepper().unwrap(), &text, now).unwrap().unwrap();
    let new = NewRun { id, token: &token, awaiting_source: false, size: VmSize::S, network: VmNetwork::None, label: "", argv: &["x".to_string()], timeout_secs, price: 0 };
    assert!(store.run_create(&new, 5, now).is_ok());
    assert!(store.run_starting(id, &Vm { key: id.into(), account: "a".into(), ws_key: "w".into() }).unwrap());
    store.run_ready(id, now).unwrap();
    store
}

impl Test {
    /// A new account, and a client with a token of every scope.
    pub fn account(&self, ext: &str) -> Client {
        let a = self.svc.store.account_add("k5.dev", ext, k2_node::util::now()).unwrap();
        self.mint(&a.id, "run,read,usage", None, None, VmSize::L)
    }
    pub fn mint(&self, account: &str, scopes: &str, cap: Option<u64>, expires_at: Option<i64>, max: VmSize) -> Client {
        Client { addr: self.api.addr, token: mint_with(&self.svc.store, &self.svc.cfg, account, scopes, cap, expires_at, max) }
    }
    pub fn account_id(&self) -> String {
        self.api.get("/v1/me").json()["account"].as_str().unwrap().to_string()
    }
    pub fn until(&self, what: &str, f: impl Fn(&St) -> bool) {
        wait_for(what, || f(&self.root.st()));
    }
}

pub fn wait_for(what: &str, f: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(20);
    while !f() {
        assert!(Instant::now() < until, "never: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

// ── The client ────────────────────────────────────────────────────────

#[derive(Clone)]
pub struct Client {
    pub addr: SocketAddr,
    pub token: String,
}

#[derive(Debug)]
pub struct Resp {
    pub status: u16,
    pub head: String,
    pub body: Vec<u8>,
}

impl Resp {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| panic!("{e}: {self:?}"))
    }
    pub fn code(&self) -> (u16, String) {
        (self.status, self.json()["error"]["code"].as_str().unwrap_or("-").to_string())
    }
    /// A log stream's lines.
    pub fn lines(&self) -> Vec<Value> {
        self.body.split(|b| *b == b'\n').filter(|l| !l.is_empty()).map(|l| serde_json::from_slice(l).unwrap()).collect()
    }
}

/// Take the chunks out of as much of a chunked body as is here.
pub fn dechunk(mut b: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    while let Some(i) = b.windows(2).position(|w| w == b"\r\n") {
        let n = usize::from_str_radix(std::str::from_utf8(&b[..i]).unwrap().trim(), 16).unwrap();
        let rest = &b[i + 2..];
        if n == 0 || rest.len() < n + 2 {
            break;
        }
        out.extend_from_slice(&rest[..n]);
        b = &rest[n + 2..];
    }
    out
}

pub fn split(raw: &[u8]) -> Option<Resp> {
    let i = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = String::from_utf8(raw[..i].to_vec()).unwrap();
    let status = head.split(' ').nth(1)?.parse().ok()?;
    let body = if head.to_lowercase().contains("transfer-encoding: chunked") { dechunk(&raw[i + 4..]) } else { raw[i + 4..].to_vec() };
    Some(Resp { status, head, body })
}

impl Client {
    pub fn open(&self, method: &str, path: &str, headers: &str) -> TcpStream {
        let mut s = TcpStream::connect(self.addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        // A connection past the service's limit is closed under the write.
        let _ = write!(s, "{method} {path} HTTP/1.1\r\nHost: t\r\nConnection: close\r\nAuthorization: Bearer {}\r\n{headers}\r\n", self.token);
        s
    }
    pub fn finish(mut s: TcpStream) -> Resp {
        let mut raw = vec![];
        let _ = s.read_to_end(&mut raw);
        split(&raw).unwrap_or_else(|| panic!("no answer: {:?}", String::from_utf8_lossy(&raw)))
    }
    pub fn call(&self, method: &str, path: &str, body: &[u8]) -> Resp {
        let mut s = self.open(method, path, &format!("Content-Length: {}\r\n", body.len()));
        let _ = s.write_all(body);
        Self::finish(s)
    }
    pub fn get(&self, path: &str) -> Resp {
        self.call("GET", path, b"")
    }
    pub fn post(&self, body: &Value) -> Resp {
        self.call("POST", "/v1/runs", body.to_string().as_bytes())
    }
    /// Start a size S run of `argv` and give its id.
    pub fn run(&self, argv: &[&str]) -> String {
        let r = self.post(&serde_json::json!({ "argv": argv, "size": "s" }));
        assert_eq!(r.status, 201, "{r:?}");
        r.json()["id"].as_str().unwrap().to_string()
    }
    pub fn see(&self, id: &str) -> Value {
        self.get(&format!("/v1/runs/{id}")).json()
    }
    pub fn ended(&self, id: &str) -> Value {
        wait_for("the run ends", || self.see(id)["state"] == "ended");
        self.see(id)
    }
    pub fn until_state(&self, id: &str, state: &str) {
        wait_for(state, || self.see(id)["state"] == state);
    }
    /// The log's output by stream.
    pub fn logs(&self, id: &str) -> BTreeMap<String, String> {
        let mut m = BTreeMap::new();
        for l in self.get(&format!("/v1/runs/{id}/logs")).lines() {
            let d = k2_node_proto::crypto::unb64(l["d"].as_str().unwrap()).unwrap();
            m.entry(l["s"].as_str().unwrap().to_string()).or_insert_with(String::new).push_str(&String::from_utf8(d).unwrap());
        }
        m
    }
}
