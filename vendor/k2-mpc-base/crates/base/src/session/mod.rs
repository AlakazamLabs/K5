//! Sessions: a loaded doc with people and agents in it.
//!
//! The contract a host codes against is in `docs/SESSIONS.md`. In short:
//!
//! - The host implements [`Host`] (rights, clock, audit) and each file type a [`Pack`]
//!   (schema and codec; [`TextFilePack`] covers plain-text types).
//! - A [`SessionManager`] owns one [`crate::store::DocStore`] and the loaded [`Session`]s:
//!   [`SessionManager::open`] loads a stored doc or imports a file.
//! - Participants are host-stamped ([`Participant`]). Each joins through one or more
//!   connections ([`ConnId`]: two tabs, a CLI call during a `watch`), each with its own fresh
//!   client ID, so every change is attributed to the participant.
//! - Agents and people send **text edits**: [`Session::edit_with`] (read live, compute,
//!   apply atomically), [`Session::edit`] with an `if_version` guard, or
//!   [`Session::write_base`]. The kit makes every engine update itself. A change is durable
//!   in the store before the call returns.
//! - Rights are per participant and asked of the host on every call; edit again on every
//!   edit. Undo and the rate limit are per participant too.
//! - Presence: roles, carets and viewing ranges carried through every change, idle expiry,
//!   per-participant undo/redo, change subscriptions, rate limits, a memory-bounded pool.
//! - Agent presence (amendment 13): anchored, expiring claims with FIFO waiters, a
//!   host-chosen [`ClaimPolicy`] per edit, heads-up [`Notes`], and an activity ring. Memory
//!   only: never in the store, the log or the engine.
//! - The roster pushed to subscribers ([`Session::subscribe_roster`]): a snapshot, then
//!   coalesced deltas ([`RosterEvent`]).

mod awareness;
mod beneath;
mod carry;
mod config;
mod cut_queue;
mod disk;
mod error;
mod foreign;
mod handles;
mod holds;
mod host;
mod live;
mod manager;
mod open_files;
mod opened;
mod pack;
mod participant;
pub mod position;
mod presence;
mod prov;
mod purge_check;
mod ratelimit;
pub mod rebase;
mod rebuild;
mod record_check;
mod roster;
mod summary;
mod tier0;
mod undo;
mod unmerged;
mod view;

/// Helpers for packs' own tests (feature `test-support`; no host enables it): build an
/// in-memory doc from a pack's decoded content as a session's import does, without copying
/// the kit's code; and the carrier pack's byte-exact row ([`test_support::carrier_judge`]),
/// which every pack that keeps a carrier runs over its corpus (`docs/PACK_TEMPLATE.md`).
#[cfg(feature = "test-support")]
pub mod test_support {
    pub use super::carrier_judge::{carrier_judge, CarrierVerdict};
    pub use super::view::import_edits;
}

#[cfg(feature = "test-support")]
mod carrier_judge;

/// The version of the live wire this kit speaks (`client/WIRE.md`, "Wire versions"): what a
/// host puts in `welcome.wire`. 3 adds, to version 2, a change's `turn`, the roster's `focus` and
/// `range` (kinds, and fields on entries and devices), the claim events' actor and times, and the
/// `focus` and `range` client frames. All additive: a version-2 client ignores what it doesn't
/// know, and a version-3 client sends the new frames only to a host that lists their feature.
/// The keyed watch ([`KEYED_WATCH_FEATURE`]) is additive within version 3 the same way.
pub const WIRE_VERSION: u32 = 3;

pub use crate::memory::HostRelease;
pub use crate::memory::Release as MemoryRelease;
pub use crate::store::{Approval, ApprovalState, WaitingPurged};
pub use crate::store::{ChangeInfo, ChangeKind, VersionInfo, ORIGINAL_NAME};
pub use crate::turn::Turn;
pub(crate) use awareness::pair_text;
pub use awareness::{
    ActivityEntry, ActivityKind, ClaimEnd, ClaimId, ClaimInfo, ClaimPolicy, ClaimSpan, ForEdit,
    Note, NoteKind, Notes, Overwrite, OverwriteCell, ReservationEnd, ReservationInfo, Waiting,
    CLAIM_KEYS_MAX, CLAIM_NOTE_MAX, OVERWRITE_CELLS_MAX, OVERWRITE_DOC_TEXT_MAX,
    OVERWRITE_PENDING_MAX, OVERWRITE_TEXT_MAX, OVERWRITE_VALUE_MAX,
};
#[cfg(feature = "native")]
pub use config::NativeKeysFor;
pub use config::{
    CadenceError, Config, CutCadence, CutDue, CutQueueError, CutQueueSettings, KeyedLimit,
    LimitSource, BATCH_CALLS_CEILING, DEFAULT_BLAME_CHECK_EVERY, DEFAULT_BLAME_CHECK_EVERY_LARGE,
    DEFAULT_BLAME_CHECK_LARGE_AT, DEFAULT_UNDO_CHECK_EVERY, DEFAULT_UNDO_CHECK_SCALE_PLACES,
    DEFAULT_UNDO_PLAN_LOCKED_MAX, DEFAULT_UNDO_REBUILD_LOCKED_MAX, WRITERS_NOTICE_MAX,
    WRITERS_PER_PERSON_NOTICE,
};
pub use disk::{file_identity, is_write_temp, DiskCheck, DiskState, FileIdentity, FlushOutcome};
pub use error::{BaseConflict, DroppedBy, EditWithError, ElemsClaim, NodesClaim, SessionError};
pub use holds::{
    EndedPid, HoldMode, HoldPatch, HoldRow, HoldTier, HoldsCounts, HoldsEnded, HoldsEvent,
    HoldsFilter, HoldsSnapshot,
};
pub use host::{Action, AuditEvent, Host, LeaseEnd, LeaveReason, Need, PurgedScope, Rights};
#[cfg(feature = "conformance")]
pub use live::CharBlame;
pub use live::{
    keyed_state_json, watch_state_json, KeyedWatch, OutsideSaveCopy, OutsideSaveOutcome,
    WatchActor, WatchChange, WatchExtras, WatchFrame, WatchOp, WatchOptions, WatchOutsideSave,
    WatchPage, WatchPart, WatchRefusal, WatchSnapshot, KEYED_WATCH_FEATURE, WATCH_FRAME_MAX,
    WATCH_PAGE_BYTES, WATCH_PAGE_BYTES_MIN,
};
pub use live::{
    AuditReport, AuditViolation, CellBlame, ElemBlame, FacetConflict, GridConflict, GridWrite,
    GridWriteOptions, GridWriteReport, HiddenCellWrite, PlaceBlame, StructureBlame,
};
pub use live::{
    Blame, BlameLine, ChangeEvent, CursorAtVersion, CursorDrop, Demotion, DeviceKey, DiffOutput,
    EditAtBase, EditOptions, EditResult, FileBytes, FileCodec, FileCopy, HistoryOptions,
    JoinOptions, Joined, LogItem, LogQuery, NotReached, PurgeOutcome, PurgePreview, PurgeRequest,
    PurgeScope, PurgeToken, ReadResult, RightsChange, Session, SettingsChanged, SplitCopy, Status,
    SyncDrift, UndoMode, UndoOutcome, UndoRequest, ViewAt, ViewUnit, WriteOptions, WriteOutcome,
    WriteReport, WriterLease, DEMOTED, DEVICE_KEY_MAX,
};
pub use live::{
    Confirmed, EngineInfo, PendingSwitch, SwitchOptions, Switched, ENGINE_SWITCHED,
    SWITCH_RESTORE_PID,
};
pub use live::{ManyNames, Named, COUNTERS_PID, DROP_PID, DROP_SHARE_PERCENT, MANY_NAMES};
pub(crate) use live::{Shown, VerbRefused, Walked};
pub use manager::{
    AsideVersion, DocEngine, MoveAnswer, MoveOptions, MovePlan, NativeCut, NativeCutOutcome,
    NativeCutWhy, OpenOptions, PoolStats, SessionManager, TickReport,
};
pub use opened::{Opened, OpenedAt, OpenedVia};
pub use pack::{
    default_reconcile, elem_of_map_key, list_pairing, Declined, Pack, PackContent, PackError,
    PackRefusal, Pairing, Reconciled, SpliceError, TextFilePack, TextUnit, VerbState,
};
pub(crate) use participant::view_address_ok;
pub use participant::{
    CellCursor, ConnId, CursorAt, Device, ElemFocus, ElemRange, ElemSelection, Participant,
    ParticipantKind, PlayState, Point, Rect, Role, RosterEntry, Stay, TimePosition,
    DEVICE_LABEL_MAX, DOING_MAX, ELEM_SELECTION_MAX, EXTERNAL_PID, IMPORT_PID, LOST_PID,
    PRESENCE_ADDRESS_MAX, RESERVED_PID_PREFIX, UNKNOWN_PID,
};
pub use position::{At, Cursor, LineCol, LineRange};
pub use roster::{ClaimActor, RosterEvent, RosterMember, Who};
pub use tier0::{
    conflict_copy_name, AgentWrites, AnyFile, BatchCall, BlobApproval, BlobAuthor, BlobBlame,
    BlobChange, BlobChangeHow, BlobLogEntry, BlobLogKind, BlobMerge, BlobPack, BlobPlan, BlobRead,
    BlobSession, BlobStatus, BlobVerb, BlobVerbCtx, BlobVerbFn, BlobVerbKind, BlobVerbOut,
    BlobVerbRefused, BlobWriteOptions, BlobWriteResult, ConflictCopy, FoundIn, HoldReach,
    IndexInput, IndexJob, LeaseInfo, Lineage, MergeBound, NotRecorded, Promoted, Promotion,
    PurgeText, PurgeTextOutcome, RevertWhat, SaveBase, SaveFacts, SaveMerge, SavePairing,
    SaveTicket, Span, TextRead, TextSearch, VerbInput, VerbMerge, VersionSearch, BASE_REPLANS_MAX,
    EXPECT_TIME_MAX_MS, INDEX_ADDRS_MAX, KIT_DETAIL_KEYS, LINEAGE_VERSIONS_READ, MERGE_PID,
    NODE_CLAIM_ROOT, REGION_MAX_BYTES, SAVE_TICKETS_KEPT,
};
pub use undo::{ConflictKind, ConflictRegion};
pub use unmerged::UnmergedSave;
pub use view::{Neighbours, View};

#[cfg(test)]
mod author_kind_tests;
#[cfg(test)]
mod blob_ref_tests;
#[cfg(test)]
mod cut_queue_tests;
#[cfg(all(test, feature = "native"))]
mod damaged_doc_tests;
#[cfg(test)]
mod disk_crash_tests;
#[cfg(test)]
mod doing_bounds_tests;
#[cfg(test)]
mod doing_wire_tests;
#[cfg(test)]
mod engine_check_tests;
#[cfg(test)]
mod event_copy_tests;
#[cfg(test)]
mod fair_lock_tests;
#[cfg(test)]
mod file_in_use_tests;
/// The kit's grid tests' table pack: one record per line, fields split by `,`.
#[cfg(test)]
#[path = "../../tests/grid_pack/mod.rs"]
mod grid_pack;
#[cfg(test)]
mod grouped_commit_tests;
#[cfg(test)]
mod holds_behind_snapshot_tests;
#[cfg(test)]
mod holds_closed_and_moved_tests;
#[cfg(test)]
mod holds_coalesce_tests;
#[cfg(test)]
mod holds_end_one_event_tests;
#[cfg(test)]
mod holds_flush_cost_tests;
#[cfg(test)]
mod holds_held_doc_tests;
#[cfg(test)]
mod holds_index_matches_rosters_tests;
#[cfg(test)]
mod holds_join_parity_tests;
#[cfg(test)]
mod holds_mode_rules_tests;
#[cfg(test)]
mod holds_never_outlive_agent_tests;
#[cfg(test)]
mod holds_pin_counted_tests;
#[cfg(test)]
mod holds_row_no_content_tests;
#[cfg(test)]
mod holds_seq_order_tests;
#[cfg(test)]
mod holds_since_first_join_tests;
#[cfg(test)]
mod holds_soak_tests;
#[cfg(test)]
mod holds_test_kit;
#[cfg(test)]
mod holds_ts_rust_converge_tests;
#[cfg(test)]
mod holds_watcher_listed_tests;
#[cfg(test)]
mod line_work_tests;
#[cfg(test)]
mod live_cap_tests;
#[cfg(test)]
mod manager_tests;
#[cfg(test)]
mod message_path_tests;
#[cfg(test)]
mod n1_retired_tests;
#[cfg(test)]
mod native_beta_tests;
#[cfg(all(test, feature = "native"))]
mod native_writer_seq_tests;
#[cfg(all(test, feature = "native"))]
mod native_writer_tests;
#[cfg(test)]
mod one_file_tests;
#[cfg(test)]
mod one_writer_tests;
#[cfg(test)]
mod open_beneath_tests;
#[cfg(test)]
mod original_tests;
#[cfg(test)]
mod outside_text_tests;
#[cfg(test)]
mod part_of_tests;
#[cfg(test)]
mod promote_crash_tests;
#[cfg(test)]
mod promoted_record_tests;
#[cfg(test)]
mod purge_event_tests;
#[cfg(test)]
mod purge_finish_tests;
#[cfg(test)]
mod purge_keys_tests;
#[cfg(test)]
mod purge_left_tests;
#[cfg(test)]
mod purge_waiting_tests;
#[cfg(test)]
mod redo_run_cache_tests;
#[cfg(test)]
mod redo_run_tests;
#[cfg(test)]
mod release_tests;
#[cfg(test)]
mod save_author_tests;
#[cfg(test)]
mod text_index_tests;
#[cfg(test)]
mod tier0_crash_tests;
#[cfg(test)]
mod undo_atomic_tests;
#[cfg(test)]
mod undo_budget_tests;
#[cfg(test)]
mod undo_rebuild_tests;
#[cfg(test)]
mod unread_write_tests;
#[cfg(test)]
mod unstored_carrier_tests;
#[cfg(test)]
mod version_author_tests;
#[cfg(test)]
mod versions_kept_tests;
#[cfg(test)]
mod walk_pieces_tests;
#[cfg(test)]
mod walk_tests;
#[cfg(test)]
mod word_author_tests;
#[cfg(test)]
mod work_bars_tests;
#[cfg(test)]
mod writeback_diff_tests;
#[cfg(test)]
mod writeback_missing_tests;

// Compile-time check: sessions and the manager are shared across threads.
const _: fn() = || {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<Session>();
    send_sync::<BlobSession>();
    send_sync::<SessionManager>();
};
