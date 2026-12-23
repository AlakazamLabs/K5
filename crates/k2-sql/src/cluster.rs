//! One resolver: which Postgres cluster serves a database
//! (prd-pg17-and-db-upgrade-v1 rev 2 §4, V1–V4, V31–V36, V50).
//!
//! Several majors run side by side, one Debian cluster per major
//! (`<major>/main`), each on its own port in K2's band 5432–5449. K2 records
//! them in `sql_clusters` and each database's major in
//! `sql_databases.cluster_major`. Every psql, pg_dump, pg_restore,
//! `exec_as_role`, DSN, grant/revoke, role rotation, seal and doctor call
//! finds its cluster here; nothing else knows a port or a major.
//!
//! - [`for_db`]: the cluster a database lives on (its record; NULL or no
//!   record = the 5432 cluster, today's boxes).
//! - [`for_major`] / [`primary`]: by major, and the box's first cluster
//!   (5432; synthesized from `sql_server.installed_major` before 0201's
//!   backfill or `enable` recorded it).
//! - [`Cluster::helper_psql`]: the helper argv. Every call names its
//!   cluster (`--cluster <major>`, or `<major>-<name>` for a named one),
//!   the one on 5432 too, and never leans on pg_wrapper's pick: with two
//!   clusters and none on 5432 pg_wrapper has no default, and
//!   `/etc/postgresql-common/user_clusters` may name another. Only a helper
//!   below protocol 9 (no `pgmajor`) gets today's bare `psql -d <db>` for
//!   the 5432 cluster: it takes nothing else, and it can't have made a
//!   second cluster.
//! - [`primary`]: the box's home cluster. The one on 5432 when there is one;
//!   on a box without it, the first cluster K2 made (its record's
//!   `created_at`, then its port). `postgres`-database work (enable's
//!   checks, the health poller, the doctor) and databases with no record go
//!   there. [`reconcile`] forgets a 5432 record the box doesn't have (an
//!   older enable wrote one from pg_wrapper's pick) and puts the records of
//!   databases it sent astray where they really are.
//! - [`Cluster::client_bin`] + `port`: client tools run that major's own
//!   binaries with `-p <port>` (V2, V39: pg_dump must be ≥ the server).
//! - [`Cluster::restore_bins`]: `k2 db restore` takes the cluster's own
//!   major's `pg_restore`, or a newer installed one when the dump was
//!   written by a newer `pg_dump`; the Supabase import takes the newest
//!   ([`Cluster::restore_bin`]).
//!
//! The helper's answers for `pg clusters` / `pg ensure-cluster <M>` (S2)
//! are parsed by [`parse_helper_clusters`] / [`parse_helper_cluster`].

use k2_root_proto::pg_major;
use serde::Serialize;

use super::sysops::SystemOps;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};

/// One cluster K2 knows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cluster {
    /// 0 = unknown (a box whose major was never read).
    pub major: u32,
    pub name: String,
    pub port: u16,
    pub unit: String,
    pub data_dir: String,
    /// `k2` | `adopted` | `foreign`.
    pub role: String,
    /// `baked` | `created` | `adopted`.
    pub origin: String,
    /// `online` | `down` | `unknown`.
    pub state: String,
    /// `auto` | `manual` | `disabled`.
    pub start_conf: String,
    /// Not a row in `sql_clusters` (the legacy 5432 cluster before it was
    /// recorded).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub synthesized: bool,
    /// A named cluster's one workspace (0280; prd-named-pg-clusters-v1 §5):
    /// the only one `k2 db create --cluster` creates in. None for `<M>/main`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_project: Option<String>,
    /// Made with `--wal-archive` (0280).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub wal_archive: bool,
    /// The helper's word on a non-`main` row (`pg clusters`' `k2Named`,
    /// protocol 15): one it made and that matches what runs. None = the
    /// helper didn't say (older than 15, or a `main` row). Never stored.
    #[serde(skip)]
    pub k2_named: Option<bool>,
}

/// The wrapper unit Debian ships (all clusters). Only for a box whose
/// major K2 never read.
const WRAPPER_UNIT: &str = "postgresql";

impl Cluster {
    /// The legacy 5432 cluster of a major (or of an unknown one).
    pub fn legacy_primary(major: u32) -> Self {
        Self {
            major,
            name: pg_major::CLUSTER_NAME.to_string(),
            port: pg_major::PRIMARY_PORT,
            unit: if major > 0 { pg_major::unit(major) } else { WRAPPER_UNIT.to_string() },
            data_dir: if major > 0 { pg_major::data_dir(major) } else { String::new() },
            role: "k2".into(),
            origin: "baked".into(),
            state: "unknown".into(),
            start_conf: "auto".into(),
            synthesized: true,
            owner_project: None,
            wal_archive: false,
            k2_named: None,
        }
    }

    /// A K2-layout cluster for `major` on `port` (records, tests).
    pub fn layout(major: u32, port: u16, origin: &str) -> Self {
        Self {
            major,
            name: pg_major::CLUSTER_NAME.to_string(),
            port,
            unit: pg_major::unit(major),
            data_dir: pg_major::data_dir(major),
            role: "k2".into(),
            origin: origin.into(),
            state: "unknown".into(),
            start_conf: "auto".into(),
            synthesized: false,
            owner_project: None,
            wal_archive: false,
            k2_named: None,
        }
    }

    /// A named cluster (anything but `<M>/main`).
    pub fn is_named(&self) -> bool {
        self.name != pg_major::CLUSTER_NAME
    }

    /// `17/feedback` (or `17/main`): how people read it.
    pub fn label(&self) -> String {
        k2_root_proto::pg_named::label(self.major, &self.name)
    }

    /// `17-feedback`: the helper's argv token for a named cluster.
    pub fn wire(&self) -> String {
        format!("{}-{}", self.major, self.name)
    }

    /// The cluster on 5432 (pg_wrapper's pick without `--cluster` only while
    /// nothing else says otherwise: K2 names it to a helper that takes it).
    pub fn is_primary(&self) -> bool {
        self.port == pg_major::PRIMARY_PORT
    }

    /// `/usr/lib/postgresql/<M>/bin` (None for an unknown major).
    pub fn bin_dir(&self) -> Option<String> {
        (self.major > 0).then(|| pg_major::bin_dir(self.major))
    }

    /// The client tool for this cluster: that major's own binary when it is
    /// installed (pg_dump must be ≥ the server, V39), else Debian's
    /// wrapper in /usr/bin (old boxes, fakes).
    pub fn client_bin(&self, ops: &dyn SystemOps, tool: &str) -> String {
        if let Some(dir) = self.bin_dir() {
            let p = format!("{dir}/{tool}");
            if ops.path_exists(&p) {
                return p;
            }
        }
        format!("/usr/bin/{tool}")
    }

    /// Every `pg_restore` that may restore into this cluster, with its
    /// major, the cluster's own first.
    ///
    /// A `pg_restore` can't read an archive from a newer `pg_dump`
    /// ("unsupported version in file header"), but a newer `pg_restore`
    /// restores into an older server (17's and later's first statement,
    /// `SET transaction_timeout`, is one a 16 server refuses). So: each
    /// major (in [`pg_major::LAYOUT`], plus this cluster's own) at or above
    /// this cluster's with `/usr/lib/postgresql/<N>/bin/pg_restore`
    /// installed, oldest first. Never an older major's. None of them
    /// installed, or an unknown major (0): [`Self::client_bin`]'s choice
    /// (Debian's wrapper in /usr/bin; also what macOS layouts get), with no
    /// major. pg_dump, psql and the rest keep `client_bin`.
    pub fn restore_bins(&self, ops: &dyn SystemOps) -> Vec<(String, Option<u32>)> {
        let mut out = Vec::new();
        if self.major > 0 {
            let mut majors: Vec<u32> =
                pg_major::LAYOUT.iter().copied().filter(|m| *m >= self.major).collect();
            if !majors.contains(&self.major) {
                majors.push(self.major);
            }
            majors.sort_unstable();
            for m in majors {
                let p = format!("{}/pg_restore", pg_major::bin_dir(m));
                if ops.path_exists(&p) {
                    out.push((p, Some(m)));
                }
            }
        }
        if out.is_empty() {
            out.push((self.client_bin(ops, "pg_restore"), None));
        }
        out
    }

    /// The newest of [`Self::restore_bins`].
    pub fn restore_bin(&self, ops: &dyn SystemOps) -> (String, Option<u32>) {
        self.restore_bins(ops).pop().unwrap_or_else(|| (self.client_bin(ops, "pg_restore"), None))
    }

    /// `-p <port>` as a string, for client argv.
    pub fn port_arg(&self) -> String {
        self.port.to_string()
    }

    /// Does the helper get `--cluster <major>` for this `<M>/main` on 5432?
    /// Yes when it takes it (`pgmajor`) and the cluster is one it finds by
    /// major (a layout major, K2's data dir). Otherwise the bare argv, the
    /// only one a helper below protocol 9 takes.
    fn names_main(&self, ops: &dyn SystemOps) -> bool {
        pg_major::LAYOUT.contains(&self.major) && self.data_dir == pg_major::data_dir(self.major) && ops.helper_pgmajor().is_ok()
    }

    /// The helper `psql` argv for `db` on this cluster, then `flags`
    /// (`-v ON_ERROR_STOP=1`, `-tA`, …): `--cluster <M>-<name>` for a named
    /// cluster (protocol 15), `--cluster <major>` for any `<M>/main`
    /// (protocol 9), the bare argv only for the 5432 one on a helper below 9.
    pub fn helper_psql_argv(&self, ops: &dyn SystemOps, db: &str, flags: &[&str]) -> Vec<String> {
        let mut v = vec!["psql".to_string()];
        if self.is_named() {
            // Protocol 15 (`pgnamed`): a named cluster the helper made.
            v.push("--cluster".into());
            v.push(self.wire());
        } else if !self.is_primary() || self.names_main(ops) {
            v.push("--cluster".into());
            v.push(self.major.to_string());
        }
        v.push("-d".into());
        v.push(db.to_string());
        v.extend(flags.iter().map(|s| s.to_string()));
        v
    }

    /// Run SQL as postgres on this cluster through the helper.
    pub fn helper_psql(
        &self,
        ops: &dyn SystemOps,
        db: &str,
        flags: &[&str],
        stdin: Option<&[u8]>,
    ) -> Result<String, String> {
        if !self.is_primary() && self.major == 0 {
            return Err(format!(
                "cluster on port {} has no recorded major — run `{CLI_NAME} db clusters` (the doctor re-reads them)",
                self.port
            ));
        }
        let argv = self.helper_psql_argv(ops, db, flags);
        let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
        ops.run_helper(&refs, stdin)
    }

    /// `k2` and `adopted` clusters hold K2 databases; `foreign` never does.
    pub fn holds_k2_databases(&self) -> bool {
        self.role != "foreign"
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or(serde_json::Value::Null)
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

const COLS: &str = "major, name, port, unit, data_dir, role, origin, state, start_conf, owner_project, wal_archive";

fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Cluster> {
    let major: i64 = r.get(0)?;
    let port: i64 = r.get(2)?;
    Ok(Cluster {
        major: major.max(0) as u32,
        name: r.get(1)?,
        port: u16::try_from(port).unwrap_or(0),
        unit: r.get(3)?,
        data_dir: r.get(4)?,
        role: r.get(5)?,
        origin: r.get(6)?,
        state: r.get(7)?,
        start_conf: r.get(8)?,
        synthesized: false,
        owner_project: r.get(9)?,
        wal_archive: r.get::<_, i64>(10)? != 0,
        k2_named: None,
    })
}

/// `sql_server.installed_major` (the 5432 cluster's major, V6), if read.
pub fn installed_major_in(conn: &rusqlite::Connection) -> Option<u32> {
    conn.query_row("SELECT installed_major FROM sql_server WHERE id = 1", [], |r| r.get::<_, Option<i64>>(0))
        .ok()
        .flatten()
        .filter(|m| (10..=99).contains(m))
        .map(|m| m as u32)
}

/// Every recorded cluster, by port.
pub fn list_in(conn: &rusqlite::Connection) -> Vec<Cluster> {
    let Ok(mut st) = conn.prepare(&format!("SELECT {COLS} FROM sql_clusters ORDER BY port")) else {
        return vec![];
    };
    st.query_map([], from_row).map(|it| it.flatten().collect()).unwrap_or_default()
}

pub fn list() -> Vec<Cluster> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    list_in(&conn)
}

/// The box's home cluster: the record on 5432 unless it is `foreign` (never
/// K2's); on a box without one, the first cluster K2 made (`role` k2, oldest
/// record, then lowest port), else the first `adopted` one (K2's layout,
/// made by hand); with no record at all, the legacy one built from
/// `installed_major`.
pub fn primary_in(conn: &rusqlite::Connection) -> Cluster {
    conn.query_row(
        &format!("SELECT {COLS} FROM sql_clusters WHERE port = ?1 AND role != 'foreign'"),
        rusqlite::params![pg_major::PRIMARY_PORT as i64],
        from_row,
    )
    .or_else(|_| {
        conn.query_row(
            &format!("SELECT {COLS} FROM sql_clusters WHERE role IN ('k2', 'adopted') ORDER BY role != 'k2', created_at, port LIMIT 1"),
            [],
            from_row,
        )
    })
    .unwrap_or_else(|_| Cluster::legacy_primary(installed_major_in(conn).unwrap_or(0)))
}

pub fn primary() -> Cluster {
    let db = k2_core::db::shared();
    let conn = db.lock();
    primary_in(&conn)
}

/// Where a database that is already there lives when its record names no
/// cluster (`cluster_major` NULL), as K2 has always read it: the record on
/// 5432, else the legacy cluster of `installed_major` on 5432. Never the
/// home cluster of a box without one on 5432 ([`primary_in`]): that is
/// where `postgres`-database work and new choices go, not where an older
/// database was made.
pub fn legacy_home_in(conn: &rusqlite::Connection) -> Cluster {
    conn.query_row(&format!("SELECT {COLS} FROM sql_clusters WHERE port = ?1"), rusqlite::params![pg_major::PRIMARY_PORT as i64], from_row)
        .unwrap_or_else(|_| Cluster::legacy_primary(installed_major_in(conn).unwrap_or(0)))
}

/// The `<M>/main` a database recorded on major `m` lives on: its record,
/// else, with no record on 5432 and `installed_major` = `m`, the legacy
/// cluster of `m` on 5432, as K2 has always read it. A database's
/// cluster, never a new one's ([`ensure_cluster`] stays with the record).
fn lives_on_major_in(conn: &rusqlite::Connection, m: u32) -> Option<Cluster> {
    for_major_in(conn, m).or_else(|| {
        let p = legacy_home_in(conn);
        (p.synthesized && p.major == m && m > 0).then_some(p)
    })
}

/// The cluster recorded for `major` (`<major>/main`). The legacy primary
/// counts when its major matches.
pub fn for_major_in(conn: &rusqlite::Connection, major: u32) -> Option<Cluster> {
    if let Ok(c) = conn.query_row(
        &format!("SELECT {COLS} FROM sql_clusters WHERE major = ?1 AND name = ?2"),
        rusqlite::params![major as i64, pg_major::CLUSTER_NAME],
        from_row,
    ) {
        return Some(c);
    }
    let p = primary_in(conn);
    (p.synthesized && p.major == major && major > 0).then_some(p)
}

pub fn for_major(major: u32) -> Option<Cluster> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    for_major_in(&conn, major)
}

/// The recorded major of a database (by Postgres name; dropped rows don't
/// count). `Ok(None)` = no row or NULL: the 5432 cluster.
pub fn db_major_in(conn: &rusqlite::Connection, db_name: &str) -> Option<u32> {
    conn.query_row(
        "SELECT cluster_major FROM sql_databases WHERE name = ?1 AND status != 'dropped' \
         ORDER BY created_at DESC LIMIT 1",
        rusqlite::params![db_name],
        |r| r.get::<_, Option<i64>>(0),
    )
    .ok()
    .flatten()
    .filter(|m| *m > 0)
    .map(|m| m as u32)
}

/// The named cluster a database lives in (`sql_databases.cluster_name`,
/// 0280), None for `<M>/main`.
pub fn db_cluster_name_in(conn: &rusqlite::Connection, db_name: &str) -> Option<String> {
    conn.query_row(
        "SELECT cluster_name FROM sql_databases WHERE name = ?1 AND status != 'dropped' \
         ORDER BY created_at DESC LIMIT 1",
        rusqlite::params![db_name],
        |r| r.get::<_, Option<String>>(0),
    )
    .ok()
    .flatten()
    .filter(|n| !n.is_empty() && n != pg_major::CLUSTER_NAME)
}

/// The record of `major/name`.
pub fn for_named_in(conn: &rusqlite::Connection, major: u32, name: &str) -> Option<Cluster> {
    conn.query_row(
        &format!("SELECT {COLS} FROM sql_clusters WHERE major = ?1 AND name = ?2"),
        rusqlite::params![major as i64, name],
        from_row,
    )
    .ok()
}

/// The record of a named cluster by its name alone (names are the box's,
/// one per box: prd-named-pg-clusters-v1 §2) or by `<M>/<name>`.
pub fn for_name_in(conn: &rusqlite::Connection, spec: &str) -> Option<Cluster> {
    if let Some((m, n)) = spec.split_once('/') {
        let m: u32 = m.parse().ok()?;
        return for_named_in(conn, m, n).filter(Cluster::is_named);
    }
    conn.query_row(
        &format!("SELECT {COLS} FROM sql_clusters WHERE name = ?1 AND name != 'main' ORDER BY major LIMIT 1"),
        rusqlite::params![spec],
        from_row,
    )
    .ok()
}

pub fn for_name(spec: &str) -> Option<Cluster> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    for_name_in(&conn, spec)
}

/// A named cluster K2 still counts as its own, or an error that says it
/// doesn't.
fn still_k2s(c: Cluster, db_name: &str) -> Result<Cluster, String> {
    if c.role == "k2" {
        return Ok(c);
    }
    Err(format!("database {db_name} lives in {}, which {PRODUCT_NAME} no longer counts as its own — see `{CLI_NAME} db clusters`", c.label()))
}

/// The cluster a database lives on. `postgres` (and any name K2 has no
/// row for) is the 5432 cluster. A recorded major with no cluster record
/// is an error, never a silent fallback to 5432; so is a recorded named
/// cluster with no record, or one that isn't K2's.
pub fn for_db_in(conn: &rusqlite::Connection, db_name: &str) -> Result<Cluster, String> {
    recorded_for(conn, db_name, db_major_in(conn, db_name), db_cluster_name_in(conn, db_name))
}

/// [`for_db`] by the database's id: two workspaces may each have one of a
/// name, on clusters of their own.
pub fn for_database(database_id: &str, db_name: &str) -> Result<Cluster, String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let (major, name): (Option<i64>, Option<String>) = conn
        .query_row("SELECT cluster_major, cluster_name FROM sql_databases WHERE id = ?1 AND status <> 'dropped'", [database_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| format!("read where database {db_name} lives: {e}"))?;
    recorded_for(&conn, db_name, major.filter(|m| *m > 0).map(|m| m as u32), name.filter(|n| !n.is_empty() && n != pg_major::CLUSTER_NAME))
}

/// The cluster a database's record names.
fn recorded_for(conn: &rusqlite::Connection, db_name: &str, major: Option<u32>, name: Option<String>) -> Result<Cluster, String> {
    if let Some(n) = name {
        let m = major.unwrap_or(0);
        let c = for_named_in(conn, m, &n).ok_or_else(|| {
            format!("database {db_name} lives in the named cluster {m}/{n}, but {PRODUCT_NAME} has no record of it — see `{CLI_NAME} db clusters`")
        })?;
        return still_k2s(c, db_name);
    }
    match major {
        None => Ok(legacy_home_in(conn)),
        Some(m) => lives_on_major_in(conn, m).ok_or_else(|| {
            format!(
                "database {db_name} lives on Postgres {m}, but {PRODUCT_NAME} has no record of a {m} cluster — see `{CLI_NAME} db clusters`"
            )
        }),
    }
}

/// [`for_db_in`], or for a database that was dropped the cluster it was on
/// (`None` when that one is gone too).
pub fn for_db_or_was_in(conn: &rusqlite::Connection, db_name: &str) -> Result<Option<Cluster>, String> {
    use rusqlite::OptionalExtension as _;
    let was: Option<(String, Option<i64>, Option<String>)> = conn
        .query_row(
            "SELECT status, cluster_major, cluster_name FROM sql_databases WHERE name = ?1 \
             ORDER BY status = 'dropped', created_at DESC, rowid DESC LIMIT 1",
            [db_name],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| format!("the record of database {db_name}: {e}"))?;
    match was {
        Some((status, major, name)) if status == "dropped" => was_on(conn, db_name, major, name),
        _ => for_db_in(conn, db_name).map(Some),
    }
}

/// [`for_db_or_was_in`] by the database's id.
pub fn for_database_or_was_in(conn: &rusqlite::Connection, database_id: &str, db_name: &str) -> Result<Option<Cluster>, String> {
    use rusqlite::OptionalExtension as _;
    let was: Option<(String, Option<i64>, Option<String>)> = conn
        .query_row("SELECT status, cluster_major, cluster_name FROM sql_databases WHERE id = ?1", [database_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()
        .map_err(|e| format!("the record of database {db_name}: {e}"))?;
    match was {
        None => for_db_or_was_in(conn, db_name),
        Some((status, major, name)) if status == "dropped" => was_on(conn, db_name, major, name),
        Some((_, major, name)) => recorded_for(conn, db_name, major.filter(|m| *m > 0).map(|m| m as u32), name.filter(|n| !n.is_empty() && n != pg_major::CLUSTER_NAME)).map(Some),
    }
}

/// The cluster a dropped database's record names, when it is still there.
fn was_on(conn: &rusqlite::Connection, db_name: &str, major: Option<i64>, name: Option<String>) -> Result<Option<Cluster>, String> {
    let major = major.filter(|m| *m > 0).map(|m| m as u32);
    let was_on = match (major, name.filter(|n| !n.is_empty() && n != pg_major::CLUSTER_NAME)) {
        (m, Some(n)) => for_named_in(conn, m.unwrap_or(0), &n),
        (Some(m), None) => lives_on_major_in(conn, m),
        (None, None) => Some(legacy_home_in(conn)),
    };
    match was_on {
        Some(c) if c.is_named() => still_k2s(c, db_name).map(Some),
        c => Ok(c),
    }
}

pub fn for_db(db_name: &str) -> Result<Cluster, String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    for_db_in(&conn, db_name)
}

/// Upsert a cluster record (keyed on major + name). A record never
/// changes `created_at`; `origin` and `role` stay as first recorded unless
/// `force_role` (the owner re-recording an adopted box).
pub fn record_in(conn: &rusqlite::Connection, c: &Cluster, force_role: bool) -> Result<(), String> {
    if !(10..=99).contains(&c.major) {
        return Err(format!("refusing to record a cluster without a major (port {})", c.port));
    }
    let now = now_secs();
    // `owner_project` and `wal_archive` are written on insert and by a
    // forced record (a named cluster's create) only; a refresh keeps them.
    let sql = if force_role {
        "INSERT INTO sql_clusters (major, name, port, data_dir, unit, start_conf, state, role, origin, created_at, updated_at, owner_project, wal_archive) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, ?11, ?12) \
         ON CONFLICT(major, name) DO UPDATE SET port = ?3, data_dir = ?4, unit = ?5, start_conf = ?6, state = ?7, \
           role = ?8, origin = ?9, updated_at = ?10, owner_project = ?11, wal_archive = ?12"
    } else {
        "INSERT INTO sql_clusters (major, name, port, data_dir, unit, start_conf, state, role, origin, created_at, updated_at, owner_project, wal_archive) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, ?11, ?12) \
         ON CONFLICT(major, name) DO UPDATE SET port = ?3, data_dir = ?4, unit = ?5, start_conf = ?6, state = ?7, \
           updated_at = ?10"
    };
    conn.execute(
        sql,
        rusqlite::params![
            c.major as i64,
            c.name,
            c.port as i64,
            c.data_dir,
            c.unit,
            c.start_conf,
            c.state,
            c.role,
            c.origin,
            now,
            c.owner_project,
            c.wal_archive as i64
        ],
    )
    .map(|_| ())
    .map_err(|e| format!("record cluster {}/{}: {e}", c.major, c.name))
}

/// `enable` read the 5432 cluster's major: record it (once; later reads
/// refresh its state). Before 0.46.3 nothing recorded it.
pub fn record_primary_major(conn: &rusqlite::Connection, major: u32) -> Result<Cluster, String> {
    let existing = primary_in(conn);
    if !existing.is_primary() {
        // No cluster on 5432 (the home cluster is another): nothing to
        // record there. A record from pg_wrapper's pick would name a
        // cluster the box doesn't have.
        return Ok(existing);
    }
    if !existing.synthesized && existing.major != major {
        // Live ≠ recorded (V6): never rewrite silently; the doctor fails.
        return Err(format!(
            "the 5432 cluster answers Postgres {major}, but {PRODUCT_NAME} recorded {} — run `{CLI_NAME} db doctor`",
            existing.major
        ));
    }
    if existing.synthesized {
        // A record of `<M>/main` elsewhere is that cluster: never moved to
        // 5432 by this upsert (keyed on major + name).
        if let Some(other) = for_named_in(conn, major, pg_major::CLUSTER_NAME).filter(|c| c.port != pg_major::PRIMARY_PORT) {
            return Err(format!(
                "Postgres {major} answers here, but {PRODUCT_NAME} recorded {} on {}, not on {} — run `{CLI_NAME} db doctor`",
                other.label(),
                other.port,
                pg_major::PRIMARY_PORT
            ));
        }
    }
    let mut c = if existing.synthesized { Cluster::layout(major, pg_major::PRIMARY_PORT, "baked") } else { existing };
    c.state = "online".into();
    record_in(conn, &c, false)?;
    Ok(c)
}

/// The major `k2 db create` uses without `--major` (PRD §2 goal 2, Q8):
/// the recorded `sql_server.default_major` (0201 pins an existing box to
/// its 5432 cluster's major; `k2 db default-major` moves it); unset, the
/// 5432 cluster's major (a box that already runs Postgres never silently
/// starts creating on another major); and only a box whose Postgres major
/// is unknown gets K2's new-install major ([`pg_major::NEW_INSTALL`]).
/// `.1` = it was set (exact: no fallback when its cluster can't be had).
pub fn default_major_in(conn: &rusqlite::Connection) -> (u32, bool) {
    let (m, source) = default_major_source_in(conn);
    (m, source != "new-install")
}

/// [`default_major_in`] with where it came from: `set` (the record),
/// `primary` (unset: the 5432 cluster's major) or `new-install`.
pub fn default_major_source_in(conn: &rusqlite::Connection) -> (u32, &'static str) {
    let set: Option<i64> = conn
        .query_row("SELECT default_major FROM sql_server WHERE id = 1", [], |r| r.get(0))
        .ok()
        .flatten();
    if let Some(m) = set.filter(|m| (10..=99).contains(m)) {
        return (m as u32, "set");
    }
    let home = primary_in(conn);
    match home.major {
        0 => (pg_major::NEW_INSTALL, "new-install"),
        // No cluster on 5432: the major of the first cluster K2 made.
        m if !home.is_primary() => (m, "home"),
        m => (m, "primary"),
    }
}

/// Where `k2 db create` without `--cluster` puts a new database, when that
/// isn't the cluster on 5432 (None then): `<M>/main` of the default major,
/// its port, or that it is made on the first create. A named cluster is one
/// workspace's (a point-in-time restore takes the whole cluster back), so
/// it is never the default for every workspace, even as the home cluster.
pub fn default_cluster_note_in(conn: &rusqlite::Connection) -> Option<String> {
    let (m, _) = default_major_source_in(conn);
    match for_major_in(conn, m) {
        Some(c) if c.is_primary() => None,
        Some(c) => Some(format!("in {} on {}", c.label(), c.port)),
        None => Some(format!("in {m}/main, which {PRODUCT_NAME} makes on the first create")),
    }
}

pub fn default_major() -> (u32, bool) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    default_major_in(&conn)
}

/// The owner pins the default major (`k2 db default-major <M>`). Only a
/// major [`pg_major::check_target`] accepts today.
pub fn set_default_major_in(conn: &rusqlite::Connection, major: u32) -> Result<(), pg_major::Refusal> {
    pg_major::check_target(major, false, pg_major::today_days())?;
    let _ = conn.execute(
        "UPDATE sql_server SET default_major = ?1, updated_at = ?2 WHERE id = 1",
        rusqlite::params![major as i64, now_secs()],
    );
    Ok(())
}

/// Record a database's cluster (create, and S5's switch step). A move
/// lands on `<M>/main` (named clusters keep their major), so the name goes.
pub fn set_db_major_in(conn: &rusqlite::Connection, database_id: &str, major: u32) -> Result<(), String> {
    conn.execute(
        "UPDATE sql_databases SET cluster_major = ?1, cluster_name = NULL WHERE id = ?2",
        rusqlite::params![major as i64, database_id],
    )
    .map(|_| ())
    .map_err(|e| format!("record database major: {e}"))
}

// ── the helper's answers (S2: `pg clusters`, `pg ensure-cluster <M>`) ──

/// One cluster in the helper's JSON:
/// `{"major":17,"name":"main","port":5433,"dataDir":"/var/lib/postgresql/17/main",
///   "running":true,"startConf":"auto"}` (`unit` optional; derived).
pub fn parse_helper_cluster(v: &serde_json::Value) -> Result<Cluster, String> {
    let major = v.get("major").and_then(serde_json::Value::as_u64).filter(|m| (10..=99).contains(m));
    let Some(major) = major else {
        return Err(format!("helper cluster without a valid major: {v}"));
    };
    let major = major as u32;
    let name = v.get("name").and_then(serde_json::Value::as_str).unwrap_or(pg_major::CLUSTER_NAME).to_string();
    let port = v
        .get("port")
        .and_then(serde_json::Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p > 0)
        .ok_or_else(|| format!("helper cluster {major}/{name} without a port"))?;
    let data_dir = v.get("dataDir").and_then(serde_json::Value::as_str).unwrap_or_default().to_string();
    let start_conf = match v.get("startConf").and_then(serde_json::Value::as_str).unwrap_or("auto") {
        s @ ("auto" | "manual" | "disabled") => s.to_string(),
        other => return Err(format!("helper cluster {major}/{name}: unknown start.conf {other:?}")),
    };
    let state = match v.get("running").and_then(serde_json::Value::as_bool) {
        Some(true) => "online",
        Some(false) => "down",
        None => "unknown",
    };
    let k2_layout = name == pg_major::CLUSTER_NAME && data_dir == pg_major::data_dir(major);
    let name_is_named = name != pg_major::CLUSTER_NAME;
    Ok(Cluster {
        major,
        unit: v
            .get("unit")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("postgresql@{major}-{name}.service")),
        name,
        port,
        data_dir,
        // Anything outside K2's layout (another name, a data dir outside
        // /var/lib/postgresql) is never K2's to create into (§10).
        role: if k2_layout { "k2".into() } else { "foreign".into() },
        origin: "adopted".into(),
        state: state.into(),
        start_conf,
        synthesized: false,
        owner_project: None,
        wal_archive: v.get("walArchive").and_then(serde_json::Value::as_bool).unwrap_or(false),
        // Protocol 15: the helper's own word on a non-`main` row.
        k2_named: (name_is_named).then(|| v.get("k2Named").and_then(serde_json::Value::as_bool)).flatten(),
    })
}

/// `pg clusters`: a JSON array or `{"clusters":[…]}`.
pub fn parse_helper_clusters(raw: &str) -> Result<Vec<Cluster>, String> {
    let v: serde_json::Value =
        serde_json::from_str(raw.trim()).map_err(|e| format!("helper clusters: not JSON ({e})"))?;
    let arr = match &v {
        serde_json::Value::Array(a) => a.clone(),
        _ => v
            .get("clusters")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .ok_or_else(|| "helper clusters: no `clusters` array".to_string())?,
    };
    arr.iter().map(parse_helper_cluster).collect()
}

/// Fold the helper's view into the records: known clusters get their
/// port/state/start.conf refreshed; a K2-layout cluster K2 didn't know is
/// recorded `adopted` (the 5432 one on a box with no records stays the
/// `k2` primary, `baked`); anything else is recorded `foreign`. Returns
/// the records after.
pub fn fold_helper_view_in(conn: &rusqlite::Connection, seen: &[Cluster]) -> Result<Vec<Cluster>, String> {
    let known = list_in(conn);
    let nothing_recorded = known.is_empty();
    for c in seen {
        let mut rec = c.clone();
        if let Some(k) = known.iter().find(|k| k.major == c.major && k.name == c.name) {
            rec.role = k.role.clone();
            rec.origin = k.origin.clone();
            rec.owner_project = k.owner_project.clone();
            rec.wal_archive = k.wal_archive;
            // prd-named-pg-clusters-v1 §5: a named cluster stays K2's only
            // while the helper vouches for it (recorded by the helper AND
            // matching what runs). An explicit "no" = state unknown, and
            // every verb on it refuses; an older helper (no word) changes
            // nothing.
            if rec.is_named() && rec.role == "k2" && c.k2_named == Some(false) {
                rec.state = "unknown".into();
            }
        } else if rec.is_named() {
            // A named cluster K2 has no record of is never K2's here, even
            // when the helper made it: only `k2 db cluster create`
            // records one (it answers again for a cluster it made).
            rec.role = "foreign".into();
            rec.origin = "adopted".into();
        } else if rec.role == "k2" {
            if nothing_recorded && rec.is_primary() {
                rec.origin = "baked".into();
            } else {
                rec.role = "adopted".into();
                rec.origin = "adopted".into();
            }
        }
        record_in(conn, &rec, false)?;
    }
    for k in known {
        if !seen.iter().any(|c| c.major == k.major && c.name == k.name) {
            let _ = conn.execute(
                "UPDATE sql_clusters SET state = 'unknown', updated_at = ?3 WHERE major = ?1 AND name = ?2",
                rusqlite::params![k.major as i64, k.name, now_secs()],
            );
        }
    }
    Ok(list_in(conn))
}

/// Read the box's clusters through the helper (`pg clusters`, protocol 9)
/// and fold them into the records.
pub fn reconcile(ops: &dyn SystemOps) -> Result<Vec<Cluster>, String> {
    let raw = ops.run_helper(&["clusters"], None)?;
    let seen = parse_helper_clusters(&raw)?;
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        fold_helper_view_in(&conn, &seen)?;
    }
    for line in repair_strays(ops, &seen) {
        eprintln!("[db] clusters: {line}");
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    Ok(list_in(&conn))
}

/// The question each cluster answers for [`repair_strays`]: its databases.
pub const DATNAMES_SQL: &str = "SELECT datname FROM pg_catalog.pg_database WHERE NOT datistemplate;\n";

/// What an older enable left on a box whose clusters weren't on 5432. It
/// read the major through pg_wrapper's pick (the only cluster then) and
/// recorded `<M>/main` on 5432; databases made while that record was there
/// went where pg_wrapper sent them. After the helper's view is folded in:
///
/// 1. A live database recorded on the `<M>/main` on 5432 (or with no record
///    of its cluster) that this cluster doesn't have, and that exactly one
///    other cluster of K2's has, with no other record claiming it there: its
///    record names that cluster. Nothing at all changes while any of K2's
///    clusters isn't running or can't say its databases (it could hold
///    one). A database is left as it is while one of its moves is open, and
///    so is a name two such records share. The record changes only if it
///    still says what it said when the clusters were asked.
/// 2. A `<M>/main` record on 5432 the box doesn't have (no cluster on 5432
///    in the helper's view), with no live database left on it: forgotten,
///    under the same lock as the records' changes.
///
/// Returns what it did, one line each.
pub fn repair_strays(ops: &dyn SystemOps, seen: &[Cluster]) -> Vec<String> {
    type Rec = (String, String, Option<i64>, Option<String>);
    const OPEN_MOVE: &str = "EXISTS (SELECT 1 FROM sql_moves m WHERE m.database_id = d.id \
         AND m.state IN ('queued','checking','copying','verifying','switching','interrupted'))";
    const ON_REC: &str = "d.status != 'dropped' AND (d.cluster_name IS NULL OR d.cluster_name IN ('', 'main')) \
         AND (d.cluster_major IS NULL OR d.cluster_major = ?1)";
    let (rec, phantom, candidates, clusters, not_running) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        // The `<M>/main` on 5432 record; on a box with no record and no
        // cluster on 5432, the legacy cluster the records of databases
        // without a cluster of their own still lead to (`legacy_home_in`).
        let rec = match conn.query_row(
            &format!("SELECT {COLS} FROM sql_clusters WHERE port = ?1 AND name = ?2"),
            rusqlite::params![pg_major::PRIMARY_PORT as i64, pg_major::CLUSTER_NAME],
            from_row,
        ) {
            Ok(r) => r,
            Err(_) if !seen.iter().any(|c| c.port == pg_major::PRIMARY_PORT) => {
                let legacy = legacy_home_in(&conn);
                if !legacy.synthesized {
                    return Vec::new();
                }
                legacy
            }
            Err(_) => return Vec::new(),
        };
        let phantom = !seen.iter().any(|c| c.port == pg_major::PRIMARY_PORT || (c.major == rec.major && c.name == rec.name));
        let candidates: Vec<Rec> = conn
            .prepare(&format!("SELECT d.id, d.name, d.cluster_major, d.cluster_name FROM sql_databases d WHERE {ON_REC} AND NOT {OPEN_MOVE}"))
            .and_then(|mut st| {
                st.query_map([rec.major as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                    .map(|it| it.flatten().collect())
            })
            .unwrap_or_default();
        // Only those whose record still leads there: a major with a record
        // of its own `<M>/main` lives on it.
        let candidates: Vec<Rec> = if rec.synthesized {
            candidates.into_iter().filter(|(_, _, m, _)| m.filter(|m| *m > 0).is_none_or(|m| for_major_in(&conn, m as u32).is_none())).collect()
        } else {
            candidates
        };
        // Every cluster of K2's the box has: each must answer.
        let mine: Vec<Cluster> = list_in(&conn)
            .into_iter()
            .filter(|c| c.role == "k2" || c.role == "adopted")
            .filter(|c| seen.iter().any(|s| s.major == c.major && s.name == c.name))
            .collect();
        let not_running: Vec<String> = mine.iter().filter(|c| c.state != "online").map(Cluster::label).collect();
        (rec, phantom, candidates, mine, not_running)
    };
    let mut out = Vec::new();
    if !candidates.is_empty() {
        if !not_running.is_empty() {
            out.push(format!("left the records as they are: {} isn't running, and could hold a database recorded elsewhere", not_running.join(", ")));
            return out;
        }
        // Every cluster's databases, or no change at all.
        let mut has: Vec<(Cluster, Vec<String>)> = Vec::new();
        for c in clusters {
            let names = c
                .helper_psql(ops, "postgres", &["-v", "ON_ERROR_STOP=1", "-tA"], Some(DATNAMES_SQL.as_bytes()))
                .map(|o| o.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect::<Vec<_>>())
                .and_then(|n| if n.iter().any(|d| d == "postgres") { Ok(n) } else { Err("its answer has no postgres database".into()) });
            match names {
                Ok(n) => has.push((c, n)),
                Err(e) => {
                    out.push(format!("left the records as they are: {} didn't say its databases ({e})", c.label()));
                    return out;
                }
            }
        }
        let same = |a: &Cluster, b: &Cluster| a.major == b.major && a.name == b.name;
        let rec_answered = has.iter().find(|(c, _)| same(c, &rec)).map(|(_, n)| n.clone());
        let db = k2_core::db::shared();
        let conn = db.lock();
        for (id, name, major, cname) in &candidates {
            match (&rec_answered, phantom) {
                (Some(n), _) if n.contains(name) => continue,
                (None, false) => continue,
                _ => {}
            }
            // Two such records of one name: which is which can't be told.
            if candidates.iter().filter(|(_, n, _, _)| n == name).count() > 1 {
                out.push(format!("left database {name} as it is: more than one record of that name is on {}", rec.label()));
                continue;
            }
            let found: Vec<&Cluster> = has.iter().filter(|(c, n)| !same(c, &rec) && n.contains(name)).map(|(c, _)| c).collect();
            let [there] = found.as_slice() else {
                continue;
            };
            // Another live record already on that cluster with that name
            // is that one's database, never this one's.
            let claimed = conn
                .prepare("SELECT cluster_major, cluster_name FROM sql_databases WHERE name = ?1 AND id != ?2 AND status != 'dropped'")
                .and_then(|mut st| {
                    st.query_map(rusqlite::params![name, id], |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<String>>(1)?)))
                        .map(|it| it.flatten().collect::<Vec<_>>())
                })
                .unwrap_or_default()
                .into_iter()
                .any(|(m, n)| {
                    let m = m.filter(|m| *m > 0).map(|m| m as u32);
                    let n = n.filter(|n| !n.is_empty() && n != pg_major::CLUSTER_NAME);
                    recorded_for(&conn, name, m, n).is_ok_and(|c| same(&c, there))
                });
            if claimed {
                continue;
            }
            // Only while the record still says what it said when the
            // clusters were asked (a move, a switch or a drop since wins).
            let named = there.is_named().then(|| there.name.clone());
            let changed = conn
                .execute(
                    &format!(
                        "UPDATE sql_databases AS d SET cluster_major = ?2, cluster_name = ?3 WHERE d.id = ?4 AND {ON_REC} \
                         AND d.cluster_major IS ?5 AND d.cluster_name IS ?6 AND NOT {OPEN_MOVE}"
                    ),
                    rusqlite::params![rec.major as i64, there.major as i64, named, id, major, cname],
                )
                .unwrap_or(0);
            if changed == 1 {
                out.push(format!(
                    "database {name} was recorded on {} on {}, but that cluster doesn't have it; it is in {} on {}, and its record says so now",
                    rec.label(),
                    rec.port,
                    there.label(),
                    there.port
                ));
            }
        }
        if phantom && !rec.synthesized {
            forget_phantom(&conn, &rec, &mut out);
        }
        return out;
    }
    if phantom && !rec.synthesized {
        let db = k2_core::db::shared();
        let conn = db.lock();
        forget_phantom(&conn, &rec, &mut out);
    }
    out
}

/// [`repair_strays`]' second step, under the caller's lock: the `<M>/main`
/// on 5432 record the box doesn't have goes when no live database is left
/// on it.
fn forget_phantom(conn: &rusqlite::Connection, rec: &Cluster, out: &mut Vec<String>) {
    let left: i64 = conn
        .query_row(
            "SELECT count(*) FROM sql_databases WHERE status != 'dropped' AND (cluster_name IS NULL OR cluster_name IN ('', 'main')) \
             AND (cluster_major IS NULL OR cluster_major = ?1)",
            rusqlite::params![rec.major as i64],
            |r| r.get(0),
        )
        .unwrap_or(1);
    if left == 0
        && conn
            .execute(
                "DELETE FROM sql_clusters WHERE major = ?1 AND name = ?2 AND port = ?3",
                rusqlite::params![rec.major as i64, rec.name, pg_major::PRIMARY_PORT as i64],
            )
            .is_ok_and(|n| n == 1)
    {
        out.push(format!(
            "forgot the record of {} on {}: this box has no cluster on {}, and no database is recorded there",
            rec.label(),
            rec.port,
            rec.port
        ));
    } else if left > 0 {
        out.push(format!(
            "{} on {} is recorded but this box has no cluster on {}; {left} database(s) still recorded there could not be found elsewhere — see `{CLI_NAME} db doctor`",
            rec.label(),
            rec.port,
            rec.port
        ));
    }
}

/// Make sure `major` has a running K2 cluster: the record when it is
/// there, else `pg ensure-cluster <M>` (protocol 9: packages if missing,
/// `pg_createcluster` on the next free band port, the RAM fence,
/// `wal_level = logical`, `password_encryption = scram-sha-256`), then
/// record it `created`. Refuses a major the policy refuses, an answer off
/// K2's layout, and a port outside the band or already recorded.
pub fn ensure_cluster(ops: &dyn SystemOps, major: u32, preview: bool) -> Result<Cluster, EnsureError> {
    pg_major::check_target(major, preview, pg_major::today_days()).map_err(EnsureError::Policy)?;
    if let Some(c) = for_major(major) {
        if c.role == "foreign" {
            return Err(EnsureError::Refused(not_k2_cluster_hint(&c)));
        }
        return Ok(c);
    }
    let raw = ops
        .run_helper(&["ensure-cluster", &major.to_string()], None)
        .map_err(EnsureError::Helper)?;
    let v: serde_json::Value =
        serde_json::from_str(raw.trim()).map_err(|e| EnsureError::Helper(format!("ensure-cluster: not JSON ({e})")))?;
    let mut c = parse_helper_cluster(&v).map_err(EnsureError::Helper)?;
    if c.major != major || c.role != "k2" {
        return Err(EnsureError::Helper(format!(
            "ensure-cluster {major} answered {}/{} in {} — not {PRODUCT_NAME}'s layout",
            c.major, c.name, c.data_dir
        )));
    }
    if !pg_major::in_band(c.port) {
        return Err(EnsureError::Helper(format!(
            "ensure-cluster {major} answered port {}, outside {PRODUCT_NAME}'s band {}-{}",
            c.port,
            pg_major::BAND.0,
            pg_major::BAND.1
        )));
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    if let Some(other) = list_in(&conn).into_iter().find(|k| k.port == c.port && k.major != major) {
        return Err(EnsureError::Helper(format!(
            "ensure-cluster {major} answered port {}, which {PRODUCT_NAME} recorded for the {} cluster",
            c.port, other.major
        )));
    }
    c.origin = if c.is_primary() && list_in(&conn).is_empty() { "baked".into() } else { "created".into() };
    record_in(&conn, &c, false).map_err(EnsureError::Helper)?;
    Ok(c)
}

/// Why `k2 db create` refuses a cluster K2 didn't make (`foreign`: off
/// K2's layout or a named cluster the helper didn't make; `adopted`: K2's
/// layout, made by hand): which cluster, the rule, and what the owner can
/// do. K2 has no verb that takes over, forgets or removes such a cluster
/// (the root helper refuses `pg drop-cluster`), so the hint says so.
pub fn not_k2_cluster_hint(c: &Cluster) -> String {
    let dir = if c.data_dir.is_empty() { "unknown".to_string() } else { c.data_dir.clone() };
    format!(
        "{major}/{name} on this box is a cluster {PRODUCT_NAME} didn't make (port {port}, data {dir}; recorded {role}). \
{PRODUCT_NAME} never creates databases in, takes over or removes a cluster made outside {PRODUCT_NAME}. \
Create on a cluster {PRODUCT_NAME} runs instead (`{CLI_NAME} db clusters` lists them; without --major {PRODUCT_NAME} uses the box default), \
or make one of {PRODUCT_NAME}'s own beside it: `{CLI_NAME} db cluster create {major} --name <name>`. \
{PRODUCT_NAME} has no command to take this cluster over or forget it, and removing it by hand isn't enough today ({PRODUCT_NAME} keeps its record and still refuses): \
ask for it with `{CLI_NAME} feedback ask`.",
        major = c.major,
        name = c.name,
        port = c.port,
        role = c.role,
    )
}

// ── named clusters (prd-named-pg-clusters-v1, protocol 15) ─────────────

/// `k2 db cluster create <M> --name <name>`: the helper makes `<M>/<name>`
/// (or answers it again when it made it before), K2 records it `k2` /
/// `created`, dedicated to `project`. Refuses: a policy-refused major, a
/// bad name, a name or port K2 recorded for another cluster, a cluster of
/// that name that isn't K2's (`17/k2db`), one that is another workspace's,
/// an answer the helper doesn't vouch for (`k2Named`), off K2's layout or
/// outside the band.
pub fn ensure_named_cluster(
    ops: &dyn SystemOps,
    major: u32,
    name: &str,
    port: Option<u16>,
    wal_archive: bool,
    project: &str,
) -> Result<Cluster, EnsureError> {
    use k2_root_proto::pg_named::{self as named, ClusterName};
    pg_major::check_target(major, false, pg_major::today_days()).map_err(EnsureError::Policy)?;
    if name == pg_major::CLUSTER_NAME {
        // `<M>/main` is the major's own cluster, every workspace's: nothing
        // needs one made by hand (the default for new databases is made on
        // the first create that needs it), and a named cluster is one
        // workspace's.
        return Err(EnsureError::Usage(format!(
            "main is the {major}/main cluster {PRODUCT_NAME} makes itself, for every workspace: a plain `{CLI_NAME} db create` (or `--major {major}`) makes it when a database needs it, and no database service waits for it. A named cluster is one workspace's: give it another name"
        )));
    }
    let Some(n) = ClusterName::parse(name) else {
        return Err(EnsureError::Usage(format!(
            "{name:?} is not a cluster name {PRODUCT_NAME} makes: 2-24 of a-z, 0-9 and _, starting with a letter, never main"
        )));
    };
    if let Some(p) = port {
        if p == pg_major::PRIMARY_PORT || !pg_major::in_band(p) {
            return Err(EnsureError::Usage(format!(
                "--port {p}: a named cluster takes a port in {PRODUCT_NAME}'s band {}-{} other than {}",
                pg_major::BAND.0 + 1,
                pg_major::BAND.1,
                pg_major::PRIMARY_PORT
            )));
        }
    }
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        for k in list_in(&conn) {
            if k.name == name && k.major != major {
                return Err(EnsureError::Refused(format!(
                    "the name {name} is already {}: cluster names are one per box",
                    k.label()
                )));
            }
            if k.name == name && k.major == major {
                if k.role != "k2" {
                    return Err(EnsureError::Refused(not_k2_cluster_hint(&k)));
                }
                if k.owner_project.as_deref().is_some_and(|o| o != project) {
                    return Err(EnsureError::NotYours(format!("{} belongs to another workspace", k.label())));
                }
            }
        }
    }
    ops.helper_pgnamed().map_err(EnsureError::Helper)?;
    let token = named::ref_token(k2_root_proto::pg_major::PgMajor::new(major).expect("checked by policy"), &n);
    let port_s = port.map(|p| p.to_string());
    let mut argv: Vec<&str> = vec!["ensure-cluster", &token];
    if let Some(p) = port_s.as_deref() {
        argv.push(p);
    }
    if wal_archive {
        argv.push("--wal-archive");
    }
    let raw = ops.run_helper(&argv, None).map_err(|e| {
        if e.contains("name_taken") || e.contains("not_k2_cluster") {
            EnsureError::Refused(e)
        } else {
            EnsureError::Helper(e)
        }
    })?;
    let v: serde_json::Value =
        serde_json::from_str(raw.trim()).map_err(|e| EnsureError::Helper(format!("ensure-cluster: not JSON ({e})")))?;
    let mut c = parse_helper_cluster(&v).map_err(EnsureError::Helper)?;
    if c.major != major || c.name != name || c.k2_named != Some(true) || c.data_dir != named::data_dir(major, name) {
        return Err(EnsureError::Helper(format!(
            "ensure-cluster {token} answered {} in {} (k2Named {:?}) — not a named cluster the helper made",
            c.label(),
            c.data_dir,
            c.k2_named
        )));
    }
    if !pg_major::in_band(c.port) || c.port == pg_major::PRIMARY_PORT {
        return Err(EnsureError::Helper(format!("ensure-cluster {token} answered port {}, not a band port other than 5432", c.port)));
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    if let Some(other) = list_in(&conn).into_iter().find(|k| k.port == c.port && !(k.major == major && k.name == name)) {
        return Err(EnsureError::Helper(format!(
            "ensure-cluster {token} answered port {}, which {PRODUCT_NAME} recorded for {}",
            c.port,
            other.label()
        )));
    }
    c.role = "k2".into();
    c.origin = "created".into();
    c.owner_project = Some(project.to_string());
    c.wal_archive = v.get("walArchive").and_then(serde_json::Value::as_bool).unwrap_or(wal_archive);
    record_in(&conn, &c, true).map_err(EnsureError::Helper)?;
    Ok(c)
}

/// A named cluster K2 made, for a verb from `project` (None = the owner,
/// any workspace's): its record, `k2`, `created`, the caller's.
pub fn named_target(spec: &str, project: Option<&str>) -> Result<Cluster, EnsureError> {
    let c = for_name(spec).ok_or_else(|| {
        EnsureError::NotFound(format!("no named cluster {spec} on this box (`{CLI_NAME} db clusters`; `{CLI_NAME} db cluster create <M> --name <name>`)"))
    })?;
    if c.role != "k2" || c.origin != "created" {
        return Err(EnsureError::Refused(not_k2_cluster_hint(&c)));
    }
    if let (Some(p), Some(o)) = (project, c.owner_project.as_deref()) {
        if p != o {
            return Err(EnsureError::NotYours(format!(
                "{} is dedicated to another workspace; only that workspace (or the owner) creates databases in it or restarts it",
                c.label()
            )));
        }
    }
    Ok(c)
}

/// `k2 db cluster restart <name>`: the helper restarts that named cluster
/// (and only one it made).
pub fn restart_named(ops: &dyn SystemOps, c: &Cluster) -> Result<serde_json::Value, EnsureError> {
    ops.helper_pgnamed().map_err(EnsureError::Helper)?;
    let wire = c.wire();
    let raw = ops.run_helper(&["systemctl", "restart", &wire], None).map_err(|e| {
        if e.contains("not_k2_cluster") {
            EnsureError::Refused(e)
        } else {
            EnsureError::Helper(e)
        }
    })?;
    Ok(serde_json::from_str(raw.trim()).unwrap_or_else(|_| serde_json::json!({"unit": c.unit})))
}

/// `k2 db cluster archive <name> on|off` (0.46.17): the helper turns WAL
/// archiving on or off on that named cluster (`pg wal-archive <M>-<name>
/// on|off`, protocol 18: the same canned conf and spool as `create
/// --wal-archive`; off removes the conf and keeps the spool), restarts it
/// when it runs, and K2's record follows. Already so: the helper answers
/// `changed: false` and nothing restarts. The caller has resolved and
/// gated the cluster ([`named_target`]).
pub fn archive_named(ops: &dyn SystemOps, c: &Cluster, on: bool) -> Result<serde_json::Value, EnsureError> {
    ops.helper_pgarchive().map_err(EnsureError::Helper)?;
    let wire = c.wire();
    let raw = ops.run_helper(&["wal-archive", &wire, if on { "on" } else { "off" }], None).map_err(|e| {
        if e.contains("not_k2_cluster") {
            EnsureError::Refused(e)
        } else {
            EnsureError::Helper(e)
        }
    })?;
    let v: serde_json::Value =
        serde_json::from_str(raw.trim()).map_err(|e| EnsureError::Helper(format!("wal-archive: not JSON ({e})")))?;
    let vouched = v.get("k2Named").and_then(serde_json::Value::as_bool) == Some(true);
    let same = v.get("major").and_then(serde_json::Value::as_u64) == Some(u64::from(c.major))
        && v.get("name").and_then(serde_json::Value::as_str) == Some(c.name.as_str());
    let now_on = v.get("walArchive").and_then(serde_json::Value::as_bool);
    if !vouched || !same || now_on != Some(on) {
        return Err(EnsureError::Helper(format!(
            "wal-archive {wire} answered {}/{} (k2Named {vouched}, walArchive {now_on:?}) — not the change asked for",
            v.get("major").unwrap_or(&serde_json::Value::Null),
            v.get("name").unwrap_or(&serde_json::Value::Null)
        )));
    }
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "UPDATE sql_clusters SET wal_archive = ?3, updated_at = ?4 WHERE major = ?1 AND name = ?2",
            rusqlite::params![c.major as i64, c.name, on as i64, now_secs()],
        )
        .map_err(|e| EnsureError::Helper(format!("record the archive setting: {e}")))?;
    }
    let flag = |k: &str| v.get(k).and_then(serde_json::Value::as_bool).unwrap_or(false);
    let mut out = serde_json::json!({
        "cluster": c.label(),
        "walArchive": on,
        "changed": flag("changed"),
        "restarted": flag("restarted"),
        "walSpool": k2_root_proto::pg_named::wal_spool(c.major, &c.name),
    });
    if !on {
        out["walSpoolKept"] = serde_json::json!(flag("walSpoolKept"));
    }
    Ok(out)
}

/// What k2-watch reads (prd-named-pg-clusters-v1 §8): connections, each
/// database's size and the WAL archiver, by one fixed query as postgres.
/// `archiver.currentLsn` (0.46.17) is `pg_current_wal_lsn()` as text
/// (`0/1A2B3C4D`), read as the live dual-run reads it; null on a server in
/// recovery, where it has no current write position.
pub const HEALTH_SQL: &str = "SELECT json_build_object(\
'connections', (SELECT count(*) FROM pg_catalog.pg_stat_activity WHERE backend_type = 'client backend'), \
'maxConnections', current_setting('max_connections')::int, \
'archiveMode', current_setting('archive_mode'), \
'databases', (SELECT coalesce(json_agg(json_build_object('name', datname, 'bytes', pg_catalog.pg_database_size(datname)) ORDER BY datname), '[]'::json) \
FROM pg_catalog.pg_database WHERE NOT datistemplate), \
'archiver', (SELECT json_build_object('archivedCount', archived_count, 'lastArchivedAt', last_archived_time, \
'failedCount', failed_count, 'lastFailedAt', last_failed_time, \
'currentLsn', CASE WHEN pg_catalog.pg_is_in_recovery() THEN NULL ELSE pg_catalog.pg_current_wal_lsn()::text END) \
FROM pg_catalog.pg_stat_archiver));\n";

/// The health block of a cluster that isn't running: `online: false`, and
/// the archiver's fields (`currentLsn` among them) null, so a reader finds
/// `archiver.currentLsn` on every K2 cluster.
pub fn health_down() -> serde_json::Value {
    serde_json::json!({
        "online": false,
        "archiver": {"archivedCount": null, "lastArchivedAt": null, "failedCount": null, "lastFailedAt": null, "currentLsn": null},
    })
}

/// One K2 cluster's health block (never a foreign one: the caller filters).
pub fn health_of(ops: &dyn SystemOps, c: &Cluster) -> serde_json::Value {
    if c.state != "online" {
        return health_down();
    }
    match c.helper_psql(ops, "postgres", &["-v", "ON_ERROR_STOP=1", "-tA"], Some(HEALTH_SQL.as_bytes())) {
        Ok(out) => match serde_json::from_str::<serde_json::Value>(out.trim()) {
            Ok(mut v) => {
                v["online"] = serde_json::json!(true);
                v
            }
            Err(_) => serde_json::json!({"online": true, "error": "the health query answered no JSON"}),
        },
        Err(e) => serde_json::json!({"online": true, "error": e}),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnsureError {
    /// The version policy refuses the major (exit 3, its code).
    Policy(pg_major::Refusal),
    /// K2 refuses (adopted/foreign cluster).
    Refused(String),
    /// The helper failed or is too old (`helper_needed: …`).
    Helper(String),
    /// A malformed name or port (named clusters).
    Usage(String),
    /// A named cluster that is another workspace's.
    NotYours(String),
    /// No such named cluster.
    NotFound(String),
}

impl EnsureError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Policy(r) => r.code(),
            Self::Refused(_) => "cluster_refused",
            Self::Helper(h) if h.starts_with("helper_needed") => "helper_needed",
            Self::Helper(_) => "cluster_unavailable",
            Self::Usage(_) => "usage",
            Self::NotYours(_) => "cluster_not_yours",
            Self::NotFound(_) => "not_found",
        }
    }
    pub fn hint(&self) -> String {
        match self {
            Self::Policy(r) => r.hint(),
            Self::Refused(h) | Self::Helper(h) | Self::Usage(h) | Self::NotYours(h) | Self::NotFound(h) => h.clone(),
        }
    }
    /// The HTTP status the routes answer with.
    pub fn status(&self) -> &'static str {
        match self {
            Self::Usage(_) => "400 Bad Request",
            Self::NotYours(_) => "403 Forbidden",
            Self::NotFound(_) => "404 Not Found",
            Self::Helper(h) if !h.starts_with("helper_needed") => "502 Bad Gateway",
            _ => "409 Conflict",
        }
    }
}

/// Clusters that hold K2 databases (role `k2` or `adopted`), plus the
/// legacy primary when nothing is recorded yet.
pub fn k2_clusters_in(conn: &rusqlite::Connection) -> Vec<Cluster> {
    let mut v: Vec<Cluster> = list_in(conn).into_iter().filter(Cluster::holds_k2_databases).collect();
    if v.is_empty() {
        v.push(primary_in(conn));
    }
    v
}

pub fn k2_clusters() -> Vec<Cluster> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_clusters_in(&conn)
}

/// Per-database majors for status (`databases[].major`, the upgrades
/// available today).
pub fn database_majors_in(conn: &rusqlite::Connection) -> Vec<(String, String, u32)> {
    let primary = legacy_home_in(conn).major;
    let Ok(mut st) = conn.prepare(
        "SELECT id, name, cluster_major FROM sql_databases WHERE status != 'dropped' ORDER BY created_at",
    ) else {
        return vec![];
    };
    st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<i64>>(2)?)))
        .map(|it| {
            it.flatten()
                .map(|(id, name, m)| (id, name, m.filter(|m| *m > 0).map(|m| m as u32).unwrap_or(primary)))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "cluster_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "cluster_home_tests.rs"]
mod home_tests;

#[cfg(test)]
#[path = "cluster_repair_tests.rs"]
mod repair_tests;
