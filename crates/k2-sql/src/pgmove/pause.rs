//! How long a live upgrade's switch will pause writes, said before it starts:
//! a range from the rows Postgres estimates the database has.

use serde_json::{json, Value};

use super::{catalog, ClusterOps, Major};

/// Seconds, at least and at most.
pub type Secs = (u64, u64);

/// The estimated rows of every plain table. One Postgres hasn't looked at
/// yet is taken by its size, at 100 bytes a row.
fn rows_sql() -> String {
    format!(
        "SELECT coalesce(sum(CASE WHEN c.reltuples < 0 THEN pg_relation_size(c.oid) / 100 ELSE c.reltuples::numeric END), 0)::bigint \
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind = 'r' AND {};\n",
        catalog::USER_NS
    )
}

/// The switch itself takes 2 to 5 s; each million rows adds 0.24 to 0.48 s
/// (both copies, as measured with 5 million rows on Postgres 17). From 20 s
/// on in steps of 5.
fn secs(rows: u64) -> Secs {
    let r = u128::from(rows);
    let (lo, hi) = (2 + (r * 24 / 100_000_000) as u64, 5 + (r * 48 / 100_000_000) as u64);
    (if lo < 20 { lo } else { lo / 5 * 5 }, if hi < 20 { hi } else { hi.div_ceil(5) * 5 })
}

/// `None`: Postgres didn't answer; the upgrade goes on without a number.
pub fn of(ops: &dyn ClusterOps, from: Major, db: &str) -> Option<Secs> {
    ops.sql(from, db, &rows_sql()).ok()?.trim().parse().ok().map(secs)
}

pub fn text(s: Option<Secs>) -> String {
    match s {
        None => "writes pause for a few seconds".into(),
        Some((lo, hi)) if lo >= 120 => format!("writes pause for about {} to {} minutes", lo / 60, hi.div_ceil(60)),
        Some((lo, hi)) => format!("writes pause for about {lo} to {hi} seconds"),
    }
}

/// Over a minute: what may suit better.
pub fn hint(s: Option<Secs>) -> Option<&'static str> {
    s.filter(|(_, hi)| *hi > 60).map(|_| "a quiet time, or the upgrade by copy, may suit better")
}

/// The answer of `--live` and `--switch` with the pause in it.
pub fn with(mut answer: Value, s: Option<Secs>) -> Value {
    answer["pause"] = json!(text(s));
    answer["pauseSecs"] = json!(s);
    answer["pauseHint"] = json!(hint(s));
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pause_is_a_range_from_the_rows() {
        let said = |rows: u64| (secs(rows), text(Some(secs(rows))), hint(Some(secs(rows))).is_some());
        assert_eq!(said(0), ((2, 5), "writes pause for about 2 to 5 seconds".into(), false));
        assert_eq!(said(5_000_000), ((3, 7), "writes pause for about 3 to 7 seconds".into(), false));
        assert_eq!(said(100_000_000), ((25, 55), "writes pause for about 25 to 55 seconds".into(), false));
        assert_eq!(said(200_000_000), ((50, 105), "writes pause for about 50 to 105 seconds".into(), true));
        assert_eq!(said(1_000_000_000), ((240, 485), "writes pause for about 4 to 9 minutes".into(), true));
        assert_eq!(secs(u64::MAX).1 % 5, 0, "no overflow");
        assert_eq!((text(None).as_str(), hint(None)), ("writes pause for a few seconds", None));
        assert_eq!(
            with(json!({"switching": "d"}), Some((50, 105))),
            json!({"switching": "d", "pause": "writes pause for about 50 to 105 seconds", "pauseSecs": [50, 105], "pauseHint": "a quiet time, or the upgrade by copy, may suit better"})
        );
        assert_eq!(with(json!({}), None), json!({"pause": "writes pause for a few seconds", "pauseSecs": null, "pauseHint": null}));
    }
}
