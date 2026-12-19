//! `k5 db run --role NAME --passfile`: the command gets a URL without the
//! password and `PGPASSFILE`, as the shell's Python parent gives it
//! (`_db_run_role`, `cli/src/db-store.sh`). The password is in neither the
//! command's environment nor any argument. This process waits for the
//! command, passes a SIGTERM or SIGHUP on to it, and deletes the file
//! however it ended.

use super::Run;
use crate::exit::Exit;
use crate::families::py_get;
use crate::out::py::str_of;
use crate::out::{self, pylib};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, Ordering};

/// What the daemon answered for the login.
pub struct Login {
    host: String,
    port: String,
    db: String,
    user: String,
    password: String,
}

impl Login {
    pub fn read(held: &str) -> Option<Login> {
        let v = pylib::json::loads(held).ok()?;
        let f = |k: &str| -> Option<String> {
            py_get(&v, k, 1).ok()?.map(str_of).filter(|s| !s.is_empty())
        };
        Some(Login {
            host: f("host")?,
            port: f("port")?,
            db: f("db")?,
            user: f("user")?,
            password: f("password")?,
        })
    }

    /// The one line of a password file: `host:port:db:user:password`, with
    /// `\` before a `\` or a `:`.
    fn line(&self) -> String {
        let plain = |s: &str| s.replace('\\', "\\\\").replace(':', "\\:");
        let f = [&self.host, &self.port, &self.db, &self.user, &self.password];
        format!("{}\n", f.map(|x| plain(x)).join(":"))
    }

    fn url(&self) -> String {
        format!(
            "postgres://{}@{}:{}/{}",
            self.user, self.host, self.port, self.db
        )
    }

    /// What `psql` reads, so it needs no URL; the password is in the file.
    fn parts(&self) -> [(&'static str, &str); 4] {
        [
            ("PGUSER", &self.user),
            ("PGHOST", &self.host),
            ("PGPORT", &self.port),
            ("PGDATABASE", &self.db),
        ]
    }
}

/// The folder and the file, gone when this is dropped.
struct File {
    folder: PathBuf,
    path: PathBuf,
}

impl File {
    fn write(text: &str) -> std::io::Result<File> {
        let mut raw = [0u8; 8];
        if !crate::sysrand::fill(&mut raw) {
            return Err(std::io::Error::other("no random bytes"));
        }
        let tag: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let folder = std::env::temp_dir().join(format!("k2-pgpass-{tag}"));
        std::fs::DirBuilder::new().mode(0o700).create(&folder)?;
        let file = File {
            path: folder.join("pgpass"),
            folder,
        };
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&file.path)?
            .write_all(text.as_bytes())?;
        Ok(file)
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_dir(&self.folder);
    }
}

static CHILD: AtomicI32 = AtomicI32::new(0);

/// SIGTERM and SIGHUP go to the command; a Ctrl-C reaches it by itself, so
/// here it does nothing but let the wait go on.
extern "C" fn pass_on(sig: libc::c_int) {
    let pid = CHILD.load(Ordering::SeqCst);
    if pid > 0 && (sig == libc::SIGTERM || sig == libc::SIGHUP) {
        // SAFETY: kill is async-signal-safe, and the pid is our own child,
        // not yet waited for.
        unsafe {
            libc::kill(pid, sig);
        }
    }
}

pub fn run(r: &Run, login: &Login) -> Exit {
    let Some(name) = r.cmd.first() else {
        return Exit::Error;
    };
    let Some(path) = super::program(name) else {
        out::stderr_line(&format!("{name}: No such file or directory"));
        return Exit::from_curl(127);
    };
    let file = match File::write(&login.line()) {
        Ok(f) => f,
        Err(e) => {
            out::stderr_line(&super::py::err_line(
                "error",
                &format!("the password file couldn't be written: {e}"),
            ));
            return Exit::Error;
        }
    };
    // SAFETY: installing a handler that only reads an atomic and calls
    // kill. The command starts with the defaults: exec resets handlers.
    unsafe {
        for sig in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT, libc::SIGQUIT] {
            libc::signal(sig, pass_on as *const () as libc::sighandler_t);
        }
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let mut cmd = std::process::Command::new(path);
    cmd.arg0(name)
        .args(&r.cmd[1..])
        .env(&r.env_as, login.url())
        .env("PGPASSFILE", &file.path);
    if r.env_as == super::URL {
        cmd.envs(login.parts());
        for over in ["PGSERVICE", "PGHOSTADDR", "PGPASSWORD"] {
            cmd.env_remove(over);
        }
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            drop(file);
            out::stderr_line(&format!("{name}: {e}"));
            return Exit::from_curl(126);
        }
    };
    CHILD.store(child.id() as i32, Ordering::SeqCst);
    let ended = child.wait();
    CHILD.store(0, Ordering::SeqCst);
    drop(file);
    match ended {
        Ok(s) => Exit::from_curl(s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0))),
        Err(e) => {
            out::stderr_line(&format!("{name}: {e}"));
            Exit::Error
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str = r#"{"ok":true,"db":"jobs","host":"127.0.0.1","port":5432,"user":"jobs__loader","password":"a:b\\c","dsn":"x"}"#;

    #[test]
    fn the_file_holds_the_password_and_the_url_doesnt() {
        let l = Login::read(ANSWER).expect("a login");
        assert_eq!(l.line(), "127.0.0.1:5432:jobs:jobs__loader:a\\:b\\\\c\n");
        assert_eq!(l.url(), "postgres://jobs__loader@127.0.0.1:5432/jobs");
        assert_eq!(
            l.parts().map(|(_, v)| v),
            ["jobs__loader", "127.0.0.1", "5432", "jobs"]
        );
        assert!(Login::read(r#"{"user":"x"}"#).is_none());
    }

    #[test]
    fn the_file_is_this_users_alone_and_goes_away() {
        use std::os::unix::fs::PermissionsExt;
        let f = File::write("x\n").expect("written");
        let (path, folder) = (f.path.clone(), f.folder.clone());
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(&folder).unwrap().permissions().mode() & 0o777,
            0o700
        );
        drop(f);
        assert!(!path.exists() && !folder.exists());
    }
}
