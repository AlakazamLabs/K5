//! A live upgrade's subscription, on the new cluster.
//!
//! It belongs to the database's owner, who has every table there: Postgres's
//! replication workers do all their work in the new copy with the rights of
//! the subscription's owner, and write each table as its own owner. It is
//! made switched off, handed to the owner, and only then switched on.

use k2_root_proto::pg_dual::{self as pd, DualNames, DualSecret};

use super::{ClusterOps, Major};

/// Hands the subscription to the database's owner, a role that is no
/// superuser. Again and again is fine.
fn hand_over_sql(n: &DualNames) -> String {
    format!(
        "DO $k2$DECLARE o name; BEGIN\n\
         SELECT r.rolname INTO o FROM pg_catalog.pg_database d JOIN pg_catalog.pg_roles r ON r.oid = d.datdba \
         WHERE d.datname = pg_catalog.current_database() AND NOT r.rolsuper;\n\
         IF o IS NULL THEN RAISE EXCEPTION 'the database has no owner of its own'; END IF;\n\
         EXECUTE pg_catalog.format('ALTER SUBSCRIPTION %I OWNER TO %I', '{}', o);\n\
         END$k2$;\n",
        n.subscription
    )
}

fn subscribe_sql(n: &DualNames, db: &str, src_port: u16, s: &DualSecret) -> String {
    format!(
        "{quiet}\
         CREATE SUBSCRIPTION \"{sub}\" CONNECTION 'host=127.0.0.1 port={src_port} dbname={db} user={role} password={pw} \
         options=''-c row_security=off''' PUBLICATION \"{publication}\" WITH (enabled = false, copy_data = true, create_slot = true, \
         slot_name = '{slot}', password_required = true, run_as_owner = false, disable_on_error = true, streaming = on, binary = false);\n\
         {hand_over}{enable}",
        quiet = pd::QUIET_SQL,
        sub = n.subscription,
        role = n.role,
        pw = s.password,
        publication = n.publication,
        slot = n.slot,
        hand_over = hand_over_sql(n),
        enable = pd::enable_subscription_sql(n),
    )
}

/// Subscribes `db` on `to` to its publication on `from`. Before anything is
/// made, the new copy is quiesced, without FORCE and without a subscription,
/// and the publication is there.
pub(super) fn subscribe(ops: &dyn ClusterOps, from: Major, to: Major, db: &str, id: &str, secret: &DualSecret) -> Result<(), String> {
    if !super::ok_name(db) {
        return Err("not a database's name".into());
    }
    let n = DualNames::of(id).ok_or("not a live move's id")?;
    secret.validate()?;
    let src_port = super::port_of(&ops.clusters()?, from).ok_or("the source cluster has no port on record")?;
    if ops.sql(to, db, &pd::target_ready_sql(db))?.trim() != "0,0,0" {
        return Err("target_not_ready: the new copy must be quiesced, without FORCE row security and without a subscription; nothing changed".into());
    }
    if ops.sql(from, db, &pd::publication_count_sql(&n))?.trim() != "1" {
        return Err("no_publication: the source has no publication of this live move; nothing changed".into());
    }
    ops.sql(to, db, &subscribe_sql(&n, db, src_port, secret)).map(|_| ()).map_err(|e| {
        let line = e.lines().find(|l| l.contains("ERROR:")).unwrap_or("Postgres refused the subscription");
        line.trim().replace(&secret.password, "***").chars().take(300).collect()
    })
}

/// For a live move that was set up before this was part of the setup.
pub(super) fn hand_over(ops: &dyn ClusterOps, to: Major, db: &str, id: &str) -> Result<(), String> {
    let n = DualNames::of(id).ok_or("not a live move's id")?;
    ops.sql(to, db, &hand_over_sql(&n)).map(|_| ())
}
