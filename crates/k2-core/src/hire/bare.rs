//! A hire that starts with no permissions (0.47.7): an admin agent's.
//!
//! Inside [`scope`] a new agent's row is written with the switches that are
//! on for every other new agent off, so there is no moment when it has them,
//! and a template's suggested permissions stay suggestions: nothing is
//! turned on and no card is filed. What it may do is turned on afterwards,
//! one switch at a time, by its person or by the admin agent's own rules.
//! (Asking its person something on a card isn't a permission; it stays.)

use std::cell::Cell;

thread_local! {
    static BARE: Cell<bool> = const { Cell::new(false) };
}

/// Run a hire on this thread as a bare one.
pub fn scope<T>(hire: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            BARE.with(|b| b.set(self.0));
        }
    }
    let _restore = Restore(BARE.with(|b| b.replace(true)));
    hire()
}

/// Is this thread making a bare hire?
pub fn on() -> bool {
    BARE.with(Cell::get)
}

/// What a switch that is on for every new agent is for the one this thread
/// makes: every insert of an agent's row writes it.
pub(crate) fn starts_on() -> bool {
    !on()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_lasts_as_long_as_the_hire_also_when_that_panics() {
        assert!(!on());
        assert!(scope(|| on() && scope(on) && on()));
        assert!(!on());
        assert!(std::panic::catch_unwind(|| scope(|| panic!("the hire failed"))).is_err());
        assert!(!on(), "the next hire on this thread is an ordinary one");
    }

    /// Both ways an agent's row is made. Bite: turn the switch off after the
    /// insert in place of in it, or leave one insert to the column's default.
    #[test]
    fn the_row_is_written_without_the_switch_every_other_new_agent_has() {
        let conn = rusqlite::Connection::open_in_memory().expect("db");
        crate::db::run_migrations(&conn).expect("schema");
        conn.execute_batch("CREATE TEMP TRIGGER never_on BEFORE INSERT ON projects WHEN NEW.agents_can_manage_projects <> 0 AND NEW.name = 'bare' BEGIN SELECT RAISE(ABORT, 'on for a moment'); END;").expect("trigger");
        let make = |id: &str, name: &str| crate::db::schema::Project::create(&conn, id, name, &format!("/x/{id}"), "#000", 0, 0, None, None);
        scope(|| make("b", "bare")).expect("a bare hire");
        make("o", "ordinary").expect("an ordinary one");
        let home = crate::test_env::TempHome::new();
        crate::db::init_for_tests();
        let dir = |name: &str| {
            let d = home.path().join(name);
            std::fs::create_dir_all(&d).expect("folder");
            d.to_string_lossy().into_owned()
        };
        let registered = |path: &str| {
            crate::workspace::lifecycle::register_workspace_ex(path, false, false, false).expect("registered");
            crate::db::shared().lock().query_row("SELECT agents_can_manage_projects FROM projects WHERE path = ?1", [path], |r| r.get::<_, i64>(0)).expect("row")
        };
        assert_eq!((scope(|| registered(&dir("bare-folder"))), registered(&dir("ordinary-folder"))), (0, 1));
        let on = |id: &str| conn.query_row("SELECT agents_can_manage_projects FROM projects WHERE id = ?1", [id], |r| r.get::<_, i64>(0)).expect("row");
        assert_eq!((on("b"), on("o")), (0, 1));
    }
}
