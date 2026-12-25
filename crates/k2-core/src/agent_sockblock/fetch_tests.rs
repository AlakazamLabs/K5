//! Whose socket the supervisor takes for a notification's thread id: the main
//! thread's, another thread's, one that has ended, one it saw before.

use super::*;
use std::os::unix::net::UnixStream;
use std::sync::mpsc;

fn sup() -> Sup {
    Sup {
        // Nothing is received or answered here.
        listener: std::fs::File::open("/dev/null").unwrap().into(),
        mode: Mode::Enforce,
        rules: Rules::default(),
        log: Log::none(),
        arch: Arch::native().expect("x86-64 or aarch64"),
        pool: Pool::new(1),
        foreign_seen: Mutex::default(),
        blocking_inline: std::sync::atomic::AtomicUsize::new(0),
        tgids: Mutex::default(),
    }
}

fn tid() -> u32 {
    // SAFETY: gettid has no failure mode.
    unsafe { libc::syscall(libc::SYS_gettid) as u32 }
}

/// A thread that waits until it is let go: its id, and how to end it.
fn thread() -> (u32, impl FnOnce()) {
    let (say, hear) = mpsc::channel();
    let (go, wait) = mpsc::channel::<()>();
    let t = std::thread::spawn(move || {
        say.send(tid()).unwrap();
        let _ = wait.recv();
    });
    (hear.recv().unwrap(), move || {
        drop(go);
        t.join().unwrap();
    })
}

fn inode(fd: RawFd) -> u64 {
    sys::fstat(fd).unwrap().st_ino
}

#[test]
fn another_threads_socket_is_its_processs() {
    let s = sup();
    let (a, _b) = UnixStream::pair().unwrap();
    let me = std::process::id();
    let (t, end) = thread();
    assert_ne!(t, me, "another thread than the main one");
    // What makes the difference between kernels; both are answered alike.
    let said = sys::pidfd_open(t as i32).expect_err("no pidfd on a thread").raw_os_error();
    println!("kernel {}: pidfd_open on a thread: {said:?}", std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap().trim());
    assert!(matches!(said, Some(libc::EINVAL | libc::ENOENT)), "{said:?}");
    for (who, id) in [("main", me), ("another", t), ("another, seen before", t)] {
        let got = s.fetch(id, a.as_raw_fd()).unwrap_or_else(|e| panic!("{who}: {e}"));
        assert_eq!(inode(got.as_raw_fd()), inode(a.as_raw_fd()), "{who}: that very socket");
    }
    assert_eq!(s.tgids.lock().unwrap().get(&t), Some(&(me as i32)), "from /proc, once");
    end();
}

#[test]
fn a_thread_that_has_ended_gives_nothing() {
    let s = sup();
    let (a, _b) = UnixStream::pair().unwrap();
    let (t, end) = thread();
    s.fetch(t, a.as_raw_fd()).expect("while it lives");
    end();
    // The kernel lets go of its id a moment after the join.
    let t0 = Instant::now();
    while Path::new(&format!("/proc/self/task/{t}")).exists() {
        assert!(t0.elapsed() < Duration::from_secs(5), "thread {t} never went");
        std::thread::yield_now();
    }
    // It was seen before, and that says nothing now.
    let e = s.fetch(t, a.as_raw_fd()).expect_err("it has ended");
    assert!(e.raw_os_error() != Some(libc::EBADF), "refused, not answered as a bad descriptor: {e}");
}

#[test]
fn a_thread_id_that_now_belongs_to_another_process_is_looked_up_again() {
    let s = sup();
    let (a, _b) = UnixStream::pair().unwrap();
    let (t, end) = thread();
    // As if the id had been a thread of process 1 before.
    s.tgids.lock().unwrap().insert(t, 1);
    let got = s.fetch(t, a.as_raw_fd()).expect("its own process");
    assert_eq!(inode(got.as_raw_fd()), inode(a.as_raw_fd()));
    assert_eq!(s.tgids.lock().unwrap()[&t], std::process::id() as i32);
    end();
}

#[test]
fn any_other_answer_refuses() {
    let s = sup();
    let (a, _b) = UnixStream::pair().unwrap();
    // No such process (ESRCH), and an id that can't be one (EINVAL, and /proc
    // has nothing of it).
    for id in [i32::MAX as u32, 0] {
        assert!(s.fetch(id, a.as_raw_fd()).is_err(), "{id}");
    }
    assert!(s.tgids.lock().unwrap().is_empty(), "nothing is remembered");
}
