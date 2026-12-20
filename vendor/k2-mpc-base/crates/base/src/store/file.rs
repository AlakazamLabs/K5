//! The store's database with the file it is on ([`StoreDb`]), and the file's raw bytes read
//! while the store is open ([`StoreDb::raw`]): what [`super::DocStore::scan_for`] looks through
//! for purged content.
//!
//! The store library locks the store file for as long as it holds it open. On Unix that lock is
//! advisory, so the bytes are read through a second open of the path. On Windows it is a
//! mandatory lock on every byte of the file: a read through any other open fails (`os error 33`),
//! in this process too. It belongs to the open file, though, not to one handle, so a duplicate
//! of the library's own handle reads under it. The kit opens the file itself there, as the
//! library would, and keeps that duplicate beside the database, for as long as it.
//!
//! Either way the bytes are the file's own, the pages no table holds any more among them: never
//! a copy the library makes, which would leave out what a scan looks for.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use redb::Database;

use super::StoreSettings;

/// A store's database, and on Windows a second handle to the open file it is on.
pub(super) struct StoreDb {
    // dropped in this order: the library unlocks the file, then its last handle closes
    db: Database,
    /// `None` for a database with no file of its own here (one in memory, or on a test's
    /// storage layer).
    #[cfg(windows)]
    file: Option<File>,
}

impl std::ops::Deref for StoreDb {
    type Target = Database;
    fn deref(&self) -> &Database {
        &self.db
    }
}

impl From<Database> for StoreDb {
    fn from(db: Database) -> Self {
        Self {
            db,
            #[cfg(windows)]
            file: None,
        }
    }
}

/// The database at `path`, opened or created with `settings`: every file a store is on is opened
/// here. A file another opener holds is `DatabaseAlreadyOpen`.
#[cfg(not(windows))]
pub(super) fn open(settings: &StoreSettings, path: &Path) -> Result<StoreDb, redb::DatabaseError> {
    let db = super::settings::redb_builder(settings).create(path)?;
    Ok(db.into())
}

/// The database at `path`, opened or created with `settings`: every file a store is on is opened
/// here. A file another opener holds is `DatabaseAlreadyOpen`.
#[cfg(windows)]
pub(super) fn open(settings: &StoreSettings, path: &Path) -> Result<StoreDb, redb::DatabaseError> {
    // as the library's own `create` opens it
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    let second = file.try_clone()?;
    Ok(StoreDb {
        db: super::settings::redb_builder(settings).create_file(file)?,
        file: Some(second),
    })
}

impl StoreDb {
    /// The bytes of the store file, which is at `path`, from its start, as they are now.
    pub(super) fn raw(&self, path: &Path) -> io::Result<Box<dyn Read + '_>> {
        #[cfg(windows)]
        if let Some(file) = &self.file {
            return Ok(Box::new(Held { file, at: 0 }));
        }
        Ok(Box::new(File::open(path)?))
    }
}

/// A read of a file another handle's reads and writes share a position with: each read says
/// where it starts.
#[cfg(windows)]
struct Held<'a> {
    file: &'a File,
    at: u64,
}

#[cfg(windows)]
impl Read for Held<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        use std::os::windows::fs::FileExt;
        let n = self.file.seek_read(buf, self.at)?;
        self.at += n as u64;
        Ok(n)
    }
}
