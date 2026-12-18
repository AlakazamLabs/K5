//! The roles of one database: what a workspace's agent may make in the
//! databases it owns, as typed steps. An agent sends names and choices,
//! never SQL; every statement here is built by K2 and run by the superuser
//! path K2 already has.

#[cfg(test)]
mod own_logins_real_pg;
#[cfg(test)]
mod pg_rules_real_pg;

/// Turns off everything that writes a statement's text down, for this
/// session. [`k2_root_proto::pg_dual::QUIET_SQL`] plus the settings that
/// log by sampling, print parse trees or show the running statement: a
/// password's verifier follows. Superuser only; before `BEGIN`.
pub const QUIET_ALL_SQL: &str = "SET log_min_error_statement = panic;\n\
     SET log_statement = 'none';\n\
     SET log_min_duration_statement = -1;\n\
     SET log_min_duration_sample = -1;\n\
     SET log_transaction_sample_rate = 0;\n\
     SET debug_print_parse = off;\n\
     SET debug_print_rewritten = off;\n\
     SET debug_print_plan = off;\n\
     SET track_activities = off;\n\
     DO $k2$BEGIN IF pg_catalog.current_setting('pg_stat_statements.track_utility', true) IS NOT NULL THEN \
     PERFORM pg_catalog.set_config('pg_stat_statements.track_utility', 'off', false); END IF; END$k2$;\n";
