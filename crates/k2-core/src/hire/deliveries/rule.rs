//! The settle rule for `msg_deliveries` (0359): **every** move of a row's
//! state, owner and `delivered`, in one table.
//!
//! - Each row of [`RULE`] names a [`Writer`], the owner that must hold the
//!   row, the states it may come from (with a reason and a `delivered`
//!   predicate), the states it may go to, and the owner after.
//! - A writer's SQL `WHERE` is built from its rows ([`where_sql`]): the OR
//!   of the rows that allow the target state. Anything else changes 0 rows,
//!   and [`update`] answers [`WriteError::NotAllowed`] with what the row
//!   holds now. Callers handle that (log, tell, or retry as the table says).
//! - `delivered` is written as `MAX(delivered, …)` by every move: 0→1 only
//!   into `typed_in`, `typed_in_busy`, `accepted` or `sent_remote`, never
//!   1→0.
//! - A pane-owned row is moved only for its delivery's **newest** command,
//!   named by its `(session_id, seq)` ([`Ref`]).
//! - Writers that don't move state (`seen::complete`, `set_chatter_doc`,
//!   `release_postal_msg_id`, `set_landed_json`) are metadata, outside it.
//!
//! The rule needs 0359's `owner` column. While 0359 isn't applied (it can
//! fail softly at boot and is retried every minute: `db::soft_migration`)
//! [`ready`] is false and the writers refuse with [`MSG_LOG_UPGRADING`].

use std::fmt;

use rusqlite::{Connection, OptionalExtension, ToSql};

use super::State;

/// Who may move a row's state now. A row with no owner (NULL) is typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Owner {
    /// The typed path, the message hold, Postal and federation.
    Typed,
    /// The agent pane's settle function, for the delivery's newest command.
    Pane,
}

impl Owner {
    pub fn as_str(self) -> &'static str {
        match self {
            Owner::Typed => "typed",
            Owner::Pane => "pane",
        }
    }

    /// The stored value's owner (NULL is typed).
    pub fn of(stored: Option<&str>) -> Owner {
        match stored {
            Some("pane") => Owner::Pane,
            _ => Owner::Typed,
        }
    }

    fn sql(self) -> &'static str {
        match self {
            Owner::Typed => "COALESCE(owner, 'typed') = 'typed'",
            Owner::Pane => "owner = 'pane'",
        }
    }
}

/// Every writer of a row's state (the table's first column).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Writer {
    /// The INSERT ([`super::record`], the Postal seen insert).
    Record,
    /// The call's typed outcome (`hire_routes` after the cascade).
    TypedFinish,
    /// After a hand-back: the call's later outcome fills only empty fields.
    FinishFill,
    /// The message hold keeps it (`held_messages::keep`).
    Hold,
    /// What a held message waits for has changed (`held_messages::note_asks`):
    /// another reason, nothing else.
    HoldWhy,
    /// The hold's release typed it.
    ReleaseTyped,
    /// The hold gave up on its session: it moves to the address's next one.
    GiveUpMoving,
    /// The hold gave up (`give_up`).
    FinishHeld,
    /// Boot: a held row with no text kept for it.
    BootFailHeld,
    /// A `deliver` command queued for it (`pane::commands::queue_in_for`).
    PaneQueue,
    /// The Postal outbox's outcome.
    PostalSent,
    /// A received Postal message's final landing.
    PostalLanded,
    /// The pane settle function (`pane::commands::settle_in`).
    PaneSettle,
    /// A turn that ended failed after the agent took it.
    PaneTurnFailed,
    /// The typed fallback's outcome, after a raw refusal: the row goes back
    /// to the typed path.
    HandBack,
    /// A raw refusal's text that will never be typed.
    RawUntyped,
}

impl Writer {
    pub const ALL: [Writer; 16] = [
        Writer::Record,
        Writer::TypedFinish,
        Writer::FinishFill,
        Writer::Hold,
        Writer::HoldWhy,
        Writer::ReleaseTyped,
        Writer::GiveUpMoving,
        Writer::FinishHeld,
        Writer::BootFailHeld,
        Writer::PaneQueue,
        Writer::PostalSent,
        Writer::PostalLanded,
        Writer::PaneSettle,
        Writer::PaneTurnFailed,
        Writer::HandBack,
        Writer::RawUntyped,
    ];
}

/// What a row's `reason` must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReasonIs {
    Any,
    /// The raw refusal whose text is kept ([`k5_agent_link::RAW_OPEN_REASON`]).
    RawOpen,
    NotRawOpen,
}

/// What a row's `delivered` must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveredIs {
    Zero,
    One,
    Any,
}

/// Where a rule may take the state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum To {
    States(&'static [State]),
    /// The state stays what it is ([`Writer::FinishFill`]).
    Same,
}

/// One row of the table.
#[derive(Debug, Clone, Copy)]
pub struct Rule {
    pub writer: Writer,
    pub owner: Owner,
    /// `None` is a NULL state (a row from before 0355).
    pub from: &'static [Option<State>],
    pub reason: ReasonIs,
    pub delivered: DeliveredIs,
    pub to: To,
    pub owner_after: Owner,
    /// Only the delivery's newest command may make this move ([`Ref`]).
    pub newest: bool,
}

use State::*;

const fn typed(writer: Writer, from: &'static [Option<State>], delivered: DeliveredIs, to: To, owner_after: Owner) -> Rule {
    Rule { writer, owner: Owner::Typed, from, reason: ReasonIs::Any, delivered, to, owner_after, newest: false }
}

const fn pane(writer: Writer, from: &'static [Option<State>], reason: ReasonIs, delivered: DeliveredIs, to: &'static [State], owner_after: Owner) -> Rule {
    Rule { writer, owner: Owner::Pane, from, reason, delivered, to: To::States(to), owner_after, newest: true }
}

/// The table. [`Writer::Record`] is the INSERT
/// ([`RECORD_STATES`]); every other writer moves a row through [`update`].
pub const RULE: &[Rule] = &[
    // ── owner typed ──
    typed(Writer::TypedFinish, &[Some(Pending)], DeliveredIs::Zero, To::States(&[TypedIn, TypedInBusy, Failed]), Owner::Typed),
    Rule {
        writer: Writer::TypedFinish,
        owner: Owner::Pane,
        from: &[Some(FailedUnsent)],
        reason: ReasonIs::Any,
        delivered: DeliveredIs::Zero,
        to: To::States(&[TypedIn, TypedInBusy, Failed]),
        owner_after: Owner::Typed,
        newest: false,
    },
    typed(Writer::FinishFill, &[Some(TypedIn), Some(TypedInBusy), Some(Failed), Some(HeldAtPrompt)], DeliveredIs::Any, To::Same, Owner::Typed),
    typed(Writer::Hold, &[Some(Pending)], DeliveredIs::Zero, To::States(&[HeldAtPrompt]), Owner::Typed),
    typed(Writer::HoldWhy, &[Some(HeldAtPrompt)], DeliveredIs::Zero, To::States(&[HeldAtPrompt]), Owner::Typed),
    typed(Writer::ReleaseTyped, &[Some(HeldAtPrompt)], DeliveredIs::Zero, To::States(&[TypedIn, TypedInBusy]), Owner::Typed),
    typed(Writer::GiveUpMoving, &[Some(HeldAtPrompt)], DeliveredIs::Zero, To::States(&[HeldAtPrompt]), Owner::Typed),
    typed(Writer::FinishHeld, &[Some(HeldAtPrompt)], DeliveredIs::Zero, To::States(&[Failed]), Owner::Typed),
    typed(Writer::BootFailHeld, &[Some(HeldAtPrompt)], DeliveredIs::Zero, To::States(&[Failed]), Owner::Typed),
    typed(Writer::PaneQueue, &[Some(Pending), Some(HeldAtPrompt)], DeliveredIs::Zero, To::States(&[HeldInPane]), Owner::Pane),
    typed(Writer::PostalSent, &[Some(QueuedRemote)], DeliveredIs::Zero, To::States(&[SentRemote, Failed]), Owner::Typed),
    typed(Writer::PostalLanded, &[Some(Pending)], DeliveredIs::Zero, To::States(&[TypedIn, TypedInBusy, Failed, Landed]), Owner::Typed),
    // ── owner pane (the newest command only) ──
    pane(Writer::PaneSettle, &[Some(HeldInPane)], ReasonIs::Any, DeliveredIs::Zero, &[WaitingInTurn, Accepted, Refused, Failed, FailedUnsent], Owner::Pane),
    pane(Writer::PaneSettle, &[Some(WaitingInTurn)], ReasonIs::Any, DeliveredIs::Zero, &[Accepted, Refused, Failed], Owner::Pane),
    pane(Writer::PaneTurnFailed, &[Some(Accepted)], ReasonIs::Any, DeliveredIs::One, &[Failed], Owner::Pane),
    pane(Writer::PaneQueue, &[Some(FailedUnsent)], ReasonIs::Any, DeliveredIs::Zero, &[HeldInPane], Owner::Pane),
    pane(Writer::PaneQueue, &[Some(Refused)], ReasonIs::RawOpen, DeliveredIs::Zero, &[HeldInPane], Owner::Pane),
    pane(Writer::HandBack, &[Some(Refused)], ReasonIs::RawOpen, DeliveredIs::Zero, &[TypedIn, TypedInBusy, HeldAtPrompt, Failed], Owner::Typed),
    pane(Writer::RawUntyped, &[Some(Refused)], ReasonIs::RawOpen, DeliveredIs::Zero, &[Failed], Owner::Pane),
];

/// The states a new row may have ([`Writer::Record`]; never NULL): a
/// local send and a Postal receive start `pending`, a Postal or federated
/// send `queued_remote`, and federation's own answer is final.
pub const RECORD_STATES: &[State] = &[Pending, QueuedRemote, Failed, SentRemote, DeclinedRemote];

/// The states whose move sets `delivered` to 1.
pub fn delivers(s: State) -> bool {
    matches!(s, TypedIn | TypedInBusy | Accepted | SentRemote)
}

impl Rule {
    fn allows_to(&self, to: State) -> bool {
        match self.to {
            To::States(ts) => ts.contains(&to),
            To::Same => self.from.contains(&Some(to)),
        }
    }

    fn sql(&self, to: State) -> String {
        let mut parts = vec![self.owner.sql().to_owned()];
        match self.to {
            To::Same => parts.push(format!("state = '{}'", to.as_str())),
            To::States(_) => {
                let named: Vec<String> = self.from.iter().flatten().map(|s| format!("'{}'", s.as_str())).collect();
                let null = self.from.contains(&None);
                parts.push(match (named.is_empty(), null) {
                    (true, true) => "state IS NULL".to_owned(),
                    (true, false) => "0".to_owned(),
                    (false, false) => format!("state IN ({})", named.join(", ")),
                    (false, true) => format!("(state IS NULL OR state IN ({}))", named.join(", ")),
                });
            }
        }
        match self.reason {
            ReasonIs::Any => {}
            ReasonIs::RawOpen => parts.push(format!("reason = '{}'", raw_open())),
            ReasonIs::NotRawOpen => parts.push(format!("reason IS NOT '{}'", raw_open())),
        }
        match self.delivered {
            DeliveredIs::Any => {}
            DeliveredIs::Zero => parts.push("delivered = 0".to_owned()),
            DeliveredIs::One => parts.push("delivered = 1".to_owned()),
        }
        if self.newest {
            parts.push(NEWEST_SQL.to_owned());
        }
        format!("({})", parts.join(" AND "))
    }

    /// The table's answer for a row, in Rust (the walk's model): does this
    /// rule allow `facts` to move to `to`?
    pub fn matches(&self, facts: &Facts, to: State, newest: bool) -> bool {
        self.allows_to(to)
            && Owner::of(facts.owner.as_deref()) == self.owner
            && match self.to {
                To::Same => facts.state == Some(to),
                To::States(_) => self.from.contains(&facts.state),
            }
            && match self.reason {
                ReasonIs::Any => true,
                ReasonIs::RawOpen => facts.reason.as_deref() == Some(raw_open()),
                ReasonIs::NotRawOpen => facts.reason.as_deref() != Some(raw_open()),
            }
            && match self.delivered {
                DeliveredIs::Any => true,
                DeliveredIs::Zero => !facts.delivered,
                DeliveredIs::One => facts.delivered,
            }
            && (!self.newest || newest)
    }
}

fn raw_open() -> &'static str {
    k5_agent_link::RAW_OPEN_REASON
}

/// The delivery's newest command is `(?2, ?3)` (the order `settle_in` uses).
const NEWEST_SQL: &str = "EXISTS (SELECT 1 FROM (SELECT c.session_id, c.seq FROM pane_commands c \
     WHERE c.delivery_id = msg_deliveries.id ORDER BY c.queued_at DESC, c.seq DESC LIMIT 1) n \
     WHERE n.session_id = ?2 AND n.seq = ?3)";

/// The rows of `writer` that allow `to`.
pub fn rules(writer: Writer, to: State) -> impl Iterator<Item = &'static Rule> {
    RULE.iter().filter(move |r| r.writer == writer && r.allows_to(to))
}

/// Every state `writer` may move a row to.
pub fn targets(writer: Writer) -> Vec<State> {
    let mut out: Vec<State> = Vec::new();
    for r in RULE.iter().filter(|r| r.writer == writer) {
        let ts: Vec<State> = match r.to {
            To::States(ts) => ts.to_vec(),
            To::Same => r.from.iter().flatten().copied().collect(),
        };
        for t in ts {
            if !out.contains(&t) {
                out.push(t);
            }
        }
    }
    out
}

/// The `WHERE` (after `id = ?1`) for `writer` moving a row to `to`: the OR
/// of its rows that allow `to`. `None` when no row does. Uses `?2` and
/// `?3` for the newest command's `(session_id, seq)` where a row needs it.
pub fn where_sql(writer: Writer, to: State) -> Option<String> {
    let parts: Vec<String> = rules(writer, to).map(|r| r.sql(to)).collect();
    (!parts.is_empty()).then(|| format!("({})", parts.join(" OR ")))
}

/// The owner after `writer` moves a row to `to` (one per pair: a test
/// walks the table for it).
pub fn owner_after(writer: Writer, to: State) -> Option<Owner> {
    rules(writer, to).next().map(|r| r.owner_after)
}

/// The command a pane writer speaks for: it must be the delivery's newest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ref<'a> {
    pub session_id: &'a str,
    pub seq: u64,
}

/// What a row holds (the walk's input, and a refusal's answer).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Facts {
    pub state: Option<State>,
    pub owner: Option<String>,
    pub reason: Option<String>,
    pub delivered: bool,
}

/// Why a move didn't happen.
#[derive(Debug)]
pub enum WriteError {
    /// The table doesn't allow it from what the row holds now; nothing
    /// changed.
    NotAllowed { writer: Writer, to: State, current: Facts },
    /// No row has this id.
    NoRow,
    /// 0359 isn't applied yet ([`MSG_LOG_UPGRADING`]).
    NotReady,
    Db(rusqlite::Error),
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WriteError::NotAllowed { writer, to, current } => write!(
                f,
                "msg_deliveries: {writer:?} may not move a row at {} (owner {}, delivered {}) to {}",
                current.state.map(State::as_str).unwrap_or("NULL"),
                Owner::of(current.owner.as_deref()).as_str(),
                current.delivered as u8,
                to.as_str()
            ),
            WriteError::NoRow => f.write_str("msg_deliveries: no such row"),
            WriteError::NotReady => f.write_str(MSG_LOG_UPGRADING_WORDS),
            WriteError::Db(e) => write!(f, "msg_deliveries: {e}"),
        }
    }
}

impl std::error::Error for WriteError {}

impl From<rusqlite::Error> for WriteError {
    fn from(e: rusqlite::Error) -> Self {
        WriteError::Db(e)
    }
}

/// The code a send gets while 0359 isn't applied.
pub const MSG_LOG_UPGRADING: &str = "msg_log_upgrading";

/// Its words: what is wrong first, then that it is retried, then what to
/// check. One sentence set, for both CLIs and the owner's notice.
pub const MSG_LOG_UPGRADING_WORDS: &str = concat!(
    "Messages can't be sent or received right now: ",
    crate::product_name!(),
    " couldn't upgrade its message log to this version. It tries again every minute, and messages work again the moment it succeeds. Check that this computer has free disk space."
);

/// Is 0359 applied (the `owner` column exists)? Read from the schema on
/// each call: the soft migration's retry may apply it at any moment.
pub fn ready(conn: &Connection) -> bool {
    conn.query_row("SELECT COUNT(*) FROM pragma_table_info('msg_deliveries') WHERE name = 'owner'", [], |r| r.get::<_, i64>(0))
        .map(|n| n == 1)
        .unwrap_or(false)
}

/// 0359's backfill of Postal rows with no state, as its migration file has
/// it (the outbox's word for one sent, `pending` or `typed_in` for one
/// received).
fn postal_backfill() -> impl Iterator<Item = &'static str> {
    const SQL_0359: &str = include_str!("../../../drizzle_sql/0359_msg_deliveries_owner.sql");
    SQL_0359
        .split("--> statement-breakpoint")
        .map(str::trim)
        .filter(|s| s.starts_with("-- backfill") && s.contains("WHERE state IS NULL AND via = 'postal'"))
}

/// Every boot, once 0359 is applied: a Postal row with no state gets one,
/// by 0359's own backfill. 0.47.6 writes them that way, so after a
/// downgrade and back they would be refused by every writer. Idempotent.
/// Returns how many rows it filled.
pub fn fill_postal_states(conn: &Connection) -> rusqlite::Result<usize> {
    if !ready(conn) {
        return Ok(0);
    }
    let mut n = 0;
    for stmt in postal_backfill() {
        n += conn.execute(stmt, [])?;
    }
    Ok(n)
}

/// What row `id` holds now.
pub fn facts(conn: &Connection, id: &str) -> rusqlite::Result<Option<Facts>> {
    conn.query_row("SELECT state, owner, reason, delivered FROM msg_deliveries WHERE id = ?1", [id], |r| {
        Ok(Facts {
            state: r.get::<_, Option<String>>(0)?.as_deref().and_then(super::parse_state),
            owner: r.get(1)?,
            reason: r.get(2)?,
            delivered: r.get::<_, i64>(3)? != 0,
        })
    })
    .optional()
}

/// Would `writer` be allowed to move row `id` to `to` now?
pub fn check(conn: &Connection, id: &str, writer: Writer, to: State, cmd: Option<Ref<'_>>) -> Result<(), WriteError> {
    if !ready(conn) {
        return Err(WriteError::NotReady);
    }
    let Some(cond) = where_sql(writer, to) else {
        return Err(not_allowed(conn, id, writer, to)?);
    };
    let sql = format!("SELECT 1 FROM msg_deliveries WHERE id = ?1 AND {cond}");
    let found = query_bound(conn, &sql, id, cmd)?;
    if found {
        Ok(())
    } else {
        Err(not_allowed(conn, id, writer, to)?)
    }
}

fn query_bound(conn: &Connection, sql: &str, id: &str, cmd: Option<Ref<'_>>) -> rusqlite::Result<bool> {
    let mut stmt = conn.prepare(sql)?;
    let sid = cmd.map(|c| c.session_id.to_owned());
    let seq = cmd.map(|c| c.seq as i64);
    let all: [&dyn ToSql; 3] = [&id, &sid, &seq];
    let n = stmt.parameter_count();
    let mut rows = stmt.query(&all[..n])?;
    let found = rows.next()?.is_some();
    Ok(found)
}

fn not_allowed(conn: &Connection, id: &str, writer: Writer, to: State) -> Result<WriteError, WriteError> {
    match facts(conn, id)? {
        Some(current) => Ok(WriteError::NotAllowed { writer, to, current }),
        None => Err(WriteError::NoRow),
    }
}

/// **The one way** a row's state moves: `writer` takes row `id` to `to`,
/// as the table allows, setting the owner after and `delivered =
/// MAX(delivered, …)`, plus `set` (more `col = ?4…` assignments, bound
/// from `extra`). `cmd` is the command a pane writer speaks for. Runs in
/// the caller's transaction. 0 rows changed is [`WriteError::NotAllowed`]
/// (or [`WriteError::NoRow`]); the row is untouched.
pub fn update(conn: &Connection, id: &str, writer: Writer, to: State, cmd: Option<Ref<'_>>, set: &str, extra: &[&dyn ToSql]) -> Result<(), WriteError> {
    if !ready(conn) {
        return Err(WriteError::NotReady);
    }
    let (Some(cond), Some(owner)) = (where_sql(writer, to), owner_after(writer, to)) else {
        return Err(not_allowed(conn, id, writer, to)?);
    };
    let more = if set.trim().is_empty() { String::new() } else { format!(", {set}") };
    let sql = format!(
        "UPDATE msg_deliveries SET state = '{}', owner = '{}', delivered = MAX(delivered, {}){more} WHERE id = ?1 AND {cond}",
        to.as_str(),
        owner.as_str(),
        delivers(to) as u8
    );
    let mut stmt = conn.prepare(&sql)?;
    let sid = cmd.map(|c| c.session_id.to_owned());
    let seq = cmd.map(|c| c.seq as i64);
    let mut all: Vec<&dyn ToSql> = vec![&id, &sid, &seq];
    all.extend_from_slice(extra);
    let n = stmt.parameter_count();
    if n > all.len() {
        return Err(WriteError::Db(rusqlite::Error::InvalidParameterCount(all.len(), n)));
    }
    if stmt.execute(&all[..n])? == 1 {
        return Ok(());
    }
    Err(not_allowed(conn, id, writer, to)?)
}

#[cfg(test)]
#[path = "rule_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "writers_walk_tests.rs"]
mod writers_walk;
