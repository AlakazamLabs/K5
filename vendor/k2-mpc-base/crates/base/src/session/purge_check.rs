//! Whether a purge may start: every purge rewrites the store's file, so a store whose file
//! can't be rewritten refuses it before anything changes
//! ([`DocStore::check_rewritable`]). When docs of the store are in the way, the host is told
//! which ([`AuditEvent::PurgeBlocked`]): the caller's own doc is seldom one of them.

use super::{AuditEvent, Host, SessionError};
use crate::store::DocStore;

/// Refused as [`DocStore::check_rewritable`] refuses, with one [`AuditEvent::PurgeBlocked`] per
/// doc in the way.
pub(super) fn may_purge(store: &DocStore, host: &dyn Host) -> Result<(), SessionError> {
    let Err(e) = store.check_rewritable() else {
        return Ok(());
    };
    for b in store.rewrite_blockers().unwrap_or_default() {
        host.on_event(&AuditEvent::PurgeBlocked {
            doc: b.doc,
            key: b.key,
            what: b.what,
            newer: b.newer,
        });
    }
    Err(e.into())
}
