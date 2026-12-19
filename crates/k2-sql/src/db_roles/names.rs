//! What a role of a database is called. An agent uses a short name
//! (`loader`); Postgres knows `<database>__loader`, or the exact name the
//! agent asked for. A role belongs to the whole cluster, so these rules keep
//! a name K2 needs later, for another database or an App, from being taken.

use super::StepError;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use sha2::{Digest, Sha256};

/// Postgres's longest name.
pub const MAX_NAME: usize = 63;
/// The longest short name.
pub const MAX_SHORT: usize = 20;
/// The longest database name whose own logins (`<db>_migrator`) are whole:
/// of a longer one Postgres cuts them, maybe to another role's name.
pub const MAX_DATABASE: usize = MAX_NAME - "_migrator".len();
/// What stands between the database and the short name. No new
/// database's name holds it, and no name an agent chooses.
pub const SEP: &str = "__";

const SHORT_TAKEN: &[&str] = &[
    "agent", "migrator", "inspect", "authenticator", "public", "none",
];
const EXACT_TAKEN: &[&str] = &[
    "postgres", "public", "none", "anon", "authenticated", "service_role",
];
const ENDS: &[&str] = &["_agent", "_migrator", "_authenticator"];

fn plain(s: &str, max: usize) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= max
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

/// `g1`, `g2`, …: how K2 counts an App's logins.
fn is_generation(s: &str) -> bool {
    s.strip_prefix('g')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Is `name` a short name an agent may give a role?
pub fn check_short(name: &str) -> Result<(), StepError> {
    if !plain(name, MAX_SHORT) {
        return Err(StepError::usage(
            "bad_role_name",
            format!("Use 1 to {MAX_SHORT} of a-z, 0-9 and _ for a role's name, starting with a letter. {name:?} doesn't fit."),
        ));
    }
    if name.contains(SEP) {
        return Err(StepError::usage(
            "bad_role_name",
            format!("{name} holds __, which {PRODUCT_NAME} uses inside its own names. Use one _ at a time."),
        ));
    }
    let taken = SHORT_TAKEN.contains(&name)
        || name.starts_with("ws_")
        || name.starts_with("app_")
        || name.contains("_app_")
        || ENDS.iter().any(|e| name.ends_with(e))
        || is_generation(name);
    if taken {
        return Err(StepError::usage(
            "bad_role_name",
            format!("{name} is a name {PRODUCT_NAME} uses. Choose another."),
        ));
    }
    Ok(())
}

/// Is `name` a real name an agent may ask for (`--exact-name`)?
pub fn check_exact(name: &str) -> Result<(), StepError> {
    if !plain(name, MAX_NAME) {
        return Err(StepError::usage(
            "bad_role_name",
            format!("An exact name is 1 to {MAX_NAME} of a-z, 0-9 and _, starting with a letter. {name:?} doesn't fit."),
        ));
    }
    let why = if EXACT_TAKEN.contains(&name) {
        Some(format!("{name} is a name Postgres or {PRODUCT_NAME} uses"))
    } else if let Some(p) = ["pg_", "ws_", "k2_", "k5_"].iter().find(|p| name.starts_with(**p)) {
        Some(format!("names that start with {p} are Postgres's or {PRODUCT_NAME}'s"))
    } else if let Some(e) = ENDS.iter().find(|e| name.ends_with(**e)) {
        Some(format!("names that end in {e} are {PRODUCT_NAME}'s"))
    } else if name.contains("_app_") {
        Some(format!("names with _app_ inside are {PRODUCT_NAME}'s, for the logins of Apps"))
    } else if name.contains(SEP) {
        Some(format!("names with __ inside are {PRODUCT_NAME}'s"))
    } else {
        None
    };
    match why {
        Some(w) => Err(StepError::usage("name_reserved", format!("{name} can't be used: {w}. Choose another."))),
        None => Ok(()),
    }
}

/// The Postgres name of the database's role `short`: `<db>__<short>`. Too
/// long: the database's part is cut and gets a hash (`<part>_r_<10
/// hex>__<short>`), which no App's role can look like
/// (`<part>_app_<10 hex>`). The cut part is the same for every role of one
/// database.
pub fn pg_name(db: &str, short: &str) -> String {
    let full = format!("{db}{SEP}{short}");
    if full.len() <= MAX_NAME {
        return full;
    }
    let h = Sha256::digest(db.as_bytes());
    let tag: String = h.iter().take(5).map(|b| format!("{b:02x}")).collect();
    let keep = MAX_NAME - "_r_".len() - tag.len() - SEP.len() - MAX_SHORT;
    format!("{}_r_{tag}{SEP}{short}", &db[..db.len().min(keep)])
}

/// K2 changes no role of a database whose own logins' names are cut: a
/// statement that names one could reach another's.
pub fn check_database(db: &str) -> Result<(), StepError> {
    if db.len() <= MAX_DATABASE {
        return Ok(());
    }
    Err(StepError::refused(
        "database_name_too_long",
        format!(
            "{db} has {} characters, and Postgres cuts the names of its logins at {MAX_NAME}, so one could be another role's. {PRODUCT_NAME} manages roles for names of up to {MAX_DATABASE}: \
             dump it and restore it into a database with a shorter name.",
            db.len()
        ),
    ))
}

/// The vault entry of a login unless the agent names one:
/// `LOADER_DATABASE_URL`.
pub fn vault_name(short: &str) -> String {
    format!("{}_DATABASE_URL", short.to_ascii_uppercase())
}

/// What `role add` says about the real name.
pub fn real_name_note(short: &str, pg_role: &str) -> String {
    format!(
        "In SQL its name is {pg_role}; in another database, your test one say, it has another. If a row rule of yours has to hold the name, choose it yourself: {CLI_NAME} db role add {short} --exact-name <name>."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(r: Result<(), StepError>) -> String {
        r.err().map(|e| e.code.to_string()).unwrap_or_default()
    }

    #[test]
    fn a_database_whose_logins_are_cut_is_left_alone() {
        assert_eq!(MAX_DATABASE, 54);
        assert_eq!(code(check_database(&"a".repeat(54))), "");
        for n in [55, 58, 63] {
            assert_eq!(code(check_database(&"a".repeat(n))), "database_name_too_long", "{n}");
        }
    }

    #[test]
    fn short_names() {
        for ok in ["loader", "a", "guest_2", "app", "gate", "g", "ga1", "a2345678901234567890"] {
            assert_eq!(code(check_short(ok)), "", "{ok}");
        }
        for bad in [
            "", "1a", "_a", "Loader", "a-b", "a b", "a\"b", "é", "a23456789012345678901", "a__b", "agent", "migrator", "inspect",
            "authenticator", "public", "none", "ws_x", "app_shop", "x_app_y", "my_agent", "my_migrator", "my_authenticator", "g1", "g42",
        ] {
            assert_eq!(code(check_short(bad)), "bad_role_name", "{bad}");
        }
    }

    #[test]
    fn exact_names() {
        for ok in ["app_loader", "migrator", "loader", "app_owner", "scanner2", "app_bypassrls", &"a".repeat(63)] {
            assert_eq!(code(check_exact(ok)), "", "{ok}");
        }
        for bad in [
            "postgres", "public", "none", "anon", "authenticated", "service_role", "pg_x", "ws_x", "k2_x", "k5_x", "x_agent",
            "x_migrator", "x_authenticator", "jobs_app_shop", "jobs__loader", "a__b",
        ] {
            assert_eq!(code(check_exact(bad)), "name_reserved", "{bad}");
        }
        for bad in ["", "1a", "A", "a-b", &"a".repeat(64)] {
            assert_eq!(code(check_exact(bad)), "bad_role_name", "{bad}");
        }
    }

    #[test]
    fn the_real_name_is_cut_with_a_hash_when_too_long() {
        assert_eq!(pg_name("jobs", "loader"), "jobs__loader");
        // The test database's name is 44 characters already.
        let test = "ws_0f2d7c1e_1111_4222_8333_444455556666_test";
        assert_eq!(test.len(), 44);
        assert_eq!(pg_name(test, "loader"), format!("{test}__loader"));
        let long = pg_name(test, "a2345678901234567890");
        assert!(long.len() <= MAX_NAME, "{long}");
        assert!(long.starts_with("ws_0f2d7c1e_1111_4222_8333_4_r_") && long.ends_with("__a2345678901234567890"), "{long}");
        // Another database with the same beginning gets another name.
        let other = "ws_0f2d7c1e_1111_4222_8333_444455557777_test";
        assert_ne!(pg_name(other, "a2345678901234567890"), long);
        let longest = "d".repeat(63);
        for short in ["a", "loader", "a2345678901234567890"] {
            assert!(pg_name(&longest, short).len() <= MAX_NAME);
        }
        assert_eq!(
            pg_name(&longest, "a").strip_suffix("__a"),
            pg_name(&longest, "loader").strip_suffix("__loader"),
            "one part for every role of a database"
        );
    }

    /// An App's roles on a database, as the daemon names them
    /// (`apps::db_door::app_group_role`, `app_login_role`).
    fn app_group(db: &str, app: &str) -> String {
        format!("{db}_app_{}", app.replace('-', "_"))
    }

    /// May a new database be called this ([`crate::ops::check_new_name`])?
    fn new_database_ok(name: &str) -> Result<(), String> {
        crate::ops::check_new_name(name, true).map_err(|e| e.hint().to_string())
    }

    /// Each pair that would meet in one name: an existing database may
    /// hold `__` or end in `_`, a new one and a role's name may not.
    #[test]
    fn no_role_meets_an_apps_or_a_databases_own() {
        // `foo` + `bar_app_shop` and `foo__bar` + App `shop`.
        assert_eq!(format!("foo{SEP}bar_app_shop"), app_group("foo__bar", "shop"));
        assert!(check_short("bar_app_shop").is_err() && new_database_ok("foo__bar").is_err());
        // `jobs` + `app_shop` and `jobs_` + App `shop`.
        assert_eq!(format!("jobs{SEP}app_shop"), app_group("jobs_", "shop"));
        assert!(check_short("app_shop").is_err() && new_database_ok("jobs_").is_err());
        // `d_app_shop` + `g1` and App `shop`'s first login on `d`.
        assert_eq!(format!("d_app_shop{SEP}g1"), format!("{}__g1", app_group("d", "shop")));
        assert!(check_short("g1").is_err());
        // `a` + `b_agent` and the agent login of `a__b`; the same for
        // `_migrator` and the Supabase layer's.
        for end in ["agent", "migrator", "authenticator"] {
            assert_eq!(format!("a{SEP}b_{end}"), format!("a__b_{end}"));
            assert!(check_short(&format!("b_{end}")).is_err());
        }
        // An exact name can't be any of them, now or later.
        for n in ["jobs_agent", "jobs_migrator", "jobs_authenticator", "jobs_app_shop", "jobs__inspect", "ws_1_agent"] {
            assert!(check_exact(n).is_err(), "{n}");
        }
        for ok in ["jobs", "jobs_dev", "ws_1_test", "a1"] {
            assert!(new_database_ok(ok).is_ok(), "{ok}");
        }
        for bad in ["a__b", "a_", "_", "a___b"] {
            assert!(new_database_ok(bad).is_err(), "{bad}");
        }
    }

    /// A new database's name has at most 54 bytes; its roles' names fit
    /// Postgres's 63 whole or cut, always the same way, and never meet.
    #[test]
    fn every_role_of_the_longest_database_fits() {
        let (a, b) = (format!("{}a", "d".repeat(53)), format!("{}b", "d".repeat(53)));
        assert_eq!(pg_name(&a, "inspect"), format!("{a}__inspect"), "whole: 63");
        let long = "r".repeat(MAX_SHORT);
        let names = [pg_name(&a, &long), pg_name(&b, &long), pg_name(&a, "reporting")];
        assert!(names.iter().all(|n| n.len() <= MAX_NAME), "{names:?}");
        assert!(names[0] != names[1] && names[0] == pg_name(&a, &long), "{names:?}");
        assert!(names[0].ends_with(&format!("__{long}")), "its short name is whole: {names:?}");
    }

    #[test]
    fn the_vault_entry_is_named_after_the_role() {
        assert_eq!(vault_name("loader"), "LOADER_DATABASE_URL");
    }
}
