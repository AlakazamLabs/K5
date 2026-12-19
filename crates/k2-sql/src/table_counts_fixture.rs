//! The tables the real-Postgres tests of the row counter count: the restore
//! drill's (`pitr_counts_real_pg.rs`) and the upgrade's
//! (`pgmove/upgrade_real_pg.rs`).

/// Run as the database's owner. `app.note` writes a line to the server's
/// log with its number: `noted t` when it works as the database's owner, else
/// `noted f`.
pub(crate) const TABLES: &str = "CREATE SCHEMA app;\n\
CREATE FUNCTION app.note(v int) RETURNS int IMMUTABLE LANGUAGE plpgsql AS $$ BEGIN \
RAISE LOG 'noted % %', current_user = (SELECT pg_catalog.pg_get_userbyid(datdba) FROM pg_catalog.pg_database WHERE datname = pg_catalog.current_database()), v; \
RETURN v; END $$;\n\
CREATE TABLE app.orders (note text, id int); INSERT INTO app.orders SELECT 'n', v FROM generate_series(1, 7) v;\n\
CREATE INDEX ON app.orders ((app.note(1)));\n\
CREATE TABLE app.keyed (id int PRIMARY KEY); INSERT INTO app.keyed SELECT generate_series(1, 3);\n\
CREATE INDEX ON app.keyed ((app.note(2)));\n\
CREATE TABLE app.empty (id int);\n\
CREATE TABLE app.no_columns (); INSERT INTO app.no_columns DEFAULT VALUES; INSERT INTO app.no_columns DEFAULT VALUES;\n\
CREATE TABLE app.made (g int GENERATED ALWAYS AS (1) STORED); INSERT INTO app.made DEFAULT VALUES;\n\
CREATE TABLE app.parent (id int); INSERT INTO app.parent SELECT generate_series(1, 2);\n\
CREATE TABLE app.child (more text) INHERITS (app.parent); INSERT INTO app.child SELECT generate_series(1, 3);\n\
CREATE TABLE app.top (id int); INSERT INTO app.top VALUES (1);\n\
CREATE TABLE app.left_ () INHERITS (app.top); INSERT INTO app.left_ VALUES (1);\n\
CREATE TABLE app.right_ () INHERITS (app.top); INSERT INTO app.right_ VALUES (1);\n\
CREATE TABLE app.bottom () INHERITS (app.left_, app.right_); INSERT INTO app.bottom VALUES (1);\n\
CREATE TABLE app.parts (id int) PARTITION BY RANGE (id); CREATE TABLE app.part_1 PARTITION OF app.parts DEFAULT;\n\
INSERT INTO app.parts SELECT generate_series(1, 4);\n\
CREATE TYPE app.mood AS ENUM ('good', 'bad'); CREATE DOMAIN app.word AS text CHECK (VALUE <> '');\n\
CREATE TABLE app.moods (m app.mood, w app.word); INSERT INTO app.moods VALUES ('good', 'x');\n\
CREATE TABLE app.tags (payload bytea, tag varchar(16)); INSERT INTO app.tags VALUES ('\\x00', 'a'), ('\\x01', 'b');\n\
CREATE TABLE app.hidden (id int); INSERT INTO app.hidden SELECT generate_series(1, 5);\n\
ALTER TABLE app.hidden ENABLE ROW LEVEL SECURITY; ALTER TABLE app.hidden FORCE ROW LEVEL SECURITY;\n\
CREATE TABLE app.\"semi;colon\" (id int); INSERT INTO app.\"semi;colon\" VALUES (1);\n\
CREATE TABLE app.\"We\"\"ird|name\nover two lines\" (\"a b\" int); INSERT INTO app.\"We\"\"ird|name\nover two lines\" VALUES (1);\n";

/// Every table of [`TABLES`] with its rows.
pub(crate) const ROWS: [(&str, i64); 17] = [
    ("app.orders", 7),
    ("app.keyed", 3),
    ("app.empty", 0),
    ("app.no_columns", 2),
    ("app.made", 1),
    ("app.parent", 5),
    ("app.child", 3),
    ("app.top", 4),
    ("app.left_", 2),
    ("app.right_", 2),
    ("app.bottom", 1),
    ("app.part_1", 4),
    ("app.moods", 1),
    ("app.tags", 2),
    ("app.hidden", 5),
    ("app.semi;colon", 1),
    ("app.We\"ird|name\nover two lines", 1),
];

/// The count as a `SELECT` from each table gives it, to compare with.
pub(crate) const SELECT_COUNTS: &str = "SELECT n.nspname || '.' || c.relname || '|' || \
(xpath('/row/c/text()', query_to_xml(format('SELECT count(*) AS c FROM %I.%I', n.nspname, c.relname), false, true, '')))[1]::text \
FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
WHERE c.relkind = 'r' AND n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname NOT LIKE 'pg\\_%';\n";

/// Counts as [`SELECT_COUNTS`]'s lines, sorted.
pub(crate) fn lines(rows: &[(String, i64)]) -> Vec<String> {
    sorted(&rows.iter().map(|(t, n)| format!("{t}|{n}\n")).collect::<String>())
}

pub(crate) fn sorted(text: &str) -> Vec<String> {
    let mut v: Vec<String> = text.lines().map(str::to_string).collect();
    v.sort();
    v
}

/// The notes in a server's log: (as the owner, not as the owner).
pub(crate) fn notes(log: &str) -> (usize, usize) {
    let n = |what: &str| log.lines().filter(|l| l.contains(what)).count();
    (n("noted t"), n("noted f"))
}
