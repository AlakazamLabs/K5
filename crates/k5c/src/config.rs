//! Where the service is and the token for it: `K5C_URL`, and `K5C_TOKEN` or
//! a token file. Never an argument: arguments show in process lists.

use std::path::{Path, PathBuf};

/// A bearer token. No `Debug` and no `Display`, so it can't be printed by
/// accident.
pub struct Token(String);

impl Token {
    /// `k5c_<id>_<secret>`. What's refused is never repeated.
    pub(crate) fn parse(raw: &str, from: &str) -> Result<Token, String> {
        let t = raw.trim();
        let mut parts = t.splitn(3, '_');
        let whole = parts.next() == Some("k5c") && parts.all(|p| !p.is_empty()) && t.matches('_').count() >= 2;
        if !whole || t.len() > 512 || !t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            return Err(format!("{from} doesn't hold a {} token (k5c_<id>_<secret>)", crate::help::SERVICE));
        }
        crate::out::hide(t);
        Ok(Token(t.to_string()))
    }

    /// `Bearer <token>`, added to the `Authorization` header being built
    /// (which is wiped once sent).
    pub fn bearer_to(&self, head: &mut String) {
        head.push_str("Bearer ");
        head.push_str(&self.0);
    }
}

/// The tokens k5c could use from here and the files they are in: what a
/// push never holds, whatever its options say.
#[derive(Default)]
pub struct Own {
    tokens: Vec<Token>,
    /// Each file's real path and its size.
    files: Vec<(PathBuf, u64)>,
}

impl Own {
    /// All of them, not only the one in use: a token file is no less one
    /// while K5C_TOKEN is set.
    pub fn find() -> Own {
        let mut own = Own::default();
        own.tokens.extend(std::env::var("K5C_TOKEN").ok().and_then(|t| Token::parse(&t, "K5C_TOKEN").ok()));
        let named = std::env::var_os("K5C_TOKEN_FILE").filter(|f| !f.is_empty()).map(PathBuf::from);
        for f in [named, default_file()].into_iter().flatten() {
            let Ok(real) = f.canonicalize() else { continue };
            // Even one that others can read, which k5c wouldn't use.
            let size = match open_file(&real) {
                Ok((file, meta)) => {
                    own.tokens.extend(read_token(file, "").ok());
                    meta.len()
                }
                Err(_) => 0,
            };
            own.files.push((real, size));
        }
        own
    }

    /// Is the file with this real path one of them?
    pub fn is(&self, real: &Path) -> bool {
        self.files.iter().any(|(f, _)| f == real)
    }

    /// Could a file of this size be a copy of one, or another name for it?
    pub fn may_be(&self, size: u64) -> bool {
        // With a line's end or without.
        size > 0 && (self.tokens.iter().any(|t| (0..=2).contains(&(size as i128 - t.0.len() as i128))) || self.files.iter().any(|(_, n)| *n == size))
    }

    /// Does `file` hold one of the tokens and nothing else?
    pub fn holds(&self, file: std::fs::File) -> std::io::Result<bool> {
        use std::io::Read;
        let mut b = Vec::with_capacity(4097);
        file.take(4096).read_to_end(&mut b)?;
        let mut s = String::from_utf8(b).unwrap_or_default();
        let is = self.tokens.iter().any(|t| t.0 == s.trim());
        wipe(&mut s);
        Ok(is)
    }
}

impl Drop for Token {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

/// Overwrites `s`'s bytes before it lets them go: all of its room, as a read
/// that failed leaves bytes past the string's end. Copies elsewhere stay:
/// K5C_TOKEN in the environment, the copy kept to redact what we print,
/// and the TLS library's buffers; this keeps ours from adding more.
pub fn wipe(s: &mut String) {
    // SAFETY: zeros are UTF-8, and the bytes are cleared right after.
    let v = unsafe { s.as_mut_vec() };
    let (at, room) = (v.as_mut_ptr(), v.capacity());
    for i in 0..room {
        // SAFETY: within what `v` has allocated. Volatile, so it isn't
        // dropped as a write nobody reads.
        unsafe { std::ptr::write_volatile(at.add(i), 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    v.clear();
}

/// Where the service answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Url {
    Https { host: String, port: u16 },
    /// Plain HTTP, to this computer only.
    Loopback { host: String, port: u16 },
    #[cfg_attr(not(unix), allow(dead_code))]
    Unix(PathBuf),
}

impl Url {
    pub fn parse(s: &str) -> Result<Url, String> {
        if let Some(path) = s.strip_prefix("unix:") {
            if !cfg!(unix) {
                return Err("K5C_URL: unix: sockets aren't for Windows".into());
            }
            if !path.starts_with('/') {
                return Err("K5C_URL: unix: needs a full path (unix:/run/k5c.sock)".into());
            }
            return Ok(Url::Unix(path.into()));
        }
        let (tls, rest) = match (s.strip_prefix("https://"), s.strip_prefix("http://")) {
            (Some(r), _) => (true, r),
            (_, Some(r)) => (false, r),
            _ => return Err("K5C_URL must start with https:// (or unix:/path)".into()),
        };
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        // `user:password@`, a path or a query: none has a use here. The
        // address isn't repeated, as it could hold a password.
        if rest.contains(['/', '?', '#', '@', '\\']) || rest.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err("K5C_URL is a scheme, a host and a port, nothing more (https://compute.example)".into());
        }
        let (host, port) = match rest.strip_prefix('[') {
            Some(v6) => match v6.split_once(']') {
                Some((h, p)) => (h, if p.is_empty() { None } else { Some(p.strip_prefix(':').unwrap_or("")) }),
                None => ("", None),
            },
            None => match rest.split_once(':') {
                Some((h, p)) => (h, Some(p)),
                None => (rest, None),
            },
        };
        let port = match port {
            None => if tls { 443 } else { 80 },
            Some(p) => p.parse().ok().filter(|p| *p != 0).ok_or("K5C_URL has a port that isn't one")?,
        };
        if host.is_empty() || !host.is_ascii() {
            return Err("K5C_URL has no host (https://compute.example)".into());
        }
        let host = host.to_ascii_lowercase();
        if tls {
            return Ok(Url::Https { host, port });
        }
        if host == "localhost" || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback()) {
            return Ok(Url::Loopback { host, port });
        }
        Err("K5C_URL: plain http:// is for this computer only (127.0.0.1); use https://".into())
    }
}

pub struct Config {
    pub url: Url,
    pub token: Token,
}

impl Config {
    pub fn load() -> Result<Config, String> {
        let url = std::env::var("K5C_URL").ok().filter(|s| !s.is_empty());
        let url = Url::parse(&url.ok_or("K5C_URL isn't set: the service's address (https://…)")?)?;
        Ok(Config { url, token: token()? })
    }
}

fn token() -> Result<Token, String> {
    if let Some(t) = std::env::var_os("K5C_TOKEN").filter(|t| !t.is_empty()) {
        return Token::parse(t.to_str().unwrap_or(""), "K5C_TOKEN");
    }
    if let Some(f) = std::env::var_os("K5C_TOKEN_FILE").filter(|f| !f.is_empty()) {
        return token_file(Path::new(&f));
    }
    match default_file().filter(|f| f.exists()) {
        Some(f) => token_file(&f),
        None => Err("no token: set K5C_TOKEN, or put it in ~/.config/k5c/token (chmod 600)".into()),
    }
}

/// `~/.config/k5c/token`, there or not.
fn default_file() -> Option<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).filter(|h| !h.is_empty())?;
    Some(Path::new(&home).join(".config").join("k5c").join("token"))
}

/// Opens what should be a file. A pipe in its place is never waited on.
fn open_file(f: &Path) -> std::io::Result<(std::fs::File, std::fs::Metadata)> {
    let mut open = std::fs::OpenOptions::new();
    open.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut open, libc::O_NONBLOCK);
    let file = open.open(f)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(std::io::Error::other("it isn't a file, so k5c won't use it"));
    }
    Ok((file, meta))
}

/// The token an open file holds.
fn read_token(file: std::fs::File, name: &str) -> Result<Token, String> {
    use std::io::Read;
    // Room from the start: a string that grows leaves copies.
    let mut s = String::with_capacity(4097);
    let read = file.take(4096).read_to_string(&mut s).map_err(|e| format!("the token file {name}: {e}"));
    let token = read.and_then(|_| Token::parse(&s, &format!("the token file {name}")));
    wipe(&mut s);
    token
}

/// The token in `f`, refused when anyone else could read it or another
/// user owns it, and when it isn't a file. A link is followed: what is
/// checked is the file opened, and it's the one that is read.
fn token_file(f: &Path) -> Result<Token, String> {
    let name = crate::out::clean(&f.display().to_string());
    let cant = |e: std::io::Error| format!("the token file {name}: {e}");
    let (file, meta) = open_file(f).map_err(cant)?;
    #[cfg(not(unix))]
    let _ = meta;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no failure.
        private(meta.mode(), meta.uid(), unsafe { libc::geteuid() }, &name)?;
    }
    #[cfg(windows)]
    {
        // Asked of the open handle, as on Unix, not of the path again.
        if !k2_winsec::file_owned_by_current_user(&file).map_err(cant)? {
            return Err(format!("the token file {name} belongs to another user, so k5c won't use it"));
        }
        if !k2_winsec::file_is_owner_only(&file).map_err(cant)? {
            return Err(format!(
                "the token file {name} can be read by others, so k5c won't use it: \
                 icacls \"{name}\" /inheritance:r /grant:r \"{}:F\"",
                crate::out::clean(&windows_user(std::env::var("USERDOMAIN").ok(), std::env::var("USERNAME").ok()))
            ));
        }
    }
    read_token(file, &name)
}

/// The user for `icacls`, written out: cmd and PowerShell don't share a way
/// to ask for it, and a name alone can be another account's in a domain.
#[cfg(any(windows, test))]
fn windows_user(domain: Option<String>, user: Option<String>) -> String {
    match (domain.filter(|d| !d.is_empty()), user.filter(|u| !u.is_empty())) {
        (Some(d), Some(u)) => format!("{d}\\{u}"),
        (None, Some(u)) => u,
        (_, None) => "<your user name>".into(),
    }
}

/// A token file's owner and mode, as ssh asks of a key: ours, and no one
/// else's to read or write.
#[cfg(unix)]
fn private(mode: u32, owner: u32, me: u32, name: &str) -> Result<(), String> {
    if owner != me {
        return Err(format!("the token file {name} belongs to another user, so k5c won't use it"));
    }
    if mode & 0o077 != 0 {
        return Err(format!("the token file {name} can be read by others, so k5c won't use it: chmod 600 {name}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_only_but_for_this_computer() {
        let https = |h: &str, port| Ok(Url::Https { host: h.into(), port });
        let local = |h: &str, port| Ok(Url::Loopback { host: h.into(), port });
        assert_eq!(Url::parse("https://Compute.Example/"), https("compute.example", 443));
        assert_eq!(Url::parse("https://compute.example:8443"), https("compute.example", 8443));
        assert_eq!(Url::parse("https://[2001:db8::1]:1"), https("2001:db8::1", 1));
        assert_eq!(Url::parse("http://127.0.0.1:8080"), local("127.0.0.1", 8080));
        assert_eq!(Url::parse("http://[::1]"), local("::1", 80));
        assert_eq!(Url::parse("http://localhost:1"), local("localhost", 1));
        for bad in [
            "", "compute.example", "ftp://x", "http://compute.example", "http://10.0.0.1", "http://127.0.0.1.example",
            "http://localhost.example", "https://", "https://:443", "https://u:p@x", "https://x/api", "https://x?y",
            "https://x:0", "https://x:99999", "https://x:", "https://[::1", "https://[::1]x", "https://a b", "unix:rel",
            "https://x\r\ny",
        ] {
            assert!(Url::parse(bad).is_err(), "{bad:?} must be refused");
        }
        #[cfg(unix)]
        assert_eq!(Url::parse("unix:/run/k5c.sock"), Ok(Url::Unix("/run/k5c.sock".into())));
    }

    #[cfg(unix)]
    #[test]
    fn a_token_file_is_ours_and_no_one_elses() {
        assert!(private(0o100600, 501, 501, "t").is_ok());
        assert!(private(0o100400, 0, 0, "t").is_ok());
        assert!(private(0o100600, 0, 501, "t").unwrap_err().contains("another user"));
        assert!(private(0o100600, 502, 501, "t").unwrap_err().contains("another user"));
        for mode in [0o100640, 0o100604, 0o100620, 0o100602, 0o100700 | 0o010] {
            assert!(private(mode, 501, 501, "t").unwrap_err().contains("chmod 600"), "{mode:o}");
        }
    }

    #[test]
    fn a_token_is_checked_and_never_repeated() {
        for bad in ["", "hunter2hunter2", "k5c_", "k5c_ab", "k5c__secretsecret", "k5c_ab_", "k5c_ab_secret\r\nX: y", "k5c_ab_s é"] {
            let e = Token::parse(bad, "K5C_TOKEN").err().unwrap_or_else(|| panic!("{bad:?} must be refused"));
            assert!(bad.len() < 5 || !e.contains(bad), "{e}");
        }
        let mut head = String::from("Authorization: ");
        Token::parse(" k5c_ab_s3cret_x-y\n", "x").ok().unwrap().bearer_to(&mut head);
        assert_eq!(head, "Authorization: Bearer k5c_ab_s3cret_x-y");
    }

    #[test]
    fn a_wiped_string_leaves_zeros_behind() {
        // The second as a read of what isn't UTF-8 leaves it: the bytes are
        // there, past the end.
        for kept in [usize::MAX, 0] {
            let mut s = String::from("Authorization: Bearer k5c_ab_s3cretsecret");
            let (at, n) = (s.as_ptr(), s.len());
            s.truncate(kept);
            wipe(&mut s);
            assert!(s.is_empty());
            // SAFETY: `s` still owns the buffer (cleared, not freed), and
            // all of it was written.
            let left = unsafe { std::slice::from_raw_parts(at, n) };
            assert!(left.iter().all(|b| *b == 0), "{left:?}");
        }
    }

    #[test]
    fn the_windows_hint_names_the_user_for_any_shell() {
        let v = |s: &str| Some(s.to_string());
        assert_eq!(windows_user(v("CORP"), v("ann")), "CORP\\ann");
        assert_eq!(windows_user(None, v("ann")), "ann");
        assert_eq!(windows_user(v(""), v("ann")), "ann");
        assert_eq!(windows_user(v("CORP"), None), "<your user name>");
    }
}
