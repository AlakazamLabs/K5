// The helper embeds' shared build code, included by k2-daemon's build.rs
// (k2-ptyd, k2-export) and k2-desktop's (k2-deskd): each embedded helper
// must carry exactly one name mark of its own name, and the embedding crate
// writes one record per helper it embeds (`record`).

/// One embedded helper: the name its own mark carries and the sha256 of
/// the bytes as embedded.
struct Embedded {
    name: &'static str,
    sha256: String,
}

/// The one name mark in a helper's bytes (`K5HELPER:v1:<name>`, NUL-ended:
/// the `K2_HELPER_MARK` static in each helper's main.rs), or why there
/// isn't exactly one. Every `K5HELPER:` counts, so a second mark of any
/// shape (another format, no NUL) is refused too.
fn helper_mark(bytes: &[u8]) -> Result<String, String> {
    let pre = b"K5HELPER:";
    let mut found = Vec::new();
    let mut i = 0;
    while let Some(at) = bytes[i..].windows(pre.len()).position(|w| w == pre).map(|p| p + i) {
        i = at + 1;
        let rest = &bytes[at + pre.len()..];
        let name = rest.strip_prefix(b"v1:").and_then(|r| {
            let n = r.iter().take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || **c == b'-').count();
            (n > 0 && n <= 32 && r.get(n) == Some(&0)).then(|| String::from_utf8_lossy(&r[..n]).into_owned())
        });
        found.push(name);
    }
    match found.as_slice() {
        [Some(name)] => Ok(name.clone()),
        [None] => Err("its K5HELPER mark is not a K5HELPER:v1:<name> NUL-ended mark".into()),
        [] => Err("it carries no K5HELPER:v1:<name> mark (built before the helpers were named?)".into()),
        more => Err(format!("it carries {} K5HELPER marks, not exactly one", more.len())),
    }
}

/// Embed the helper file named by `env` (`K2_<X>_EMBED`) as
/// `pub static <stat>: Option<(&[u8], &str)>` in `OUT_DIR/<file>`: the
/// bytes and their sha256 hex. The file must carry exactly one name mark,
/// and it must be `name`: a ptyd given as the export worker, or a helper
/// carrying two names, fails the build. `require` (`K2_REQUIRE_<X>_EMBED=1`,
/// release builds) makes a missing file a build failure; `refuse` names
/// bytes that must never be embedded (a test build's marker).
fn embed_helper(name: &'static str, env: &str, require: &str, file: &str, stat: &str, why: &str, refuse: Option<&[u8]>) -> Option<Embedded> {
    use sha2::{Digest, Sha256};
    println!("cargo:rerun-if-env-changed={env}");
    println!("cargo:rerun-if-env-changed={require}");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join(file);
    let required = std::env::var(require).map(|v| v == "1").unwrap_or(false);
    let (code, embedded) = match std::env::var(env).ok().filter(|p| !p.is_empty()) {
        Some(path) => {
            println!("cargo:rerun-if-changed={path}");
            let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{env}={path}: {e}"));
            assert!(bytes.len() > 4096, "{env}={path} is too small to be k2-{name}");
            if let Some(m) = refuse {
                assert!(!bytes.windows(m.len()).any(|w| w == m), "{env}={path} is a test build ({}); never embed it", String::from_utf8_lossy(m));
            }
            match helper_mark(&bytes) {
                Ok(n) if n == name => {}
                Ok(n) => panic!("{env}={path} is marked k2-{n}, not k2-{name}; refusing to embed it under the wrong name"),
                Err(e) => panic!("{env}={path}: {e}; refusing to embed it"),
            }
            let sha = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect::<String>();
            let code = format!("pub static {stat}: Option<(&[u8], &str)> = Some((include_bytes!({path:?}), {sha:?}));\n");
            (code, Some(Embedded { name, sha256: sha }))
        }
        None => {
            assert!(!required, "{require}=1 but {env} is not set ({why})");
            (format!("pub static {stat}: Option<(&[u8], &str)> = None;\n"), None)
        }
    };
    std::fs::write(&out, code).unwrap_or_else(|e| panic!("write {file}: {e}"));
    embedded
}

/// The record of one embedded helper, as the release checkers read it
/// anywhere in the daemon's bytes.
fn record(e: &Embedded) -> String {
    format!("K5_HELPER_REC v=1 name={} sha256={};", e.name, e.sha256)
}
