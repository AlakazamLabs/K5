//! The job's cgroup inside the VM (cgroup v2). It exists so that a job that
//! runs out of memory is killed there, leaving this program alive to say
//! so; so that everything the job started can be killed at once; and for
//! the guest's own stats. It isn't a wall.
//!
//! `job` holds the limit and no process of its own: the command runs in
//! `job/cmd`, and Docker, when the job uses it, in `job/docker`, so both
//! share the limit, the stats and the kill.

use std::path::{Path, PathBuf};

/// Memory kept from the job for the kernel and this program.
pub const RESERVE_BYTES: u64 = 96 << 20;

#[derive(Debug, Clone)]
pub struct JobCgroup {
    dir: PathBuf,
}

fn field(text: &str, name: &str) -> Option<u64> {
    text.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(' ')?.trim().parse().ok())
}

impl JobCgroup {
    /// Make `<root>/job` with the memory limit `total - RESERVE_BYTES`, and
    /// the groups in it.
    pub fn make(root: &Path, total_bytes: u64) -> Result<Self, String> {
        let write = |p: PathBuf, v: String| std::fs::write(&p, v).map_err(|e| format!("{}: {e}", p.display()));
        // What the kernel has, of what Docker uses; without memory the
        // limit below fails, so that one can't go missing quietly.
        let have = std::fs::read_to_string(root.join("cgroup.controllers")).unwrap_or_default();
        let on: String = have.split_whitespace().filter(|c| ["cpuset", "cpu", "io", "memory", "pids"].contains(c)).map(|c| format!("+{c} ")).collect();
        write(root.join("cgroup.subtree_control"), on.clone())?;
        let dir = root.join("job");
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        write(dir.join("memory.max"), total_bytes.saturating_sub(RESERVE_BYTES).max(RESERVE_BYTES).to_string())?;
        write(dir.join("cgroup.subtree_control"), on)?;
        for sub in ["cmd", "docker"] {
            let d = dir.join(sub);
            std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        Ok(JobCgroup { dir })
    }

    /// An existing one (tests use a plain folder).
    pub fn at(dir: PathBuf) -> Self {
        JobCgroup { dir }
    }

    /// Where a process joins: the command, or Docker's daemon.
    pub fn procs_file(&self, sub: &str) -> PathBuf {
        self.dir.join(sub).join("cgroup.procs")
    }

    fn read(&self, f: &str) -> String {
        std::fs::read_to_string(self.dir.join(f)).unwrap_or_default()
    }

    /// How many processes the kernel's OOM killer ended here.
    pub fn oom_kills(&self) -> u64 {
        field(&self.read("memory.events"), "oom_kill").unwrap_or(0)
    }

    pub fn cpu_ms(&self) -> Option<u64> {
        field(&self.read("cpu.stat"), "usage_usec").map(|us| us / 1000)
    }

    pub fn peak_bytes(&self) -> Option<u64> {
        self.read("memory.peak").trim().parse().ok()
    }

    /// The command's processes (for SIGTERM; not Docker's).
    pub fn pids(&self) -> Vec<i32> {
        self.read("cmd/cgroup.procs").lines().filter_map(|l| l.trim().parse().ok()).filter(|p| *p > 1).collect()
    }

    /// Kill everything in it (and below it) at once.
    pub fn kill_all(&self) -> std::io::Result<()> {
        std::fs::write(self.dir.join("cgroup.kill"), "1")
    }
}

/// `MemTotal` from `/proc/meminfo`'s text, in bytes.
pub fn mem_total(meminfo: &str) -> Option<u64> {
    let l = meminfo.lines().find_map(|l| l.strip_prefix("MemTotal:"))?;
    l.trim().strip_suffix("kB")?.trim().parse::<u64>().ok().map(|k| k * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_kernels_files() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("cmd")).unwrap();
        let w = |f: &str, t: &str| std::fs::write(d.path().join(f), t).unwrap();
        w("memory.events", "low 0\nhigh 0\nmax 9\noom 3\noom_kill 2\noom_group_kill 0\n");
        w("cpu.stat", "usage_usec 1234567\nuser_usec 1\n");
        w("memory.peak", "4096\n");
        w("cmd/cgroup.procs", "1\n40\n41\n");
        let c = JobCgroup::at(d.path().into());
        assert_eq!((c.oom_kills(), c.cpu_ms(), c.peak_bytes()), (2, Some(1234), Some(4096)));
        assert_eq!(c.pids(), [40, 41], "never PID 1");
        assert_eq!(JobCgroup::at(d.path().join("none")).oom_kills(), 0);
    }

    #[test]
    fn the_job_gets_all_memory_but_the_reserve() {
        assert_eq!(mem_total("MemTotal:        4028440 kB\nMemFree: 1 kB\n"), Some(4028440 * 1024));
        assert_eq!(mem_total("nothing"), None);
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("cgroup.controllers"), "cpuset cpu io memory hugetlb pids rdma\n").unwrap();
        JobCgroup::make(d.path(), 4 << 30).unwrap();
        assert_eq!(std::fs::read_to_string(d.path().join("job/cgroup.subtree_control")).unwrap(), "+cpuset +cpu +io +memory +pids ");
        let max: u64 = std::fs::read_to_string(d.path().join("job/memory.max")).unwrap().parse().unwrap();
        assert_eq!(max, (4 << 30) - RESERVE_BYTES);
        assert!(d.path().join("job/cmd").is_dir() && d.path().join("job/docker").is_dir());
    }
}
