//! Why a VM ended, from how root's unit for its VMM ended: whose fault it
//! is, and so whether the run is billed.
//!
//! User code is root in its VM, so an end counts as the host's only if
//! nothing a guest does leads to it:
//!
//! | The unit | Whose end |
//! |---|---|
//! | `success` | the guest's: it powered off, rebooted or panicked |
//! | still running | the guest's: it ended its stream and went on |
//! | `timeout` | the host's: root's own limit, which is later than every limit of this service's; or a stop that had to kill the VMM. (A run that had its whole time isn't asked about: that is its timeout) |
//! | killed by SIGKILL or SIGTERM | the host's: a VMM doesn't send itself either, and a guest can't reach a process of the host |
//! | gone, and root kept no end of it | the host's: someone else stopped it (root keeps how a VM ended before it stops it) |
//! | being stopped, its VMM still running | the host's: a guest that is slow to power off is stopped all the same |
//! | stopped, its VMM over, not gone yet | not known yet: root stops a VM that ended by itself too, and keeps its end first |
//! | `oom-kill` | **not the host's.** The guest decides how much of its memory it uses, and its disk writes and connections fill the VMM's share beside it, so it can work toward the unit's limit. The unit doesn't say if it was that limit or the whole host that ran out |
//! | an exit code, a crash | **not the host's.** A guest can make its VMM give up (an instruction KVM can't emulate) and may find a way to crash it |
//!
//! **When it is read decides too.** Root stops a VM a while after its
//! stream ended ([`VM_END_SETTLE`]), and such a stop leaves the unit gone,
//! or in `timeout` once it had to kill the VMM: ends a guest gets by
//! closing its stream and staying up. So only an answer that came sooner
//! than root's stop can be the host's ([`super::service::Tuning::end_look`]),
//! counted from when the stream was last seen open and not from when its
//! end was read: a guest can hold up the reading.

use k2_node::admin::jobs::UnitStatus;
pub use k2_node::admin::vmops::VM_END_SETTLE;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VmEnd {
    /// The guest's doing.
    Guest,
    /// Root couldn't say in time. A guest can bring this about too.
    Unknown,
    /// The kernel killed the VMM for memory.
    OutOfMemory,
    /// The VMM failed.
    Crashed,
    /// The host ended it; why, for the client.
    Host(&'static str),
}

/// `None`: it hasn't ended, or root can't say yet: ask again.
pub fn of(s: &UnitStatus) -> Option<VmEnd> {
    const STOPPED: VmEnd = VmEnd::Host("the host stopped the VM");
    if !s.loaded {
        return Some(STOPPED);
    }
    // A stop someone asked for, or root's time limit. A VMM that fails by
    // itself is over (`main_code`) before its unit says this.
    if s.active_state == "deactivating" && s.main_code == 0 {
        return Some(STOPPED);
    }
    if s.active_state == "inactive" && s.result == "success" {
        return None;
    }
    if !s.ended() {
        return None;
    }
    // How its process ended: killed by a signal (2), not a crash's (3).
    let killed_by = (s.main_code == 2).then_some(s.main_status);
    Some(match s.result.as_str() {
        "success" => VmEnd::Guest,
        "timeout" => VmEnd::Host("the VM reached the host's own time limit"),
        "oom-kill" => VmEnd::OutOfMemory,
        _ if s.oom_kills > 0 => VmEnd::OutOfMemory,
        "signal" if matches!(killed_by, Some(libc::SIGKILL | libc::SIGTERM)) => VmEnd::Host("the host killed the VM"),
        _ => VmEnd::Crashed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(state: &str, result: &str, main_code: i32, main_status: i32) -> UnitStatus {
        UnitStatus { loaded: true, active_state: state.into(), sub_state: if state == "active" { "exited" } else { "failed" }.into(), result: result.into(), main_code, main_status, ..Default::default() }
    }

    #[test]
    fn only_what_no_guest_can_cause_is_the_host_s() {
        let host = |s: &UnitStatus| matches!(of(s), Some(VmEnd::Host(_)));
        assert_eq!(of(&UnitStatus { sub_state: "running".into(), ..unit("active", "success", 0, 0) }), None);
        assert_eq!(of(&unit("active", "success", 1, 0)), Some(VmEnd::Guest));
        assert!(host(&UnitStatus::default()), "gone, no end kept");
        let stopping = |result: &str, main_code: i32| UnitStatus { sub_state: "stop-sigterm".into(), ..unit("deactivating", result, main_code, 0) };
        assert!(host(&stopping("success", 0)), "being stopped, its VMM still there");
        assert!(host(&stopping("timeout", 0)), "past its time limit, its VMM still there");
        for s in [stopping("success", 1), UnitStatus { sub_state: "dead".into(), ..unit("inactive", "success", 1, 0) }] {
            assert_eq!(of(&s), None, "the VMM went first, or because of the stop: {s:?}");
        }
        assert!(host(&unit("failed", "timeout", 1, 0)));
        for signal in [libc::SIGKILL, libc::SIGTERM] {
            assert!(host(&unit("failed", "signal", 2, signal)));
        }
        assert_eq!(of(&unit("failed", "oom-kill", 2, 9)), Some(VmEnd::OutOfMemory));
        assert_eq!(of(&UnitStatus { oom_kills: 1, ..unit("failed", "signal", 2, 9) }), Some(VmEnd::OutOfMemory), "however systemd names it");
        for (result, code, status) in [("exit-code", 1, 1), ("exit-code", 1, 148), ("signal", 2, libc::SIGSEGV), ("signal", 2, libc::SIGSYS), ("core-dump", 3, libc::SIGABRT), ("signal", 3, 9), ("resources", 0, 0), ("", 0, 0), ("something new", 0, 0)] {
            assert_eq!(of(&unit("failed", result, code, status)), Some(VmEnd::Crashed), "{result} {code} {status}");
        }
    }
}
