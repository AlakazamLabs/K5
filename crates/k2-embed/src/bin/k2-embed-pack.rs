//! CLI packer, header-padding checker, and verifier for standalone macOS
//! daemon `__K2EMBED,__payload` helper embedding.
//!
//! Usage:
//!   k2-embed-pack check-header --daemon <in>
//!   k2-embed-pack pack --daemon <in> --helper NAME=PATH... --out <out>
//!   k2-embed-pack verify --daemon <in> [--helper NAME=PATH...] [--require-codesign]
//!   k2-embed-pack dump --daemon <in>
//!   k2-embed-pack dump-embedded
//!
//! `--ptyd <path>` is `--helper k2-ptyd=<path>` and `--export <path>` is
//! `--helper k2-export=<path>`. `pack` needs `k2-ptyd` and
//! `k2-export` (the daemon runs both) and writes `K2_EMBED_V1` when they are
//! the whole set, `K2_EMBED_V2` when any other helper is added.
//!
//! Exit codes:
//!   0  success
//!   1  error (invalid Mach-O, unknown load command, unsigned/wrong-arch helper, I/O error, etc.)
//!   2  missing subcommand
//!   65 insufficient Mach-O header padding (`check-header` and `pack` only)

use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use k2_embed::format::{validate_helper_name, HelperSet, NAME_EXPORT, NAME_PTYD};
use k2_embed::macho::{
    check_header_pad, inject_k2embed_helpers, verify_packed_daemon_helpers, MachoError,
    EXIT_INSUFFICIENT_HEADER_PAD,
};

enum CliError {
    InsufficientHeaderPad(String),
    Other(String),
}

impl From<String> for CliError {
    fn from(msg: String) -> Self {
        Self::Other(msg)
    }
}

fn usage() -> &'static str {
    "usage:\n  k2-embed-pack check-header --daemon <in>\n  k2-embed-pack pack --daemon <in> --helper NAME=PATH... --out <out>\n  k2-embed-pack verify --daemon <in> [--helper NAME=PATH...] [--require-codesign]\n  k2-embed-pack dump --daemon <in>\n  k2-embed-pack dump-embedded\n\n--ptyd <path> is --helper k2-ptyd=<path>; --export <path> is --helper k2-export=<path>.\nHelper names: 1-32 of a-z, 0-9 and '-', starting a-z; each name once.\npack needs k2-ptyd and k2-export. It writes K2_EMBED_V1 when they are the\nwhole set and K2_EMBED_V2 when any other helper is added.\nverify checks every embedded helper's SHA-256 and length, and that each\n--helper given is embedded with exactly that file's bytes.\ndump prints each embedded helper's name, size and SHA-256 (never its bytes).\n\nexit codes:\n  0   ok\n  1   error\n  65  insufficient Mach-O header padding (check-header and pack)"
}

/// `--helper NAME=PATH`, `--ptyd PATH` and `--export PATH`, in the order given.
#[derive(Default)]
struct HelperArgs(Vec<(String, PathBuf)>);

impl HelperArgs {
    /// Consume `flag`'s value if `flag` is a helper flag; `Ok(false)` if not.
    fn take(&mut self, flag: &str, args: &mut impl Iterator<Item = OsString>) -> Result<bool, String> {
        let (name, path) = match flag {
            "--ptyd" => (NAME_PTYD.to_string(), next_path(args, flag)?),
            "--export" => (NAME_EXPORT.to_string(), next_path(args, flag)?),
            "--helper" => {
                let raw = args.next().ok_or_else(|| "missing value for --helper (NAME=PATH)".to_string())?;
                let raw = raw.into_string().map_err(|v| format!("--helper value is not UTF-8: {v:?}"))?;
                let (name, path) = raw
                    .split_once('=')
                    .ok_or_else(|| format!("--helper wants NAME=PATH, got {raw:?}"))?;
                if path.is_empty() {
                    return Err(format!("--helper {name}= has no path"));
                }
                (name.to_string(), PathBuf::from(path))
            }
            _ => return Ok(false),
        };
        validate_helper_name(&name).map_err(|e| e.to_string())?;
        if self.0.iter().any(|(n, _)| *n == name) {
            return Err(format!("helper {name} is given more than once (--ptyd is k2-ptyd, --export is k2-export)"));
        }
        self.0.push((name, path));
        Ok(true)
    }

    fn read(&self) -> Result<Vec<(String, Vec<u8>)>, String> {
        self.0
            .iter()
            .map(|(name, path)| {
                fs::read(path).map(|b| (name.clone(), b)).map_err(|e| format!("read {} ({name}): {e}", path.display()))
            })
            .collect()
    }
}

fn as_pairs(read: &[(String, Vec<u8>)]) -> Vec<(&str, &[u8])> {
    read.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect()
}

/// `k2-ptyd=4200B sha256=0123456789ab..., ...` in payload order.
fn summary(set: &HelperSet<'_>) -> String {
    set.entries
        .iter()
        .map(|e| format!("{}={}B sha256={}...", e.name, e.bytes.len(), &e.sha256_hex[..12]))
        .collect::<Vec<_>>()
        .join(", ")
}

fn next_path(args: &mut impl Iterator<Item = OsString>, flag: &str) -> Result<PathBuf, String> {
    args.next().map(PathBuf::from).ok_or_else(|| format!("missing value for {flag}"))
}

fn write_atomic(out: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = out.parent().unwrap_or_else(|| Path::new("."));
    let file_name = out
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("k2-daemon");
    let tmp = parent.join(format!(".{file_name}.{}.tmp", std::process::id()));
    {
        let mut f = fs::File::create(&tmp).map_err(|e| format!("create {}: {e}", tmp.display()))?;
        f.write_all(bytes).map_err(|e| format!("write {}: {e}", tmp.display()))?;
        f.sync_all().map_err(|e| format!("sync {}: {e}", tmp.display()))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("chmod {}: {e}", tmp.display()))?;
    }
    fs::rename(&tmp, out).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename {} -> {}: {e}", tmp.display(), out.display())
    })
}

fn run_check_header(mut args: impl Iterator<Item = OsString>) -> Result<(), CliError> {
    let mut daemon: Option<PathBuf> = None;

    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--daemon") => daemon = Some(next_path(&mut args, "--daemon")?),
            other => return Err(CliError::Other(format!("unexpected argument: {:?}\n{}", other, usage()))),
        }
    }

    let daemon = daemon.ok_or_else(|| CliError::Other(format!("missing --daemon\n{}", usage())))?;
    let daemon_bytes = fs::read(&daemon).map_err(|e| format!("read {}: {e}", daemon.display()))?;
    let report = check_header_pad(&daemon_bytes).map_err(|e| {
        let msg = format!("check-header {} failed: {e}", daemon.display());
        match e {
            MachoError::InsufficientHeaderPadding { .. } => CliError::InsufficientHeaderPad(msg),
            _ => CliError::Other(msg),
        }
    })?;

    println!(
        "k2-embed-pack: header-pad ok {} (available={}B needed={}B slack={}B)",
        daemon.display(),
        report.available,
        report.needed,
        report.slack,
    );
    Ok(())
}

fn run_pack(mut args: impl Iterator<Item = OsString>) -> Result<(), CliError> {
    let mut daemon: Option<PathBuf> = None;
    let mut helpers = HelperArgs::default();
    let mut out: Option<PathBuf> = None;

    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--daemon") => daemon = Some(next_path(&mut args, "--daemon")?),
            Some("--out") => out = Some(next_path(&mut args, "--out")?),
            Some(flag) if helpers.take(flag, &mut args)? => {}
            other => return Err(CliError::Other(format!("unexpected argument: {:?}\n{}", other, usage()))),
        }
    }

    let daemon = daemon.ok_or_else(|| CliError::Other(format!("missing --daemon\n{}", usage())))?;
    for (name, flag) in [(NAME_PTYD, "--ptyd"), (NAME_EXPORT, "--export")] {
        if !helpers.0.iter().any(|(n, _)| n == name) {
            return Err(CliError::Other(format!("missing {flag} (or --helper {name}=PATH)\n{}", usage())));
        }
    }
    let out = out.ok_or_else(|| CliError::Other(format!("missing --out\n{}", usage())))?;

    let daemon_bytes = fs::read(&daemon).map_err(|e| format!("read {}: {e}", daemon.display()))?;
    let read = helpers.read()?;
    let pairs = as_pairs(&read);

    let (packed, report) = inject_k2embed_helpers(&daemon_bytes, &pairs).map_err(|e| {
        let msg = format!("inject __K2EMBED failed: {e}");
        match e {
            MachoError::InsufficientHeaderPadding { .. } => CliError::InsufficientHeaderPad(msg),
            _ => CliError::Other(msg),
        }
    })?;
    let set = verify_packed_daemon_helpers(&packed, &pairs, false)
        .map_err(|e| format!("self-check of packed output failed: {e}"))?;
    write_atomic(&out, &packed)?;

    println!(
        "k2-embed-pack: packed {} -> {} (cpu={:#x}, __K2EMBED fileoff={:#x} vmaddr={:#x} filesize={} payload={}, linkedit_delta=+{:#x}, relocated_cmds={}, stripped_sig={}, format={}, helpers={})",
        daemon.display(),
        out.display(),
        report.cpu_type,
        report.embed_fileoff,
        report.embed_vmaddr,
        report.embed_filesize,
        report.payload_len,
        report.linkedit_delta,
        report.relocated_commands,
        report.stripped_code_signature,
        set.format_name(),
        set.entries.iter().map(|e| e.name).collect::<Vec<_>>().join(","),
    );
    Ok(())
}

fn run_verify(mut args: impl Iterator<Item = OsString>) -> Result<(), String> {
    let mut daemon: Option<PathBuf> = None;
    let mut helpers = HelperArgs::default();
    let mut require_codesign = false;

    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--daemon") => daemon = Some(next_path(&mut args, "--daemon")?),
            Some("--require-codesign") => require_codesign = true,
            Some(flag) if helpers.take(flag, &mut args)? => {}
            other => return Err(format!("unexpected argument: {:?}\n{}", other, usage())),
        }
    }

    let daemon = daemon.ok_or_else(|| format!("missing --daemon\n{}", usage()))?;
    let daemon_bytes = fs::read(&daemon).map_err(|e| format!("read {}: {e}", daemon.display()))?;
    let read = helpers.read()?;

    let set = verify_packed_daemon_helpers(&daemon_bytes, &as_pairs(&read), require_codesign)
        .map_err(|e| format!("verify {} failed: {e}", daemon.display()))?;

    println!("k2-embed-pack: verified {} ({}: {})", daemon.display(), set.format_name(), summary(&set));
    Ok(())
}

fn run_dump(mut args: impl Iterator<Item = OsString>) -> Result<(), String> {
    let mut daemon: Option<PathBuf> = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--daemon") => daemon = Some(next_path(&mut args, "--daemon")?),
            other => return Err(format!("unexpected argument: {:?}\n{}", other, usage())),
        }
    }
    let daemon = daemon.ok_or_else(|| format!("missing --daemon\n{}", usage()))?;
    let daemon_bytes = fs::read(&daemon).map_err(|e| format!("read {}: {e}", daemon.display()))?;
    let set = verify_packed_daemon_helpers(&daemon_bytes, &[], false)
        .map_err(|e| format!("dump {} failed: {e}", daemon.display()))?;
    println!("format={} helpers={}", set.format_name(), set.entries.len());
    for e in &set.entries {
        println!("helper name={} len={} sha256={}", e.name, e.bytes.len(), e.sha256_hex);
    }
    Ok(())
}

fn run_dump_embedded(mut args: impl Iterator<Item = OsString>) -> Result<(), String> {
    if let Some(arg) = args.next() {
        return Err(format!("unexpected argument: {:?}\n{}", arg, usage()));
    }
    match k2_embed::reader::current_process_helpers()? {
        None => Err("no __K2EMBED,__payload section mapped in current process".to_string()),
        Some(set) => {
            println!("format={}", set.format_name());
            // The two-helper keys.
            for (name, key) in [(NAME_PTYD, "ptyd"), (NAME_EXPORT, "export")] {
                if let Some(e) = set.get(name) {
                    println!("{key}_len={}", e.bytes.len());
                    println!("{key}_sha256={}", e.sha256_hex);
                }
            }
            for e in &set.entries {
                println!("helper.{}.len={}", e.name, e.bytes.len());
                println!("helper.{}.sha256={}", e.name, e.sha256_hex);
            }
            Ok(())
        }
    }
}

fn main() -> ExitCode {
    let mut args = std::env::args_os();
    let _prog = args.next();
    let Some(sub) = args.next() else {
        eprintln!("{}", usage());
        return ExitCode::from(2);
    };
    let res = match sub.to_str() {
        Some("check-header") => run_check_header(args),
        Some("pack") => run_pack(args),
        Some("verify") => run_verify(args).map_err(CliError::Other),
        Some("dump") => run_dump(args).map_err(CliError::Other),
        Some("dump-embedded") => run_dump_embedded(args).map_err(CliError::Other),
        Some("-h") | Some("--help") => {
            println!("{}", usage());
            return ExitCode::SUCCESS;
        }
        _ => Err(CliError::Other(format!("unknown subcommand {:?}\n{}", sub, usage()))),
    };
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(CliError::InsufficientHeaderPad(msg)) => {
            eprintln!("k2-embed-pack: error: {msg}");
            ExitCode::from(EXIT_INSUFFICIENT_HEADER_PAD as u8)
        }
        Err(CliError::Other(msg)) => {
            eprintln!("k2-embed-pack: error: {msg}");
            ExitCode::FAILURE
        }
    }
}
