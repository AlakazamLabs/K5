//! Accounts, tokens, runs and the usage ledger, in one SQLite file.
//!
//! WAL with `synchronous = FULL`: every commit is fsynced, so a run's start
//! is on disk before it costs anything. The admin commands open the same
//! file beside the running service; what they change counts at the next
//! request.
//!
//! - A token is stored as the HMAC-SHA256 of its id and secret under the
//!   pepper, never the secret. Every check does the same work whether the
//!   id is unknown, the secret wrong, or the token expired or revoked, and
//!   gives one answer.
//! - `ledger` is append-only (triggers refuse an update or a delete): one
//!   `start` at the guest's Ready, one `end`.
//! - **Billing never needs the guest's help.** A run whose guest was Ready
//!   is billed from its Ready to its end, however it ended, unless the end
//!   is ours ([`End::ours`]): the service's own failure, its restart, or
//!   the kill switch. A guest that powers off, kills its init or breaks
//!   its stream pays for the time it had.
//! - A run's env is never here ([`crate`]).

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use hmac::{Hmac, Mac};
use k2_node::admin::vm::{VmNetwork, VmSize};
use k2_node_proto::crypto::{hex, random_bytes};
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction, TransactionBehavior};
use serde_json::{json, Value};

use crate::config::Pepper;

pub const SCOPES: [&str; 3] = ["run", "read", "usage"];
/// The shortest bill for a start.
pub const MIN_BILLED_SECS: u64 = 60;

const SCHEMA: &str = "
CREATE TABLE accounts (
  id TEXT PRIMARY KEY, issuer TEXT NOT NULL, ext_id TEXT NOT NULL, held INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL,
  UNIQUE (issuer, ext_id));
CREATE TABLE tokens (
  id TEXT PRIMARY KEY, account_id TEXT NOT NULL REFERENCES accounts (id), mac BLOB NOT NULL, scopes TEXT NOT NULL, created_at INTEGER NOT NULL,
  expires_at INTEGER, cap_microusd INTEGER, max_size TEXT NOT NULL, revoked INTEGER NOT NULL DEFAULT 0);
CREATE TABLE runs (
  n INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL UNIQUE,
  account_id TEXT NOT NULL REFERENCES accounts (id), token_id TEXT NOT NULL REFERENCES tokens (id),
  state TEXT NOT NULL, outcome TEXT, exit_code INTEGER, signal INTEGER, reason TEXT, message TEXT,
  size TEXT NOT NULL, network TEXT NOT NULL, label TEXT NOT NULL, argv TEXT NOT NULL, timeout_secs INTEGER NOT NULL,
  created_at INTEGER NOT NULL, ready_at INTEGER, ended_at INTEGER,
  price INTEGER NOT NULL, max_cost INTEGER NOT NULL, billed_secs INTEGER NOT NULL DEFAULT 0, cost_microusd INTEGER NOT NULL DEFAULT 0,
  -- How long it is known to have run since Ready (the heartbeat).
  ran_ms INTEGER NOT NULL DEFAULT 0,
  -- Its VM, as root knows it, until root released it.
  vm_key TEXT, vm_account TEXT, vm_ws_key TEXT, released INTEGER NOT NULL DEFAULT 0,
  files_gone INTEGER NOT NULL DEFAULT 0);
CREATE INDEX runs_account ON runs (account_id, n);
CREATE INDEX runs_open ON runs (state) WHERE state != 'ended';
CREATE INDEX runs_vm ON runs (n) WHERE vm_key IS NOT NULL AND released = 0;
CREATE INDEX runs_files ON runs (ended_at) WHERE files_gone = 0;
CREATE TABLE ledger (
  seq INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL CHECK (kind IN ('start', 'end')),
  run_id TEXT NOT NULL, account_id TEXT NOT NULL, token_id TEXT NOT NULL, size TEXT NOT NULL, price INTEGER NOT NULL,
  at INTEGER NOT NULL, month TEXT NOT NULL,
  -- End records: what was measured, and what is billed for it.
  ran_ms INTEGER, billed_secs INTEGER, cost_microusd INTEGER, outcome TEXT, reason TEXT,
  UNIQUE (run_id, kind));
CREATE INDEX ledger_account ON ledger (account_id, month) WHERE kind = 'end';
CREATE INDEX ledger_token ON ledger (token_id, month) WHERE kind = 'end';
CREATE TRIGGER ledger_no_update BEFORE UPDATE ON ledger BEGIN SELECT RAISE(ABORT, 'the ledger is append-only'); END;
CREATE TRIGGER ledger_no_delete BEFORE DELETE ON ledger BEGIN SELECT RAISE(ABORT, 'the ledger is append-only'); END;
PRAGMA user_version = 1;
";

/// Version 2: zero retention per account, and an index for deleting old
/// run records.
const SCHEMA_2: &str = "
ALTER TABLE accounts ADD COLUMN zero_retention INTEGER NOT NULL DEFAULT 0;
CREATE INDEX runs_gone ON runs (ended_at) WHERE files_gone = 1;
PRAGMA user_version = 2;
";

/// Version 3: an account's ended runs, for keeping only its newest.
const SCHEMA_3: &str = "
CREATE INDEX runs_ended ON runs (account_id, n) WHERE state = 'ended';
PRAGMA user_version = 3;
";

/// What a list's runs may hold of argv and labels, in bytes: past it the
/// list stops early and says there is more.
pub const LIST_BYTES: usize = 1 << 20;
/// Pages the database keeps free for its next rows (1 MiB of 4 KiB pages);
/// what is past them goes back to the file system.
const FREE_PAGES: i64 = 256;

// ── Billing ───────────────────────────────────────────────────────────

/// Whole seconds, rounded up, at least a minute.
pub fn billed_secs(ran_ms: u64) -> u64 {
    ran_ms.div_ceil(1000).max(MIN_BILLED_SECS)
}

/// Micro-dollars for `secs` at `price` micro-dollars an hour, rounded up.
pub fn cost(price: u64, secs: u64) -> u64 {
    (price * secs).div_ceil(3600)
}

/// The UTC month of a unix time, `2026-12`.
pub fn month_of(t: i64) -> String {
    k2_node::queue_store::day_of(t)[..7].to_string()
}

pub fn parse_size(s: &str) -> Option<VmSize> {
    VmSize::ALL.into_iter().find(|x| x.label() == s)
}

pub fn parse_network(s: &str) -> Option<VmNetwork> {
    match s {
        "public" => Some(VmNetwork::Public),
        "none" => Some(VmNetwork::None),
        _ => None,
    }
}

pub fn network_label(n: VmNetwork) -> &'static str {
    match n {
        VmNetwork::Public => "public",
        VmNetwork::None => "none",
    }
}

// ── Rows ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct Account {
    pub id: String,
    pub issuer: String,
    pub ext_id: String,
    pub held: bool,
    /// Its runs' source and log go as soon as a follower read the log to
    /// its end, and at most [`crate::service::ZERO_RETENTION_MAX`] after
    /// the run's end.
    pub zero_retention: bool,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub id: String,
    pub account_id: String,
    pub scopes: Vec<String>,
    pub expires_at: Option<i64>,
    pub cap_microusd: Option<u64>,
    pub max_size: VmSize,
    pub revoked: bool,
    /// Its account is held.
    pub held: bool,
}

impl Token {
    pub fn may(&self, scope: &str) -> bool {
        self.scopes.iter().any(|s| s == scope)
    }
}

/// What a new token may do.
pub struct Mint<'a> {
    pub account_id: &'a str,
    pub scopes: &'a [String],
    pub expires_at: Option<i64>,
    pub cap_microusd: Option<u64>,
    pub max_size: VmSize,
}

/// An admitted run.
pub struct NewRun<'a> {
    pub id: &'a str,
    pub token: &'a Token,
    pub awaiting_source: bool,
    pub size: VmSize,
    pub network: VmNetwork,
    pub label: &'a str,
    pub argv: &'a [String],
    pub timeout_secs: u64,
    pub price: u64,
}

/// Why a run wasn't taken.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    Cap,
    QueueFull,
    /// The token was revoked or expired since the request began.
    TokenBad,
    /// The account was held since the request began.
    Held,
    Db(String),
}

/// A token as it is now, its account's hold too: a request's token was read
/// before its body, which may take a while.
fn recheck(c: &Connection, token_id: &str, now: i64) -> Result<(), Refused> {
    let row: Option<(bool, Option<i64>, bool)> = c
        .query_row("SELECT t.revoked, t.expires_at, a.held FROM tokens t JOIN accounts a ON a.id = t.account_id WHERE t.id = ?1", params![token_id], |x| Ok((x.get(0)?, x.get(1)?, x.get(2)?)))
        .optional()?;
    match row {
        None | Some((true, _, _)) => Err(Refused::TokenBad),
        Some((_, Some(e), _)) if now >= e => Err(Refused::TokenBad),
        Some((_, _, true)) => Err(Refused::Held),
        Some(_) => Ok(()),
    }
}

impl From<rusqlite::Error> for Refused {
    fn from(e: rusqlite::Error) -> Self {
        Refused::Db(sql(e))
    }
}

#[derive(Debug, Clone)]
pub struct Run {
    pub id: String,
    pub account_id: String,
    pub state: String,
    pub outcome: Option<String>,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub reason: Option<String>,
    pub message: Option<String>,
    pub size: VmSize,
    pub network: VmNetwork,
    pub label: String,
    pub argv: Vec<String>,
    pub timeout_secs: u64,
    pub created_at: i64,
    pub ready_at: Option<i64>,
    pub ended_at: Option<i64>,
    pub billed_secs: u64,
    pub cost_microusd: u64,
    pub ran_ms: u64,
    pub vm: Option<Vm>,
    pub files_gone: bool,
}

/// A run's VM as root knows it: what a stop or a release must name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vm {
    pub key: String,
    pub account: String,
    pub ws_key: String,
}

impl Run {
    /// The API's Run.
    pub fn json(&self, queue_position: Option<usize>) -> Value {
        json!({
            "id": self.id, "state": self.state, "outcome": self.outcome, "exit_code": self.exit_code, "signal": self.signal,
            "reason": self.reason, "message": self.message, "size": self.size.label(), "network": network_label(self.network),
            "label": self.label, "argv": self.argv, "created_at": self.created_at, "ready_at": self.ready_at, "ended_at": self.ended_at,
            "billed_secs": self.billed_secs, "cost_microusd": self.cost_microusd, "queue_position": queue_position,
        })
    }
}

/// How a run ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct End {
    /// `exit`, `timeout`, `oom`, `cancelled` or `failed` (it didn't come to
    /// its command's end; `reason` says why).
    pub outcome: &'static str,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub reason: Option<String>,
    pub message: Option<String>,
    /// Since the guest's Ready, by a monotonic clock. Counts only if the
    /// ledger has the run's start.
    pub ran_ms: u64,
    /// Wall clock.
    pub at: i64,
    /// The end is ours or root's, never the guest's: the service failed,
    /// restarted or was closed with `--now`. Not billed. Anything else that
    /// ends a run after its Ready is billed, whatever the guest did.
    pub ours: bool,
}

/// One size's part of a month.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Usage {
    pub runs: u64,
    /// Seconds billed by size, in [`VmSize::ALL`]'s order.
    pub secs: [u64; 4],
    pub cost_microusd: u64,
}

fn sql(e: rusqlite::Error) -> String {
    format!("the database: {e}")
}

fn bad_cell(what: &str) -> rusqlite::Error {
    rusqlite::Error::InvalidColumnName(what.to_string())
}

const RUN_COLS: &str = "id, account_id, state, outcome, exit_code, signal, reason, message, size, network, label, argv, timeout_secs, created_at, ready_at, ended_at, billed_secs, cost_microusd, ran_ms, vm_key, vm_account, vm_ws_key, files_gone";

fn run_row(r: &Row) -> rusqlite::Result<Run> {
    let key: Option<String> = r.get(19)?;
    Ok(Run {
        id: r.get(0)?,
        account_id: r.get(1)?,
        state: r.get(2)?,
        outcome: r.get(3)?,
        exit_code: r.get(4)?,
        signal: r.get(5)?,
        reason: r.get(6)?,
        message: r.get(7)?,
        size: parse_size(&r.get::<_, String>(8)?).ok_or_else(|| bad_cell("size"))?,
        network: parse_network(&r.get::<_, String>(9)?).ok_or_else(|| bad_cell("network"))?,
        label: r.get(10)?,
        argv: serde_json::from_str(&r.get::<_, String>(11)?).map_err(|_| bad_cell("argv"))?,
        timeout_secs: r.get(12)?,
        created_at: r.get(13)?,
        ready_at: r.get(14)?,
        ended_at: r.get(15)?,
        billed_secs: r.get(16)?,
        cost_microusd: r.get(17)?,
        ran_ms: r.get(18)?,
        vm: match key {
            Some(key) => Some(Vm { key, account: r.get(20)?, ws_key: r.get(21)? }),
            None => None,
        },
        files_gone: r.get(22)?,
    })
}

const TOKEN_COLS: &str = "t.id, t.account_id, t.scopes, t.expires_at, t.cap_microusd, t.max_size, t.revoked, a.held, t.mac";
const TOKEN_FROM: &str = "tokens t JOIN accounts a ON a.id = t.account_id";

fn token_row(r: &Row) -> rusqlite::Result<Token> {
    Ok(Token {
        id: r.get(0)?,
        account_id: r.get(1)?,
        scopes: r.get::<_, String>(2)?.split(' ').map(str::to_string).collect(),
        expires_at: r.get(3)?,
        cap_microusd: r.get(4)?,
        max_size: parse_size(&r.get::<_, String>(5)?).ok_or_else(|| bad_cell("max_size"))?,
        revoked: r.get(6)?,
        held: r.get(7)?,
    })
}

// ── Tokens on the wire ────────────────────────────────────────────────

const TOKEN_ID_LEN: usize = 16;
const TOKEN_SECRET_LEN: usize = 64;

fn lower_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// `k5c_<id>_<secret>` into its two parts.
fn split_token(t: &str) -> Option<(&str, &str)> {
    let (id, secret) = t.strip_prefix("k5c_")?.split_once('_')?;
    (lower_hex(id, TOKEN_ID_LEN) && lower_hex(secret, TOKEN_SECRET_LEN)).then_some((id, secret))
}

fn token_mac(pepper: &Pepper, id: &str, secret: &str) -> Hmac<sha2::Sha256> {
    let mut m = Hmac::<sha2::Sha256>::new_from_slice(&pepper.0).expect("HMAC takes a key of any length");
    for part in ["k5c-token-v1", id, secret] {
        m.update(part.as_bytes());
        m.update(&[0]);
    }
    m
}

// ── The store ─────────────────────────────────────────────────────────

pub struct Store {
    conn: Mutex<Connection>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut c = Connection::open(path).map_err(sql)?;
        c.busy_timeout(std::time::Duration::from_secs(10)).map_err(sql)?;
        // Counts for a new database only, and before anything is written to
        // it; an old one is turned by [`Store::shrinkable`].
        c.execute_batch("PRAGMA auto_vacuum = INCREMENTAL;").map_err(sql)?;
        c.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL; PRAGMA foreign_keys = ON;").map_err(sql)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(sql)?;
        match tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).map_err(sql)? {
            0 => tx.execute_batch(&format!("{SCHEMA}{SCHEMA_2}{SCHEMA_3}")).map_err(sql)?,
            1 => tx.execute_batch(&format!("{SCHEMA_2}{SCHEMA_3}")).map_err(sql)?,
            2 => tx.execute_batch(SCHEMA_3).map_err(sql)?,
            3 => {}
            v => return Err(format!("{}: made by a newer k5c-svc (version {v})", path.display())),
        }
        tx.commit().map_err(sql)?;
        Ok(Store { conn: Mutex::new(c) })
    }

    /// Make a database from before version 3 able to give space back: it is
    /// written anew once (VACUUM), which needs its size again in free
    /// space. The service does this at its start, when nothing else uses it.
    pub fn shrinkable(&self) -> Result<(), String> {
        let c = self.c();
        let mode = |c: &Connection| c.query_row("PRAGMA auto_vacuum", [], |r| r.get::<_, i64>(0)).map_err(sql);
        if mode(&c)? == 2 {
            return Ok(());
        }
        c.execute_batch("PRAGMA auto_vacuum = INCREMENTAL; VACUUM;").map_err(sql)?;
        if mode(&c)? != 2 {
            return Err("the database: VACUUM didn't make it shrinkable".into());
        }
        Ok(())
    }

    /// Give the space of deleted rows back to the file system, a part at a
    /// time so others get their turn.
    pub fn give_back(&self) -> Result<(), String> {
        let free = |c: &Connection| c.query_row("PRAGMA freelist_count", [], |r| r.get::<_, i64>(0)).map_err(sql);
        let mut last = i64::MAX;
        loop {
            let c = self.c();
            let n = free(&c)?;
            if n <= FREE_PAGES || n >= last {
                break;
            }
            last = n;
            // Each step frees one page.
            let mut q = c.prepare(&format!("PRAGMA incremental_vacuum({})", (n - FREE_PAGES).min(2000))).map_err(sql)?;
            let mut rows = q.query([]).map_err(sql)?;
            while rows.next().map_err(sql)?.is_some() {}
        }
        if last != i64::MAX {
            // The file is cut when the WAL is written back to it.
            self.c().query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).map_err(sql)?;
        }
        Ok(())
    }

    fn c(&self) -> MutexGuard<'_, Connection> {
        // A panic rolled its transaction back.
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn one(&self, q: &str, p: impl rusqlite::Params) -> Result<bool, String> {
        self.c().execute(q, p).map(|n| n > 0).map_err(sql)
    }

    // Accounts.

    pub fn account_add(&self, issuer: &str, ext_id: &str, now: i64) -> Result<Account, String> {
        let a = Account { id: format!("acct_{}", hex(&random_bytes(8)?)), issuer: issuer.into(), ext_id: ext_id.into(), held: false, zero_retention: false };
        match self.one("INSERT INTO accounts (id, issuer, ext_id, created_at) VALUES (?1, ?2, ?3, ?4) ON CONFLICT (issuer, ext_id) DO NOTHING", params![a.id, issuer, ext_id, now])? {
            true => Ok(a),
            false => Err(format!("{issuer} {ext_id} has an account already")),
        }
    }

    /// False: no such account.
    pub fn account_hold(&self, id: &str, held: bool) -> Result<bool, String> {
        self.one("UPDATE accounts SET held = ?2 WHERE id = ?1", params![id, held])
    }

    /// False: no such account.
    pub fn account_zero_retention(&self, id: &str, on: bool) -> Result<bool, String> {
        self.one("UPDATE accounts SET zero_retention = ?2 WHERE id = ?1", params![id, on])
    }

    /// Is `id` an account with zero retention?
    pub fn zero_retention(&self, id: &str) -> Result<bool, String> {
        self.c().query_row("SELECT zero_retention FROM accounts WHERE id = ?1", params![id], |r| r.get(0)).optional().map(|z| z.unwrap_or(false)).map_err(sql)
    }

    pub fn accounts(&self) -> Result<Vec<Account>, String> {
        let c = self.c();
        let mut q = c.prepare("SELECT id, issuer, ext_id, held, zero_retention FROM accounts ORDER BY created_at, id").map_err(sql)?;
        let rows = q.query_map([], |r| Ok(Account { id: r.get(0)?, issuer: r.get(1)?, ext_id: r.get(2)?, held: r.get(3)?, zero_retention: r.get(4)? })).map_err(sql)?;
        rows.collect::<Result<_, _>>().map_err(sql)
    }

    // Tokens.

    /// The token's text: the only time anyone sees it.
    pub fn token_mint(&self, pepper: &Pepper, m: &Mint, now: i64) -> Result<String, String> {
        if m.scopes.is_empty() || !m.scopes.iter().all(|s| SCOPES.contains(&s.as_str())) {
            return Err(format!("scopes: one or more of {}", SCOPES.join(",")));
        }
        let (id, secret) = (hex(&random_bytes(TOKEN_ID_LEN / 2)?), hex(&random_bytes(TOKEN_SECRET_LEN / 2)?));
        let mac = token_mac(pepper, &id, &secret).finalize().into_bytes();
        let made = self.one(
            "INSERT INTO tokens (id, account_id, mac, scopes, created_at, expires_at, cap_microusd, max_size) SELECT ?1, id, ?3, ?4, ?5, ?6, ?7, ?8 FROM accounts WHERE id = ?2",
            params![id, m.account_id, mac.as_slice(), m.scopes.join(" "), now, m.expires_at, m.cap_microusd, m.max_size.label()],
        )?;
        made.then(|| format!("k5c_{id}_{secret}")).ok_or_else(|| format!("no account {}", m.account_id))
    }

    /// False: no such token.
    pub fn token_revoke(&self, id: &str) -> Result<bool, String> {
        self.one("UPDATE tokens SET revoked = 1 WHERE id = ?1", params![id])
    }

    pub fn tokens(&self) -> Result<Vec<Token>, String> {
        let c = self.c();
        let mut q = c.prepare(&format!("SELECT {TOKEN_COLS} FROM {TOKEN_FROM} ORDER BY t.created_at, t.id")).map_err(sql)?;
        let rows = q.query_map([], token_row).map_err(sql)?;
        rows.collect::<Result<_, _>>().map_err(sql)
    }

    /// The token `presented` names, if it is good now. `None` whatever is
    /// wrong with it, after the same work.
    pub fn auth(&self, pepper: &Pepper, presented: &str, now: i64) -> Result<Option<Token>, String> {
        let (id, secret) = split_token(presented).unwrap_or(("0000000000000000", ""));
        let found = self
            .c()
            .query_row(&format!("SELECT {TOKEN_COLS} FROM {TOKEN_FROM} WHERE t.id = ?1"), params![id], |r| Ok((token_row(r)?, r.get::<_, Vec<u8>>(8)?)))
            .optional()
            .map_err(sql)?;
        let (token, mac) = match found {
            Some((t, m)) => (Some(t), m),
            None => (None, vec![0; 32]),
        };
        // Constant time, and always done.
        let right = token_mac(pepper, id, secret).verify_slice(&mac).is_ok();
        Ok(token.filter(|t| right & !t.revoked & t.expires_at.is_none_or(|e| now < e)))
    }

    // Runs.

    /// Take a run in, if the token's cap and the account's queue have room.
    /// The cap holds for the worst case: what the token spent this month,
    /// its open runs at their full time limit, and this one at its own.
    pub fn run_create(&self, r: &NewRun, queued_max: usize, now: i64) -> Result<(), Refused> {
        let mut c = self.c();
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        recheck(&tx, &r.token.id, now)?;
        let max_cost = cost(r.price, billed_secs(r.timeout_secs * 1000));
        if let Some(cap) = r.token.cap_microusd {
            let spent: u64 = tx.query_row("SELECT COALESCE(SUM(cost_microusd), 0) FROM ledger WHERE kind = 'end' AND token_id = ?1 AND month = ?2", params![r.token.id, month_of(now)], |x| x.get(0))?;
            let open: u64 = tx.query_row("SELECT COALESCE(SUM(max_cost), 0) FROM runs WHERE state != 'ended' AND token_id = ?1", params![r.token.id], |x| x.get(0))?;
            if spent + open + max_cost > cap {
                return Err(Refused::Cap);
            }
        }
        let waiting: usize = tx.query_row("SELECT COUNT(*) FROM runs WHERE state IN ('awaiting_source', 'queued') AND account_id = ?1", params![r.token.account_id], |x| x.get(0))?;
        if waiting >= queued_max {
            return Err(Refused::QueueFull);
        }
        tx.execute(
            "INSERT INTO runs (id, account_id, token_id, state, size, network, label, argv, timeout_secs, created_at, price, max_cost) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                r.id,
                r.token.account_id,
                r.token.id,
                if r.awaiting_source { "awaiting_source" } else { "queued" },
                r.size.label(),
                network_label(r.network),
                r.label,
                json!(r.argv).to_string(),
                r.timeout_secs,
                now,
                r.price,
                max_cost
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The token `token_id` is still good now, and its account not held.
    pub fn token_recheck(&self, token_id: &str, now: i64) -> Result<(), Refused> {
        recheck(&self.c(), token_id, now)
    }

    /// The run's token is still good now (revoked or expired: false).
    pub fn run_token_good(&self, id: &str, now: i64) -> Result<bool, String> {
        let row: Option<(bool, Option<i64>)> = self
            .c()
            .query_row("SELECT t.revoked, t.expires_at FROM runs r JOIN tokens t ON t.id = r.token_id WHERE r.id = ?1", params![id], |x| Ok((x.get(0)?, x.get(1)?)))
            .optional()
            .map_err(sql)?;
        Ok(row.is_some_and(|(revoked, expires)| !revoked && expires.is_none_or(|e| now < e)))
    }

    /// `account`'s run; another account's isn't found.
    pub fn run(&self, account: &str, id: &str) -> Result<Option<Run>, String> {
        self.c().query_row(&format!("SELECT {RUN_COLS} FROM runs WHERE id = ?1 AND account_id = ?2"), params![id, account], run_row).optional().map_err(sql)
    }

    fn runs_where(&self, rest: &str, p: impl rusqlite::Params) -> Result<Vec<Run>, String> {
        let c = self.c();
        let mut q = c.prepare(&format!("SELECT {RUN_COLS} FROM runs WHERE {rest}")).map_err(sql)?;
        let rows = q.query_map(p, run_row).map_err(sql)?;
        rows.collect::<Result<_, _>>().map_err(sql)
    }

    /// Newest first, and whether there are more after them: at most
    /// `limit`, and fewer once they hold [`LIST_BYTES`] (always at least
    /// one). `before`: a run of this account's (an unknown one gives an
    /// empty list).
    pub fn runs(&self, account: &str, limit: usize, before: Option<&str>) -> Result<(Vec<Run>, bool), String> {
        let c = self.c();
        let mut q = c
            .prepare(&format!("SELECT {RUN_COLS} FROM runs WHERE account_id = ?1 AND (?3 IS NULL OR n < (SELECT n FROM runs WHERE id = ?3 AND account_id = ?1)) ORDER BY n DESC LIMIT ?2"))
            .map_err(sql)?;
        let mut out: Vec<Run> = vec![];
        let mut held = 0;
        // One row at a time: what doesn't fit is never held.
        for r in q.query_map(params![account, limit + 1, before], run_row).map_err(sql)? {
            if out.len() == limit || held >= LIST_BYTES {
                return Ok((out, true));
            }
            let r = r.map_err(sql)?;
            held += r.label.len() + r.argv.iter().map(|a| a.len() + 3).sum::<usize>();
            out.push(r);
        }
        Ok((out, false))
    }

    /// `account`'s ended runs past its `keep` newest, oldest first, once
    /// root released their VM: at most 500.
    pub fn runs_past(&self, account: &str, keep: usize) -> Result<Vec<String>, String> {
        let c = self.c();
        let mut q = c
            .prepare(
                "SELECT id FROM runs WHERE account_id = ?1 AND state = 'ended' AND (vm_key IS NULL OR released = 1)
                 AND n <= (SELECT n FROM runs WHERE account_id = ?1 AND state = 'ended' ORDER BY n DESC LIMIT 1 OFFSET ?2) ORDER BY n LIMIT 500",
            )
            .map_err(sql)?;
        let rows = q.query_map(params![account, keep], |r| r.get(0)).map_err(sql)?;
        rows.collect::<Result<_, _>>().map_err(sql)
    }

    /// Delete the records of these ended runs; their files are gone. The
    /// ledger keeps what was billed.
    pub fn runs_delete(&self, ids: &[String]) -> Result<(), String> {
        let mut c = self.c();
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(sql)?;
        for id in ids {
            tx.execute("DELETE FROM runs WHERE id = ?1 AND state = 'ended'", params![id]).map_err(sql)?;
        }
        tx.commit().map_err(sql)
    }

    pub fn open_runs(&self) -> Result<Vec<Run>, String> {
        self.runs_where("state != 'ended'", [])
    }

    /// Ended runs that may still have a log, and their account, the first
    /// to end first.
    pub fn ended_with_files(&self) -> Result<Vec<(String, String)>, String> {
        let c = self.c();
        let mut q = c.prepare("SELECT id, account_id FROM runs WHERE files_gone = 0 AND state = 'ended' ORDER BY ended_at, n").map_err(sql)?;
        let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sql)?;
        rows.collect::<Result<_, _>>().map_err(sql)
    }

    /// Runs whose VM root hasn't released.
    pub fn unreleased(&self) -> Result<Vec<Run>, String> {
        self.runs_where("vm_key IS NOT NULL AND released = 0", [])
    }

    /// The source is here. False: the run doesn't wait for one.
    pub fn run_queued(&self, id: &str) -> Result<bool, String> {
        self.one("UPDATE runs SET state = 'queued' WHERE id = ?1 AND state = 'awaiting_source'", params![id])
    }

    /// On disk before root is asked, so a VM whose start was never answered
    /// can still be stopped and released.
    pub fn run_starting(&self, id: &str, vm: &Vm) -> Result<bool, String> {
        self.one("UPDATE runs SET state = 'starting', vm_key = ?2, vm_account = ?3, vm_ws_key = ?4 WHERE id = ?1 AND state = 'queued'", params![id, vm.key, vm.account, vm.ws_key])
    }

    /// Root refused the start for want of room (`vm_host_full`): nothing
    /// of it was made, so it is queued again with no VM. False: it wasn't
    /// starting.
    pub fn run_requeued(&self, id: &str) -> Result<bool, String> {
        self.one("UPDATE runs SET state = 'queued', vm_key = NULL, vm_account = NULL, vm_ws_key = NULL WHERE id = ?1 AND state = 'starting'", params![id])
    }

    /// The guest is ready: billing starts, fsynced when this returns.
    pub fn run_ready(&self, id: &str, now: i64) -> Result<(), String> {
        let mut c = self.c();
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(sql)?;
        let n = tx.execute("UPDATE runs SET state = 'running', ready_at = ?2 WHERE id = ?1 AND state = 'starting'", params![id, now]).map_err(sql)?;
        if n != 1 {
            return Err(format!("run {id} isn't starting"));
        }
        tx.execute(
            "INSERT INTO ledger (kind, run_id, account_id, token_id, size, price, at, month) SELECT 'start', id, account_id, token_id, size, price, ?2, ?3 FROM runs WHERE id = ?1",
            params![id, now, month_of(now)],
        )
        .map_err(sql)?;
        tx.commit().map_err(sql)
    }

    /// These runs are still running, this long after their Ready.
    pub fn heartbeat(&self, runs: &[(String, u64)]) -> Result<(), String> {
        let mut c = self.c();
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(sql)?;
        for (id, ms) in runs {
            tx.execute("UPDATE runs SET ran_ms = ?2 WHERE id = ?1 AND state = 'running'", params![id, ms]).map_err(sql)?;
        }
        tx.commit().map_err(sql)
    }

    /// End a run, and close its ledger if the guest was ever ready. Billed
    /// from the Ready up to the run's time limit (at least a minute),
    /// whatever ended it, unless the end is [`End::ours`]. Ending an ended
    /// run changes nothing.
    pub fn run_end(&self, id: &str, e: &End) -> Result<(), String> {
        let mut c = self.c();
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(sql)?;
        let row = tx
            .query_row("SELECT ready_at IS NOT NULL, timeout_secs, price FROM runs WHERE id = ?1 AND state != 'ended'", params![id], |r| Ok((r.get::<_, bool>(0)?, r.get::<_, u64>(1)?, r.get::<_, u64>(2)?)))
            .optional()
            .map_err(sql)?;
        let Some((ready, timeout_secs, price)) = row else { return Ok(()) };
        let ran_ms = if ready { e.ran_ms } else { 0 };
        let billed = if ready && !e.ours { billed_secs(ran_ms.min(timeout_secs.saturating_mul(1000))) } else { 0 };
        let cost = cost(price, billed);
        tx.execute(
            "UPDATE runs SET state = 'ended', outcome = ?2, exit_code = ?3, signal = ?4, reason = ?5, message = ?6, ran_ms = ?7, billed_secs = ?8, cost_microusd = ?9, ended_at = ?10 WHERE id = ?1",
            params![id, e.outcome, e.exit_code, e.signal, e.reason, e.message, ran_ms, billed, cost, e.at],
        )
        .map_err(sql)?;
        if ready {
            tx.execute(
                "INSERT INTO ledger (kind, run_id, account_id, token_id, size, price, at, month, ran_ms, billed_secs, cost_microusd, outcome, reason)
                 SELECT 'end', id, account_id, token_id, size, price, ?2, ?3, ?4, ?5, ?6, ?7, ?8 FROM runs WHERE id = ?1",
                params![id, e.at, month_of(e.at), ran_ms, billed, cost, e.outcome, e.reason],
            )
            .map_err(sql)?;
        }
        tx.commit().map_err(sql)
    }

    /// Root released the run's VM.
    pub fn run_released(&self, id: &str) -> Result<(), String> {
        self.one("UPDATE runs SET released = 1 WHERE id = ?1", params![id]).map(|_| ())
    }

    /// Runs that still have files and ended before `t`, or before `zero`
    /// if their account has zero retention.
    pub fn old_files(&self, t: i64, zero: i64) -> Result<Vec<String>, String> {
        let c = self.c();
        let mut q = c
            .prepare("SELECT id FROM runs WHERE files_gone = 0 AND (ended_at < ?1 OR (ended_at < ?2 AND account_id IN (SELECT id FROM accounts WHERE zero_retention = 1))) LIMIT 1000")
            .map_err(sql)?;
        let rows = q.query_map(params![t, zero], |r| r.get(0)).map_err(sql)?;
        rows.collect::<Result<_, _>>().map_err(sql)
    }

    pub fn files_gone(&self, id: &str) -> Result<(), String> {
        self.one("UPDATE runs SET files_gone = 1 WHERE id = ?1", params![id]).map(|_| ())
    }

    /// Delete the records of runs that ended before `t`, once their files
    /// are gone and root released their VM (or they never had one). A
    /// deleted run is not found, like one that never was. The ledger keeps
    /// its own copy of what was billed and is never deleted. How many went.
    pub fn runs_forget(&self, t: i64) -> Result<usize, String> {
        self.c()
            .execute(
                "DELETE FROM runs WHERE n IN (SELECT n FROM runs WHERE state = 'ended' AND ended_at < ?1 AND files_gone = 1 AND (vm_key IS NULL OR released = 1) LIMIT 1000)",
                params![t],
            )
            .map_err(sql)
    }

    /// An account's month from the ledger: runs billed, seconds by size
    /// (s, m, l, xl) and cost.
    pub fn usage(&self, account: &str, month: &str) -> Result<Usage, String> {
        let c = self.c();
        let mut q = c.prepare("SELECT size, COUNT(*), SUM(billed_secs), SUM(cost_microusd) FROM ledger WHERE kind = 'end' AND account_id = ?1 AND month = ?2 AND billed_secs > 0 GROUP BY size").map_err(sql)?;
        let rows = q.query_map(params![account, month], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?, r.get::<_, u64>(2)?, r.get::<_, u64>(3)?))).map_err(sql)?;
        let mut u = Usage::default();
        for row in rows {
            let (size, runs, secs, cost) = row.map_err(sql)?;
            u.runs += runs;
            u.cost_microusd += cost;
            u.secs[VmSize::ALL.iter().position(|s| s.label() == size).ok_or("the ledger has an unknown size")?] += secs;
        }
        Ok(u)
    }

    /// Open runs by state.
    pub fn counts(&self) -> Result<Vec<(String, u64)>, String> {
        let c = self.c();
        let mut q = c.prepare("SELECT state, COUNT(*) FROM runs WHERE state != 'ended' GROUP BY state ORDER BY state").map_err(sql)?;
        let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sql)?;
        rows.collect::<Result<_, _>>().map_err(sql)
    }

    /// For this crate's own tests (the ones in `tests/` see only what is
    /// public). Nothing in the service calls it.
    #[doc(hidden)]
    pub fn raw<T>(&self, f: impl FnOnce(&Transaction) -> rusqlite::Result<T>) -> rusqlite::Result<T> {
        let mut c = self.c();
        let tx = c.transaction()?;
        let r = f(&tx)?;
        tx.commit()?;
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_797_500_000; // 2026-12-17

    fn pepper() -> Pepper {
        Pepper(vec![7; 32])
    }

    fn store(tag: &str) -> Store {
        Store::open(&k2_node::util::temp_dir(tag).join("db")).unwrap()
    }

    fn mint(s: &Store, account: &str, cap: Option<u64>, expires_at: Option<i64>) -> String {
        let scopes: Vec<String> = SCOPES.iter().map(|s| s.to_string()).collect();
        s.token_mint(&pepper(), &Mint { account_id: account, scopes: &scopes, expires_at, cap_microusd: cap, max_size: VmSize::L }, NOW).unwrap()
    }

    fn new_run<'a>(id: &'a str, token: &'a Token, argv: &'a [String], timeout_secs: u64, price: u64) -> NewRun<'a> {
        NewRun { id, token, awaiting_source: false, size: VmSize::M, network: VmNetwork::None, label: "", argv, timeout_secs, price }
    }

    fn vm() -> Vm {
        Vm { key: "k".into(), account: "a".into(), ws_key: "w".into() }
    }

    fn end(outcome: &'static str, ran_ms: u64) -> End {
        End { outcome, ran_ms, at: NOW + 100, ..Default::default() }
    }

    fn ours(ran_ms: u64) -> End {
        End { ours: true, ..end("failed", ran_ms) }
    }

    #[test]
    fn billing_arithmetic() {
        for (ms, secs) in [(0, 60), (5_000, 60), (60_000, 60), (60_001, 61), (60_200, 61), (61_000, 61), (3_600_000, 3600)] {
            assert_eq!(billed_secs(ms), secs, "{ms} ms");
        }
        assert_eq!(cost(36_000, 3600), 36_000);
        assert_eq!(cost(36_000, 60), 600);
        assert_eq!(cost(1, 60), 1, "rounded up");
        assert_eq!(cost(0, 7200), 0);
        assert_eq!(month_of(NOW), "2026-12");
        assert_eq!(month_of(1_798_761_600), "2027-01");
    }

    #[test]
    fn only_the_right_live_token_passes() {
        let s = store("st-token");
        let a = s.account_add("k5.dev", "u1", NOW).unwrap();
        assert!(s.account_add("k5.dev", "u1", NOW).is_err(), "one account per issuer and id");
        s.account_add("other", "u1", NOW).unwrap();
        let t = mint(&s, &a.id, None, Some(NOW + 10));
        let ok = s.auth(&pepper(), &t, NOW).unwrap().unwrap();
        assert_eq!((ok.account_id.as_str(), ok.held), (a.id.as_str(), false));
        let wrong = format!("{}{}", &t[..t.len() - 1], if t.ends_with('0') { '1' } else { '0' });
        let unknown = format!("k5c_{}_{}", "0".repeat(16), &t[21..]);
        for bad in [wrong.as_str(), unknown.as_str(), "", "k5c_", "k5c__", &t[4..], &t.to_uppercase(), &format!("{t}0"), &format!(" {t}")] {
            assert!(s.auth(&pepper(), bad, NOW).unwrap().is_none(), "{bad}");
        }
        assert!(s.auth(&Pepper(vec![8; 32]), &t, NOW).unwrap().is_none(), "another pepper");
        assert!(s.auth(&pepper(), &t, NOW + 10).unwrap().is_none(), "expired");
        s.account_hold(&a.id, true).unwrap();
        assert!(s.auth(&pepper(), &t, NOW).unwrap().unwrap().held);
        assert!(s.token_revoke(&ok.id).unwrap() && !s.token_revoke("nope").unwrap());
        assert!(s.auth(&pepper(), &t, NOW).unwrap().is_none(), "revoked");
    }

    #[test]
    fn a_mint_needs_a_known_account_and_scopes() {
        let s = store("st-mint");
        let a = s.account_add("k5.dev", "u1", NOW).unwrap();
        let m = |account: &str, scopes: &[&str]| {
            let scopes: Vec<String> = scopes.iter().map(|s| s.to_string()).collect();
            s.token_mint(&pepper(), &Mint { account_id: account, scopes: &scopes, expires_at: None, cap_microusd: None, max_size: VmSize::S }, NOW)
        };
        assert!(m(&a.id, &["run"]).is_ok());
        assert!(m("acct_x", &["run"]).is_err());
        assert!(m(&a.id, &[]).is_err());
        assert!(m(&a.id, &["run", "root"]).is_err());
    }

    /// A guest that ends its run any way but `Exit` after its Ready (power
    /// off, PID 1 killed, a broken stream) pays for the time it had; only an
    /// end of ours is free.
    #[test]
    fn the_ledger_bills_from_ready_unless_the_end_is_ours() {
        let s = store("st-ledger");
        let a = s.account_add("k5.dev", "u1", NOW).unwrap();
        let t = s.auth(&pepper(), &mint(&s, &a.id, None, None), NOW).unwrap().unwrap();
        let argv = vec!["x".to_string()];
        // id, ready, how it ended, billed
        for (id, ready, e, billed) in [
            ("r1", true, end("exit", 5_000), 60),
            ("r2", true, end("exit", 60_200), 61),
            ("r3", false, end("failed", 9_000), 0),
            ("r4", true, end("failed", 90_000), 90),
            ("r5", true, end("timeout", 130_000), 120),
            ("r6", false, end("cancelled", 0), 0),
            ("r7", true, ours(90_000), 0),
            ("r8", true, end("failed", 1_000), 60),
        ] {
            s.run_create(&new_run(id, &t, &argv, 120, 36_000), 50, NOW).unwrap();
            assert!(s.run_starting(id, &vm()).unwrap());
            if ready {
                s.run_ready(id, NOW).unwrap();
            }
            s.run_end(id, &e).unwrap();
            s.run_end(id, &end("exit", 999_000)).unwrap();
            let r = s.run(&a.id, id).unwrap().unwrap();
            assert_eq!((r.state.as_str(), r.outcome.as_deref(), r.billed_secs, r.cost_microusd), ("ended", Some(e.outcome), billed, billed * 10), "{id}");
            let rows: u64 = s.raw(|x| x.query_row("SELECT COUNT(*) FROM ledger WHERE run_id = ?1", params![id], |r| r.get(0))).unwrap();
            assert_eq!(rows, if ready { 2 } else { 0 }, "{id}");
        }
        let ours: u64 = s.raw(|x| x.query_row("SELECT ran_ms FROM ledger WHERE run_id = 'r7' AND kind = 'end'", [], |r| r.get(0))).unwrap();
        assert_eq!(ours, 90_000, "what it ran is on record, unbilled");
        assert_eq!(s.usage(&a.id, "2026-12").unwrap(), Usage { runs: 5, secs: [0, 391, 0, 0], cost_microusd: 3910 });
        assert_eq!(s.usage(&a.id, "2026-11").unwrap(), Usage::default());
        for q in ["UPDATE ledger SET billed_secs = 0", "DELETE FROM ledger"] {
            assert!(s.raw(|x| x.execute(q, [])).unwrap_err().to_string().contains("append-only"), "{q}");
        }
    }

    /// 100 micro-dollars is one minute at 6000 an hour.
    #[test]
    fn the_cap_holds_in_the_worst_case() {
        let s = store("st-cap");
        let a = s.account_add("k5.dev", "u1", NOW).unwrap();
        let t = s.auth(&pepper(), &mint(&s, &a.id, Some(300), None), NOW).unwrap().unwrap();
        let argv = vec!["x".to_string()];
        let create = |id: &str, secs: u64, now: i64| s.run_create(&new_run(id, &t, &argv, secs, 6000), 50, now);
        assert_eq!(create("big", 181, NOW), Err(Refused::Cap), "its own limit is past the cap");
        create("r1", 120, NOW).unwrap();
        assert_eq!(create("r2", 120, NOW), Err(Refused::Cap), "r1 may still cost 200");
        s.run_starting("r1", &vm()).unwrap();
        s.run_ready("r1", NOW).unwrap();
        s.run_end("r1", &end("exit", 1000)).unwrap();
        create("r2", 120, NOW).unwrap();
        assert_eq!(create("r3", 1, NOW), Err(Refused::Cap));
        s.run_end("r2", &end("cancelled", 0)).unwrap();
        create("r3", 120, NOW).unwrap();
        s.run_end("r3", &end("cancelled", 0)).unwrap();
        create("next", 180, NOW + 31 * 86_400).unwrap();
    }

    /// The token a request began with, again inside the admission: revoked,
    /// expired or held since, the run isn't taken.
    #[test]
    fn a_run_is_refused_if_its_token_or_account_changed_since_the_request_began() {
        let s = store("st-recheck");
        let a = s.account_add("k5.dev", "u1", NOW).unwrap();
        let argv = vec!["x".to_string()];
        let t = s.auth(&pepper(), &mint(&s, &a.id, None, Some(NOW + 10)), NOW).unwrap().unwrap();
        s.run_create(&new_run("ok", &t, &argv, 60, 0), 50, NOW).unwrap();
        assert_eq!(s.run_create(&new_run("late", &t, &argv, 60, 0), 50, NOW + 10), Err(Refused::TokenBad), "expired");
        assert!(s.run_token_good("ok", NOW).unwrap() && !s.run_token_good("ok", NOW + 10).unwrap());
        s.account_hold(&a.id, true).unwrap();
        assert_eq!(s.run_create(&new_run("held", &t, &argv, 60, 0), 50, NOW), Err(Refused::Held));
        assert_eq!(s.token_recheck(&t.id, NOW), Err(Refused::Held));
        s.account_hold(&a.id, false).unwrap();
        assert_eq!(s.token_recheck(&t.id, NOW), Ok(()));
        s.token_revoke(&t.id).unwrap();
        assert_eq!(s.run_create(&new_run("revoked", &t, &argv, 60, 0), 50, NOW), Err(Refused::TokenBad));
        assert_eq!(s.token_recheck(&t.id, NOW), Err(Refused::TokenBad));
        assert!(!s.run_token_good("ok", NOW).unwrap());
        assert!(s.run(&a.id, "late").unwrap().is_none() && s.run(&a.id, "held").unwrap().is_none() && s.run(&a.id, "revoked").unwrap().is_none());
    }

    #[test]
    fn a_version_1_database_is_brought_to_version_3() {
        let p = k2_node::util::temp_dir("st-v1").join("db");
        let c = Connection::open(&p).unwrap();
        c.execute_batch(SCHEMA).unwrap();
        c.execute("INSERT INTO accounts (id, issuer, ext_id, created_at) VALUES ('acct_old', 'k5.dev', 'u1', 1)", []).unwrap();
        drop(c);
        let s = Store::open(&p).unwrap();
        let v: i64 = s.raw(|x| x.query_row("PRAGMA user_version", [], |r| r.get(0))).unwrap();
        assert_eq!(v, 3);
        let a = &s.accounts().unwrap()[0];
        assert_eq!((a.id.as_str(), a.zero_retention), ("acct_old", false));
        s.raw(|x| x.execute_batch("PRAGMA user_version = 4")).unwrap();
        drop(s);
        assert!(Store::open(&p).err().unwrap().contains("newer"));
        let s = store("st-v2");
        let v: i64 = s.raw(|x| x.query_row("PRAGMA user_version", [], |r| r.get(0))).unwrap();
        assert_eq!(v, 3, "a new one");
    }

    /// The space of deleted records goes back to the file system, also in a
    /// database of an older version.
    #[test]
    fn deleted_records_give_their_space_back() {
        for old in [false, true] {
            let p = k2_node::util::temp_dir("st-shrink").join("db");
            if old {
                let c = Connection::open(&p).unwrap();
                c.execute_batch(&format!("PRAGMA journal_mode = WAL; {SCHEMA}{SCHEMA_2}")).unwrap();
            }
            let s = Store::open(&p).unwrap();
            let mode = || s.raw(|x| x.query_row("PRAGMA auto_vacuum", [], |r| r.get::<_, i64>(0))).unwrap();
            assert_eq!(mode(), if old { 0 } else { 2 });
            let a = s.account_add("k5.dev", "u1", NOW).unwrap();
            s.shrinkable().unwrap();
            assert_eq!((mode(), s.accounts().unwrap()[0].id.as_str()), (2, a.id.as_str()));
            let t = s.auth(&pepper(), &mint(&s, &a.id, None, None), NOW).unwrap().unwrap();
            let argv = vec!["x".repeat(30_000)];
            for i in 0..400 {
                let id = format!("r{i}");
                s.run_create(&new_run(&id, &t, &argv, 60, 0), 500, NOW).unwrap();
                s.run_end(&id, &end("cancelled", 0)).unwrap();
            }
            s.raw(|x| x.query_row("SELECT COUNT(*) FROM runs", [], |r| r.get::<_, i64>(0))).unwrap();
            let size = || ["", "-wal"].iter().map(|x| std::fs::metadata(format!("{}{x}", p.display())).map_or(0, |m| m.len())).sum::<u64>();
            let full = size();
            assert!(full > 12_000_000, "{full}");
            while let Some(ids) = Some(s.runs_past(&a.id, 10).unwrap()).filter(|v| !v.is_empty()) {
                s.runs_delete(&ids).unwrap();
            }
            s.give_back().unwrap();
            assert!(size() < 3_000_000, "{} of {full}", size());
            assert_eq!(s.runs(&a.id, 50, None).unwrap().0.len(), 10);
        }
    }

    #[test]
    fn zero_retention_files_go_sooner() {
        let s = store("st-zero");
        let a = s.account_add("k5.dev", "u1", NOW).unwrap();
        let z = s.account_add("k5.dev", "u2", NOW).unwrap();
        assert!(s.account_zero_retention(&z.id, true).unwrap() && !s.account_zero_retention("acct_x", true).unwrap());
        assert!(s.zero_retention(&z.id).unwrap() && !s.zero_retention(&a.id).unwrap() && !s.zero_retention("acct_x").unwrap());
        let argv = vec!["x".to_string()];
        for (id, acct) in [("ra", &a), ("rz", &z)] {
            let t = s.auth(&pepper(), &mint(&s, &acct.id, None, None), NOW).unwrap().unwrap();
            s.run_create(&new_run(id, &t, &argv, 120, 0), 50, NOW).unwrap();
            s.run_end(id, &end("cancelled", 0)).unwrap();
        }
        // Ended at NOW + 100.
        assert!(s.old_files(NOW, NOW + 100).unwrap().is_empty());
        assert_eq!(s.old_files(NOW, NOW + 101).unwrap(), ["rz"]);
        let mut both = s.old_files(NOW + 101, NOW).unwrap();
        both.sort();
        assert_eq!(both, ["ra", "rz"]);
        s.account_zero_retention(&z.id, false).unwrap();
        assert!(s.old_files(NOW, NOW + 101).unwrap().is_empty(), "off again");
    }

    #[test]
    fn an_old_run_record_goes_and_the_ledger_stays() {
        let s = store("st-forget");
        let a = s.account_add("k5.dev", "u1", NOW).unwrap();
        let t = s.auth(&pepper(), &mint(&s, &a.id, None, None), NOW).unwrap().unwrap();
        let argv = vec!["x".to_string()];
        // id: files gone, VM released
        for (id, gone, released) in [("done", true, true), ("files", false, true), ("vm", true, false), ("never", true, false)] {
            s.run_create(&new_run(id, &t, &argv, 120, 36_000), 50, NOW).unwrap();
            if id != "never" {
                assert!(s.run_starting(id, &vm()).unwrap());
                s.run_ready(id, NOW).unwrap();
            }
            s.run_end(id, &end("exit", 5_000)).unwrap();
            if gone {
                s.files_gone(id).unwrap();
            }
            if released {
                s.run_released(id).unwrap();
            }
        }
        s.run_create(&new_run("open", &t, &argv, 120, 36_000), 50, NOW).unwrap();
        let usage = s.usage(&a.id, "2026-12").unwrap();
        let ledger = || s.raw(|x| x.query_row("SELECT COUNT(*) FROM ledger", [], |r| r.get::<_, u64>(0))).unwrap();
        assert_eq!((usage.runs, ledger()), (3, 6));
        // Ended at NOW + 100.
        assert_eq!(s.runs_forget(NOW + 100).unwrap(), 0, "not before its time");
        assert_eq!(s.runs_forget(NOW + 101).unwrap(), 2);
        let left: Vec<String> = s.runs(&a.id, 50, None).unwrap().0.into_iter().map(|r| r.id).collect();
        assert_eq!(left, ["open", "vm", "files"], "files still there, a VM root holds, an open run");
        assert!(s.run(&a.id, "done").unwrap().is_none() && s.run(&a.id, "never").unwrap().is_none());
        assert_eq!((s.usage(&a.id, "2026-12").unwrap(), ledger()), (usage, 6), "the bill doesn't need the run");
        // Ending a forgotten run again changes nothing.
        s.run_end("done", &end("exit", 9_000)).unwrap();
        assert_eq!(ledger(), 6);
    }

    #[test]
    fn the_queue_limit_counts_runs_that_wait_for_a_source() {
        let s = store("st-queue");
        let a = s.account_add("k5.dev", "u1", NOW).unwrap();
        let b = s.account_add("k5.dev", "u2", NOW).unwrap();
        let t = s.auth(&pepper(), &mint(&s, &a.id, None, None), NOW).unwrap().unwrap();
        let t2 = s.auth(&pepper(), &mint(&s, &b.id, None, None), NOW).unwrap().unwrap();
        let argv = vec!["x".to_string()];
        s.run_create(&NewRun { awaiting_source: true, ..new_run("r1", &t, &argv, 60, 0) }, 2, NOW).unwrap();
        s.run_create(&new_run("r2", &t, &argv, 60, 0), 2, NOW).unwrap();
        assert_eq!(s.run_create(&new_run("r3", &t, &argv, 60, 0), 2, NOW), Err(Refused::QueueFull));
        s.run_create(&new_run("r4", &t2, &argv, 60, 0), 2, NOW).unwrap();
        assert!(s.run(&a.id, "r4").unwrap().is_none(), "another account's run");
        let ids = |v: Vec<Run>| v.into_iter().map(|r| r.id).collect::<Vec<_>>();
        let list = |n: usize, before: Option<&str>| {
            let (v, more) = s.runs(&a.id, n, before).unwrap();
            (ids(v), more)
        };
        let is = |v: &[&str], more: bool| (v.iter().map(|x| x.to_string()).collect::<Vec<_>>(), more);
        assert_eq!(list(50, None), is(&["r2", "r1"], false));
        assert_eq!(list(2, None), is(&["r2", "r1"], false));
        assert_eq!(list(1, None), is(&["r2"], true));
        assert_eq!(list(50, Some("r2")), is(&["r1"], false));
        assert_eq!(list(50, Some("r4")), is(&[], false), "another account's id says nothing");
    }
}
