//! How many `k2 db query` run at once. Each holds a thread and up to an
//! answer's size in memory for as long as its statement takes, and both are
//! the daemon's, which serves everybody.

use std::collections::HashMap;
use std::sync::Mutex;

use k2_daemon_ctx::CliResponse;

use crate::routes::err_json;

/// Of one workspace.
const PER_WORKSPACE: usize = 4;
/// Of the server.
const IN_ALL: usize = 12;

static RUNNING: Mutex<Option<HashMap<String, usize>>> = Mutex::new(None);

/// One run's place, free again when this is dropped.
#[derive(Debug)]
pub(super) struct Slot(String);

/// A place for a run of `project`, or the refusal.
pub(super) fn take(project: &str) -> Result<Slot, CliResponse> {
    let mut all = RUNNING.lock().unwrap_or_else(|p| p.into_inner());
    let all = all.get_or_insert_with(HashMap::new);
    let busy = |hint: String| Err(err_json("429 Too Many Requests", "busy", hint));
    if all.get(project).is_some_and(|n| *n >= PER_WORKSPACE) {
        return busy(format!("{PER_WORKSPACE} queries of this workspace are running already: run this again when one is done"));
    }
    if all.values().sum::<usize>() >= IN_ALL {
        return busy(format!("{IN_ALL} queries are running on this server already: run this again in a moment"));
    }
    *all.entry(project.to_string()).or_default() += 1;
    Ok(Slot(project.to_string()))
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut all = RUNNING.lock().unwrap_or_else(|p| p.into_inner());
        let Some(all) = all.as_mut() else { return };
        if let Some(n) = all.get_mut(&self.0) {
            *n -= 1;
            if *n == 0 {
                all.remove(&self.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_workspace_and_the_server_have_so_many_places() {
        // The places are the process's: no other test of this crate may
        // take one meanwhile.
        let _g = crate::sql_server_test_lock();
        let no = |p: &str| take(p).expect_err("refused").body;
        let mut a: Vec<Slot> = (0..PER_WORKSPACE).map(|_| take("a").expect("a place")).collect();
        assert!(no("a").contains("4 queries of this workspace"));
        let others: Vec<Slot> = (PER_WORKSPACE..IN_ALL).map(|i| take(&format!("w{i}")).expect("another workspace's")).collect();
        assert!(no("b").contains("12 queries are running on this server"));
        a.pop();
        let _again = take("b").expect("a place came free");
        assert!(no("a").contains("on this server"));
        drop((a, others));
        take("a").expect("all free");
    }
}
