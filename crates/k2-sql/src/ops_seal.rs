//! The seal on K2's own tables in a workspace database.

use super::{one_query, pg_quote_ident, pg_quote_literal};

/// K2's own tables in a workspace database. Guests never read or write
/// them directly; K2 doors (store caps) read them as the agent.
pub(crate) const K2_INTERNAL_TABLES: [&str; 2] = ["_k2_migrations", "_k2_store"];

/// Seal K2's own tables against guest sessions. The guest doors (query,
/// rows) SET ROLE to the same login the agent uses, and migrate keeps
/// re-granting ALL TABLES to it, so a REVOKE would not hold (and would
/// break `k2 store`). Row security does: any session with a locked guest
/// principal (`k2.skin_uid()` set) is refused; the agent and the daemon
/// (no principal) and the migrator (owner) are unaffected. Idempotent;
/// skips tables that do not exist yet. Needs the k2 helpers first.
///
/// The policy calls the guard in a sub-select, so Postgres works it out
/// once per statement instead of once per row. A policy from before that
/// (it called the guard bare) is altered in place, under a lock wait of
/// half a second (new queries on the table queue behind it). With the table
/// busy it stays as it was (as closed as before, only slower) and the next
/// boot pass or migrate tries again.
pub(crate) fn seal_k2_internal_tables_sql(db_name: &str) -> String {
    let migrator = format!("{db_name}_migrator");
    let tables = K2_INTERNAL_TABLES
        .iter()
        .map(|t| pg_quote_literal(t))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "{internal}\
         ALTER FUNCTION k2.internal_table_ok() OWNER TO {mig_ident};\n\
         DO $k2seal$\n\
         DECLARE\n\
           t text;\n\
           waited text;\n\
         BEGIN\n\
           FOREACH t IN ARRAY ARRAY[{tables}] LOOP\n\
             IF to_regclass(format('public.%I', t)) IS NULL THEN\n\
               CONTINUE;\n\
             END IF;\n\
             IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = {mig_lit}) AND NOT EXISTS (\n\
               SELECT 1 FROM pg_class c JOIN pg_roles r ON r.oid = c.relowner\n\
               WHERE c.oid = format('public.%I', t)::regclass AND r.rolname = {mig_lit}\n\
             ) THEN\n\
               EXECUTE format('ALTER TABLE public.%I OWNER TO %I', t, {mig_lit});\n\
             END IF;\n\
             IF NOT (SELECT c.relrowsecurity FROM pg_class c WHERE c.oid = format('public.%I', t)::regclass) THEN\n\
               EXECUTE format('ALTER TABLE public.%I ENABLE ROW LEVEL SECURITY', t);\n\
             END IF;\n\
             IF NOT EXISTS (\n\
               SELECT 1 FROM pg_policy p\n\
               WHERE p.polrelid = format('public.%I', t)::regclass\n\
                 AND p.polname = 'k2_internal_no_guest'\n\
             ) THEN\n\
               EXECUTE format('CREATE POLICY k2_internal_no_guest ON public.%I FOR ALL TO PUBLIC \
                 USING ((SELECT k2.internal_table_ok())) WITH CHECK ((SELECT k2.internal_table_ok()))', t);\n\
             ELSE\n\
               BEGIN\n\
                 waited := current_setting('lock_timeout');\n\
                 PERFORM set_config('lock_timeout', '500ms', true);\n\
                 IF EXISTS (\n\
                   SELECT 1 FROM pg_policy p\n\
                   WHERE p.polrelid = format('public.%I', t)::regclass\n\
                     AND p.polname = 'k2_internal_no_guest'\n\
                     AND (COALESCE(pg_get_expr(p.polqual, p.polrelid), '') NOT LIKE '%SELECT %internal_table_ok()%'\n\
                       OR COALESCE(pg_get_expr(p.polwithcheck, p.polrelid), '') NOT LIKE '%SELECT %internal_table_ok()%')\n\
                 ) THEN\n\
                   EXECUTE format('ALTER POLICY k2_internal_no_guest ON public.%I \
                     USING ((SELECT k2.internal_table_ok())) WITH CHECK ((SELECT k2.internal_table_ok()))', t);\n\
                 END IF;\n\
                 PERFORM set_config('lock_timeout', waited, true);\n\
               EXCEPTION WHEN lock_not_available THEN\n\
                 RAISE NOTICE 'public.% is busy: its policy is altered next time', t;\n\
               END;\n\
             END IF;\n\
           END LOOP;\n\
         END\n\
         $k2seal$;\n{runners}",
        runners = one_query::revoke_string_runners_sql(),
        internal = k2_root_proto::k2_db::INTERNAL_TABLE_OK_SQL,
        mig_ident = pg_quote_ident(&migrator),
        mig_lit = pg_quote_literal(&migrator),
    )
}
