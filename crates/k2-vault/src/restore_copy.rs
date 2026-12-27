//! A backup's vault as one whole file, for a restore.
//!
//! SQLite keeps the newest changes of a `vault.db` in a `vault.db-wal`
//! beside it until they are moved in. A backup can hold both files. [`gather`]
//! copies them into a private folder and lets SQLite put them together
//! there; the backup's own folder is only read.
//!
//! A log is rarely tidy: an earlier round's frames behind the current ones,
//! an end that isn't whole because the copy was made while the vault was
//! written, or nothing in it that `vault.db` doesn't have. SQLite reads such
//! a log up to its last whole change, and so does this. Refused: a log whose
//! beginning can't be read, one with a finished change that is damaged or
//! stands behind a damaged one, and one that doesn't belong to this
//! `vault.db` ([`goes_together`]).

use std::path::{Path, PathBuf};

use rusqlite::types::{ToSqlOutput, ValueRef};
use rusqlite::{Connection, OptionalExtension};

use crate::error::{Result, VaultError};
use crate::fsutil::{ensure_private_dir, set_private_file};
use crate::vault::LocalVault;

const DB: &str = "vault.db";
const LOG: &str = "vault.db-wal";

/// The whole vault of a backup, in a private folder of its own that goes
/// when this is dropped.
pub struct Gathered {
    dir: PathBuf,
    left_out: bool,
}

impl Gathered {
    /// The folder: one `vault.db`, with nothing left beside it.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The log ended with a change that isn't whole: the sentence that says
    /// it was left out.
    pub fn left_out(&self) -> Option<&'static str> {
        self.left_out.then_some("The backup's vault.db-wal ends with a change that isn't whole in this copy, so that one is left out; every whole change before it is there.")
    }

    /// Its `vault.db`.
    pub fn file(&self) -> PathBuf {
        self.dir.join(DB)
    }
}

impl Drop for Gathered {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A log is read whole; a vault's own is a few MB.
const LOG_MAX: u64 = 1 << 30;

/// The size of the file at `p`; anything but a file (a pipe would never
/// end) is refused.
fn a_file(p: &Path) -> Result<u64> {
    let m = std::fs::metadata(p)?;
    if !m.is_file() {
        return Err(VaultError::bad_request("bad_backup", format!("{} isn't a file", p.display())));
    }
    Ok(m.len())
}

/// `p` as SQLite takes a file name: its very bytes.
#[cfg(unix)]
fn name_for_sqlite(p: &Path) -> Result<ToSqlOutput<'_>> {
    use std::os::unix::ffi::OsStrExt;
    Ok(ToSqlOutput::Borrowed(ValueRef::Text(p.as_os_str().as_bytes())))
}

#[cfg(not(unix))]
fn name_for_sqlite(p: &Path) -> Result<ToSqlOutput<'_>> {
    let name = p.to_str().ok_or_else(|| VaultError::bad_request("bad_path", format!("{} isn't a name SQLite can take", p.display())))?;
    Ok(ToSqlOutput::Borrowed(ValueRef::Text(name.as_bytes())))
}

/// The vault in the backup folder `from`, put together below `beside` (this
/// box's vault folder).
pub fn gather(from: &Path, beside: &Path) -> Result<Gathered> {
    let src = from.join(DB);
    if !src.exists() {
        return Err(VaultError::not_found("no vault.db there"));
    }
    a_file(&src)?;
    let mut out = Gathered { dir: beside.join(format!("restoring-{}", uuid::Uuid::new_v4().simple())), left_out: false };
    ensure_private_dir(out.dir())?;
    let parts = out.dir().join("parts");
    ensure_private_dir(&parts)?;
    let db = parts.join(DB);
    std::fs::copy(&src, &db)?;
    set_private_file(&db)?;
    // What vault.db says without its log.
    let alone = LocalVault::peek_header(&db).ok().flatten();
    for f in [LOG, "vault.db-shm"] {
        let _ = std::fs::remove_file(parts.join(f));
    }
    let log = match std::fs::symlink_metadata(from.join(LOG)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e.into()),
        Ok(_) if a_file(&from.join(LOG))? > LOG_MAX => return Err(damaged("a vault's is never over 1 GB")),
        Ok(_) => std::fs::read(from.join(LOG))?,
    };
    if !log.is_empty() {
        out.left_out = read_log(&log, page_size(&db)?)?;
        crate::fsutil::write_private_atomic(&parts.join(LOG), &log)?;
    }
    let whole = out.file();
    {
        let conn = Connection::open(&db)?;
        if !log.is_empty() {
            let said: String = conn.query_row("PRAGMA integrity_check(1)", [], |r| r.get(0)).map_err(|_| not_its_own())?;
            if said != "ok" {
                return Err(not_its_own());
            }
        }
        conn.execute("VACUUM INTO ?1", [name_for_sqlite(&whole)?])?;
    }
    set_private_file(&whole)?;
    std::fs::File::options().write(true).open(&whole)?.sync_all()?;
    if !log.is_empty() {
        if !goes_together(alone.as_ref(), &whole)? {
            return Err(not_its_own());
        }
    }
    std::fs::remove_dir_all(&parts)?;
    Ok(out)
}

/// Is `whole` (vault.db with its log) one state of one vault, at least as
/// new as vault.db alone was? A log names no database, so this is read from
/// the result: every change of a vault writes its header, with the vault's
/// id and the number and the mac of the newest audit row. Another vault's
/// log brings another id; an older log of the same vault brings an older
/// number; a mixture has a header whose newest audit row isn't there.
fn goes_together(alone: Option<&(String, u64, u64, String)>, whole: &Path) -> Result<bool> {
    let Some((id, gen, seq, mac)) = LocalVault::peek_header(whole)? else { return Ok(false) };
    if alone.is_some_and(|(id1, gen1, seq1, _)| *id1 != id || *seq1 > seq || *gen1 > gen) {
        return Ok(false);
    }
    let conn = Connection::open_with_flags(whole, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let newest: Option<(i64, Vec<u8>)> = conn.query_row("SELECT seq, row_mac FROM audit ORDER BY seq DESC LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    Ok(newest.is_some_and(|(s, m)| s as u64 == seq && crate::crypto::hex(&m) == mac))
}

const WHAT_NOW: &str = "Nothing was changed. Either restore from another backup, or restore this one without its vault.db-wal and lose what is only in there: copy vault.db alone into another folder and restore from that";

fn damaged(why: &'static str) -> VaultError {
    VaultError::conflict("backup_log_damaged", format!("the backup's vault.db-wal, which holds its newest changes, is damaged ({why}). {WHAT_NOW}"))
}

fn not_its_own() -> VaultError {
    VaultError::conflict("backup_log_foreign", format!("the backup's vault.db-wal doesn't go with its vault.db. {WHAT_NOW}"))
}

/// The page size a database file's header names.
fn page_size(db: &Path) -> Result<usize> {
    use std::io::Read;
    let mut h = [0u8; 18];
    std::fs::File::open(db)?.read_exact(&mut h).map_err(|_| VaultError::tamper("vault.db is too short"))?;
    match u16::from_be_bytes([h[16], h[17]]) {
        1 => Ok(65536),
        n if n >= 512 && n.is_power_of_two() => Ok(usize::from(n)),
        _ => Err(VaultError::tamper("the backup's vault.db isn't a whole database file")),
    }
}

/// Read `log`, a write-ahead log for pages of `page` bytes, as SQLite does:
/// up to its last whole change. `true`: something of this round stands
/// behind that and is left out. (<https://www.sqlite.org/fileformat2.html#walformat>)
fn read_log(log: &[u8], page: usize) -> Result<bool> {
    let word = |b: &[u8], at: usize| u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
    if log.len() < 32 {
        return Err(damaged("its beginning is cut off"));
    }
    let (head, frames) = log.split_at(32);
    let big = match word(head, 0) {
        0x377f_0682 => false,
        0x377f_0683 => true,
        _ => return Err(damaged("it isn't a write-ahead log")),
    };
    let sum = |mut s: (u32, u32), b: &[u8]| {
        for w in b.chunks_exact(8) {
            let read = |b: &[u8]| {
                let a = [b[0], b[1], b[2], b[3]];
                if big { u32::from_be_bytes(a) } else { u32::from_le_bytes(a) }
            };
            s.0 = s.0.wrapping_add(read(&w[..4])).wrapping_add(s.1);
            s.1 = s.1.wrapping_add(read(&w[4..])).wrapping_add(s.0);
        }
        s
    };
    let mut have = sum((0, 0), &head[..24]);
    if have != (word(head, 24), word(head, 28)) {
        return Err(damaged("its beginning doesn't add up"));
    }
    if word(head, 4) != 3_007_000 {
        return Err(damaged("it is of a format this build doesn't know"));
    }
    if word(head, 8) as usize != page {
        return Err(not_its_own());
    }
    // The frames of this round: all up to the last one with its salts. An
    // earlier round's stand only behind them.
    let ours = |f: &[u8]| f.len() >= 16 && f[8..16] == head[16..24];
    let last = frames.chunks(24 + page).rposition(ours).map_or(0, |i| i + 1);
    let (mut behind, mut broken) = (false, false);
    for (i, f) in frames.chunks(24 + page).enumerate() {
        if f.len() < 24 + page {
            // Cut off: this round's, or too short to say whose.
            return Ok(behind || i < last || (i == last && f.len() < 16));
        }
        let stored = (word(f, 16), word(f, 20));
        // The sum runs on from frame to frame and leaves the salts out: a
        // frame that goes on from the last one is this round's, also when
        // its own salts are damaged.
        let goes_on = sum(sum(have, &f[..8]), &f[24..]) == stored;
        if i >= last && !goes_on {
            break;
        }
        let ends_a_change = word(f, 4) != 0;
        if goes_on && ends_a_change && (broken || !ours(f)) {
            return Err(damaged("a finished change in it is damaged, or stands behind a damaged one"));
        }
        broken |= !goes_on || !ours(f);
        behind = broken || !ends_a_change;
        // Behind a frame that doesn't add up, the next is judged from what
        // that one says of itself.
        have = stored;
    }
    Ok(behind)
}

#[cfg(test)]
#[path = "restore_copy_tests.rs"]
mod tests;
