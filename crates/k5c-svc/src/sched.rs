//! What may start now. Pure: no clock, no I/O; the service holds one behind
//! a lock.
//!
//! - **Room.** A VM holds its memory (its size's and the overhead, as root's
//!   Ready says it: [`Sched::set_root_memory`]), its vCPUs and one of
//!   root's `max_vms` seats from [`Sched::next`] until [`Sched::release`],
//!   which comes only after root released the VM. Memory is never oversold;
//!   the vCPU total already counts the oversubscription. At most
//!   [`Capacity::max_xl`] of the VMs held are XL.
//! - **Order.** Round robin between accounts, first in first out within
//!   one. The account whose turn it is waits for room and nobody passes it,
//!   so small runs can't starve a large one. An account at its own limit,
//!   held, asking for a network root doesn't offer now, or whose next run
//!   is an XL while [`Capacity::max_xl`] are held, is passed over and keeps
//!   its turn: XLs wait for each other, never the smaller sizes for them.
//! - **Put back.** A run root had no seat for ([`Sched::put_back`]) goes to
//!   the put-back line, which comes before every account's: in the order the
//!   runs were first taken, however their refusals came back.

use std::collections::{HashMap, VecDeque};

use k2_node::admin::vm::{VmMemory, VmNetwork, VmSize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capacity {
    pub mem_mib: u64,
    pub vcpus: u64,
    /// Each VM's overhead while root doesn't say its own.
    pub overhead_mib: u64,
    /// VMs at once (root's `[microvm] max_vms`).
    pub max_vms: u64,
    /// XL VMs at once.
    pub max_xl: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub size: VmSize,
    pub network: VmNetwork,
}

#[derive(Debug)]
pub struct Sched {
    cap: Capacity,
    /// Each size's memory, the guest's and the overhead, as root's Ready
    /// says it. Empty: root doesn't say.
    root_mem: Vec<(VmSize, u64)>,
    /// VMs at once per account.
    per_account: usize,
    /// Accounts with runs waiting, the next one to serve first.
    queues: VecDeque<(String, VecDeque<Item>)>,
    /// Runs put back, by when they were taken: served first.
    back: Vec<(u64, String, Item)>,
    /// Run id to account, size and when it was first taken: what holds room.
    held: HashMap<String, (String, VmSize, u64)>,
    /// How many runs were taken so far.
    taken: u64,
}

impl Sched {
    pub fn new(cap: Capacity, per_account: usize) -> Self {
        Sched { cap, root_mem: Vec::new(), per_account, queues: VecDeque::new(), back: Vec::new(), held: HashMap::new(), taken: 0 }
    }

    /// Root's word on each size's memory (its Ready's `memory`). Empty:
    /// root doesn't say it (an older k2-node), and every size counts its
    /// own RAM and [`Capacity::overhead_mib`]. Every VM held counts by the
    /// word set last. True: it changed.
    pub fn set_root_memory(&mut self, memory: &[VmMemory]) -> bool {
        let m: Vec<(VmSize, u64)> = memory.iter().map(|m| (m.size, m.guest_mib.saturating_add(m.overhead_mib))).collect();
        let changed = m != self.root_mem;
        self.root_mem = m;
        changed
    }

    /// What a VM of this size holds of memory, in MiB: what root says, or
    /// its RAM and the configured overhead.
    pub fn mem_of(&self, size: VmSize) -> u64 {
        match self.root_mem.iter().find(|(s, _)| *s == size) {
            Some(&(_, m)) => m,
            None => u64::from(size.mem_mib()).saturating_add(self.cap.overhead_mib),
        }
    }

    fn fits_beside(&self, used: (u64, u64), size: VmSize) -> bool {
        used.0.saturating_add(self.mem_of(size)) <= self.cap.mem_mib && used.1.saturating_add(size.vcpus().into()) <= self.cap.vcpus
    }

    /// Memory (MiB) and vCPUs held now.
    pub fn used(&self) -> (u64, u64) {
        self.held.values().fold((0, 0), |(m, c), (_, s, _)| (m.saturating_add(self.mem_of(*s)), c.saturating_add(s.vcpus().into())))
    }

    /// Could this size ever start here?
    pub fn ever_fits(&self, size: VmSize) -> bool {
        self.fits_beside((0, 0), size) && (size != VmSize::Xl || self.cap.max_xl > 0)
    }

    /// May a run of this size take a seat now, as far as the XL cap goes?
    fn xl_seat(&self, size: VmSize) -> bool {
        size != VmSize::Xl || (self.held.values().filter(|(_, s, _)| *s == VmSize::Xl).count() as u64) < self.cap.max_xl
    }

    pub fn push(&mut self, account: &str, item: Item) {
        match self.queues.iter_mut().find(|(a, _)| a == account) {
            Some((_, q)) => q.push_back(item),
            None => self.queues.push_back((account.to_string(), VecDeque::from([item]))),
        }
    }

    /// Take a run out of the queue. False: it wasn't in it.
    pub fn remove(&mut self, id: &str) -> bool {
        if let Some(i) = self.back.iter().position(|(_, _, x)| x.id == id) {
            self.back.remove(i);
            return true;
        }
        for (_, q) in &mut self.queues {
            if let Some(i) = q.iter().position(|x| x.id == id) {
                q.remove(i);
                self.queues.retain(|(_, q)| !q.is_empty());
                return true;
            }
        }
        false
    }

    /// Its place in line, 1 for the next to start; `None` for a run that
    /// can start now (it and every run before it fit) or isn't queued. As
    /// if every account's runs may start: a held account's, or one whose
    /// network root doesn't offer now, can wait with `None`.
    pub fn position(&self, id: &str) -> Option<usize> {
        self.waiting().place(id)
    }

    /// [`Sched::position`] of every queued run, for a list.
    pub fn positions(&self) -> HashMap<String, usize> {
        let w = self.waiting();
        w.order().into_iter().enumerate().map(|(i, id)| (id, i + 1)).collect()
    }

    /// The line once every run that can start now has started.
    fn waiting(&self) -> Sched {
        let mut w = Sched { cap: self.cap, root_mem: self.root_mem.clone(), per_account: self.per_account, queues: self.queues.clone(), back: self.back.clone(), held: self.held.clone(), taken: self.taken };
        while w.next(|_, _| true).is_some() {}
        w
    }

    /// The order runs would be taken in, every account may: the put-back
    /// line, then the accounts in turn. One pass (not a search of the queues
    /// per run).
    fn order(&self) -> Vec<String> {
        let mut out: Vec<String> = self.back.iter().map(|(_, _, x)| x.id.clone()).collect();
        let deepest = self.queues.iter().map(|(_, q)| q.len()).max().unwrap_or(0);
        for depth in 0..deepest {
            out.extend(self.queues.iter().filter_map(|(_, q)| q.get(depth)).map(|x| x.id.clone()));
        }
        out
    }

    /// 1 for the next to take in this line.
    fn place(&self, id: &str) -> Option<usize> {
        self.order().iter().position(|x| x == id).map(|i| i + 1)
    }

    pub fn is_empty(&self) -> bool {
        self.queues.is_empty() && self.back.is_empty()
    }

    /// The next run to start, its room taken. `may`: this account's run may
    /// start now (not held, network offered).
    pub fn next(&mut self, may: impl Fn(&str, &Item) -> bool) -> Option<(String, Item)> {
        let used = self.used();
        // The put-back line first: the first whose account may start waits
        // for room, and nobody passes it.
        for i in 0..self.back.len() {
            let (_, account, head) = &self.back[i];
            if self.running(account) >= self.per_account || !may(account, head) || !self.xl_seat(head.size) {
                continue;
            }
            if !self.fits_beside(used, head.size) || self.held.len() as u64 >= self.cap.max_vms {
                return None;
            }
            // Taken again, it keeps when it was first taken: refused again,
            // it goes back to the same place, not behind the others.
            let (at, account, item) = self.back.remove(i);
            self.held.insert(item.id.clone(), (account.clone(), item.size, at));
            return Some((account, item));
        }
        for i in 0..self.queues.len() {
            let (account, q) = &self.queues[i];
            let head = q.front()?;
            if self.running(account) >= self.per_account || !may(account, head) || !self.xl_seat(head.size) {
                continue;
            }
            if !self.fits_beside(used, head.size) || self.held.len() as u64 >= self.cap.max_vms {
                return None;
            }
            let (account, mut q) = self.queues.remove(i)?;
            let item = q.pop_front()?;
            if !q.is_empty() {
                self.queues.push_back((account.clone(), q));
            }
            self.reserve(&item.id, &account, item.size);
            return Some((account, item));
        }
        None
    }

    fn running(&self, account: &str) -> usize {
        self.held.values().filter(|(a, _, _)| a == account).count()
    }

    /// A taken run that didn't start (root had no seat it saw and we didn't,
    /// `vm_host_full`): into the put-back line, by when it was taken, so
    /// refusals that come back in any order restore the order the runs were
    /// taken in. Its room is free again.
    pub fn put_back(&mut self, account: &str, item: Item) {
        let at = self.held.remove(&item.id).map_or(0, |h| h.2);
        let i = self.back.partition_point(|(t, _, _)| *t <= at);
        self.back.insert(i, (at, account.to_string(), item));
    }

    /// Hold room for a VM that may still exist (after a restart).
    pub fn reserve(&mut self, id: &str, account: &str, size: VmSize) {
        self.taken += 1;
        self.held.insert(id.to_string(), (account.to_string(), size, self.taken));
    }

    /// Root released the VM.
    pub fn release(&mut self, id: &str) {
        self.held.remove(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, size: VmSize) -> Item {
        Item { id: id.into(), size, network: VmNetwork::Public }
    }

    fn sched(vms: u64, per_account: usize) -> Sched {
        Sched::new(Capacity { mem_mib: vms * (4096 + 128), vcpus: 1000, overhead_mib: 128, max_vms: 1000, max_xl: 4 }, per_account)
    }

    fn ids(s: &mut Sched) -> Vec<String> {
        std::iter::from_fn(|| s.next(|_, _| true).map(|(_, i)| i.id)).collect()
    }

    #[test]
    fn round_robin_between_accounts_and_fifo_within() {
        let mut s = sched(100, 100);
        // Full: everything waits, so each has its place in line.
        s.reserve("big", "x", VmSize::L);
        s.cap.mem_mib = s.used().0;
        for i in 1..=4 {
            s.push("a", item(&format!("a{i}"), VmSize::S));
        }
        s.push("b", item("b1", VmSize::S));
        s.push("c", item("c1", VmSize::S));
        s.push("c", item("c2", VmSize::S));
        let order = ["a1", "b1", "c1", "a2", "c2", "a3", "a4"];
        for (i, id) in order.iter().enumerate() {
            assert_eq!(s.position(id), Some(i + 1), "{id}");
        }
        assert_eq!(s.position("zz"), None);
        s.release("big");
        s.cap.mem_mib = 100 * (4096 + 128);
        assert_eq!(ids(&mut s), order);
        assert!(s.is_empty());
    }

    #[test]
    fn memory_is_never_oversold_and_frees_only_on_release() {
        let mut s = sched(2, 100);
        for i in 0..5 {
            s.push("a", item(&format!("a{i}"), VmSize::S));
        }
        assert_eq!(ids(&mut s), ["a0", "a1"]);
        assert_eq!(s.used(), (2 * (4096 + 128), 4));
        s.release("a0");
        assert_eq!(ids(&mut s), ["a2"]);
        // One MiB short of two VMs: the overhead counts.
        let mut s = Sched::new(Capacity { mem_mib: 2 * (4096 + 128) - 1, vcpus: 1000, overhead_mib: 128, max_vms: 1000, max_xl: 4 }, 9);
        s.push("a", item("x", VmSize::S));
        s.push("a", item("y", VmSize::S));
        assert_eq!(ids(&mut s), ["x"]);
        assert!(s.ever_fits(VmSize::S) && !s.ever_fits(VmSize::L));
    }

    /// Root's word on each size's memory counts, for what may start and for
    /// what is held; without it, the configured overhead does.
    #[test]
    fn root_s_memory_counts_and_the_config_only_without_it() {
        let mem = |s: u32, m: u32, l: u32| -> Vec<VmMemory> {
            [(VmSize::S, s), (VmSize::M, m), (VmSize::L, l)].into_iter().map(|(size, o)| VmMemory { size, guest_mib: size.mem_mib().into(), overhead_mib: o.into() }).collect()
        };
        // Room for three S at root's 640, for four at 128.
        let mut s = Sched::new(Capacity { mem_mib: 4 * (4096 + 128), vcpus: 1000, overhead_mib: 128, max_vms: 1000, max_xl: 4 }, 99);
        assert_eq!((s.mem_of(VmSize::S), s.mem_of(VmSize::L)), (4096 + 128, 16384 + 128));
        assert!(s.set_root_memory(&mem(640, 1152, 2176)));
        assert!(!s.set_root_memory(&mem(640, 1152, 2176)), "the same again: no change");
        assert_eq!((s.mem_of(VmSize::S), s.mem_of(VmSize::M), s.mem_of(VmSize::L)), (4736, 9344, 18560));
        assert!(!s.ever_fits(VmSize::L), "18560 MiB is past the 16896 there are");
        for i in 0..4 {
            s.push("a", item(&format!("a{i}"), VmSize::S));
        }
        assert_eq!(ids(&mut s), ["a0", "a1", "a2"], "the 4th doesn't fit at root's overhead");
        assert_eq!(s.used(), (3 * 4736, 6));
        // Root says nothing (an older root): the config's 128, for every VM held too.
        assert!(s.set_root_memory(&[]));
        assert_eq!(s.used(), (3 * (4096 + 128), 6));
        assert!(s.ever_fits(VmSize::L));
        assert_eq!(ids(&mut s), ["a3"]);
        // A size root leaves out counts the config's overhead.
        s.set_root_memory(&mem(640, 1152, 2176)[..1]);
        assert_eq!((s.mem_of(VmSize::S), s.mem_of(VmSize::M)), (4736, 8192 + 128));
        // Sums saturate; a size that can't fit never starts.
        s.set_root_memory(&[VmMemory { size: VmSize::S, guest_mib: u64::MAX, overhead_mib: u64::MAX }]);
        assert!(!s.ever_fits(VmSize::S));
        assert_eq!(s.used().0, u64::MAX);
    }

    #[test]
    fn the_vcpu_total_holds_too() {
        let mut s = Sched::new(Capacity { mem_mib: 1 << 20, vcpus: 9, overhead_mib: 128, max_vms: 1000, max_xl: 4 }, 9);
        for id in ["x", "y", "z"] {
            s.push("a", item(id, VmSize::M));
        }
        assert_eq!(ids(&mut s), ["x", "y"]);
    }

    #[test]
    fn never_more_vms_than_root_s_max_vms() {
        let mut s = Sched::new(Capacity { mem_mib: 1 << 30, vcpus: 1 << 20, overhead_mib: 128, max_vms: 2, max_xl: 4 }, 99);
        for id in ["x", "y", "z"] {
            s.push("a", item(id, VmSize::S));
        }
        assert_eq!(ids(&mut s), ["x", "y"]);
        assert_eq!(s.position("z"), Some(1), "z waits for a seat");
        s.release("x");
        assert_eq!(ids(&mut s), ["z"]);
    }

    /// Runs put back after root's `vm_host_full` come first, in the order
    /// they were taken, however their refusals came back; then the accounts'
    /// turns go on as they were.
    #[test]
    fn runs_put_back_come_first_in_the_order_they_were_taken() {
        let mut s = sched(100, 100);
        for (a, id) in [("a", "a1"), ("a", "a2"), ("a", "a3"), ("b", "b1"), ("b", "b2"), ("c", "c1")] {
            s.push(a, item(id, VmSize::S));
        }
        let taken: Vec<(String, Item)> = (0..4).map(|_| s.next(|_, _| true).unwrap()).collect();
        assert_eq!(taken.iter().map(|(_, i)| i.id.as_str()).collect::<Vec<_>>(), ["a1", "b1", "c1", "a2"]);
        // Refused, and back in another order.
        for k in [3, 1, 0, 2] {
            let (a, i) = taken[k].clone();
            s.put_back(&a, i);
        }
        assert_eq!(s.position("a1"), None, "room: it starts now");
        assert_eq!(ids(&mut s), ["a1", "b1", "c1", "a2", "b2", "a3"]);
    }

    /// However often root refuses them: the first one asks each time, and
    /// the order stays (one at a time, as the service asks a full host).
    #[test]
    fn runs_put_back_keep_their_order_over_many_refusals() {
        let mut s = sched(100, 100);
        for (a, id) in [("a", "a1"), ("a", "a2"), ("b", "b1")] {
            s.push(a, item(id, VmSize::S));
        }
        let taken: Vec<(String, Item)> = (0..3).map(|_| s.next(|_, _| true).unwrap()).collect();
        for (a, i) in taken {
            s.put_back(&a, i);
        }
        for round in 0..5 {
            let (a, i) = s.next(|_, _| true).unwrap();
            assert_eq!(i.id, "a1", "round {round}");
            s.put_back(&a, i);
        }
        assert_eq!(ids(&mut s), ["a1", "b1", "a2"]);
    }

    #[test]
    fn a_run_put_back_waits_for_room_and_nobody_passes_it() {
        let mut s = sched(2, 100);
        s.push("a", item("a1", VmSize::S));
        let (a, i) = s.next(|_, _| true).unwrap();
        s.reserve("x", "x", VmSize::S);
        s.put_back(&a, i);
        s.reserve("y", "y", VmSize::S);
        s.push("b", item("b1", VmSize::S));
        assert_eq!((s.position("a1"), s.position("b1")), (Some(1), Some(2)));
        assert!(ids(&mut s).is_empty());
        s.release("x");
        assert_eq!(ids(&mut s), ["a1"]);
        assert!(s.remove("b1") && s.is_empty());
    }

    /// Small runs of others never pass the account whose turn it is, so a
    /// large run gets its room.
    #[test]
    fn a_large_run_is_not_starved() {
        let mut s = sched(4, 100);
        for id in ["x1", "x2", "x3"] {
            s.reserve(id, "x", VmSize::S);
        }
        s.push("a", item("big", VmSize::M));
        s.push("b", item("small", VmSize::S));
        assert!(ids(&mut s).is_empty(), "small waits behind big");
        s.release("x1");
        assert_eq!(ids(&mut s), ["big"]);
    }

    /// No more XLs at once than the cap; one waiting for it keeps its turn
    /// and place, and the smaller sizes pass it, put back or not. With a
    /// cap of 0 an XL never fits.
    #[test]
    fn xls_wait_for_each_other_under_their_cap() {
        let mut s = Sched::new(Capacity { mem_mib: 1 << 30, vcpus: 1 << 20, overhead_mib: 128, max_vms: 1000, max_xl: 2 }, 99);
        for id in ["x1", "x2", "x3"] {
            s.push("a", item(id, VmSize::Xl));
        }
        s.push("b", item("b1", VmSize::S));
        s.push("c", item("c1", VmSize::L));
        assert_eq!(ids(&mut s), ["x1", "b1", "c1", "x2"]);
        assert_eq!(s.position("x3"), Some(1), "x3 waits for an XL seat");
        s.push("b", item("b2", VmSize::M));
        assert_eq!(ids(&mut s), ["b2"], "and the smaller pass it");
        s.release("b1");
        assert!(ids(&mut s).is_empty(), "a smaller one ending frees no XL seat");
        s.release("x1");
        assert_eq!(ids(&mut s), ["x3"]);
        // Put back at the cap: passed over too.
        let (a, x4) = {
            s.release("x3");
            s.push("a", item("x4", VmSize::Xl));
            s.next(|_, _| true).unwrap()
        };
        s.reserve("x5", "z", VmSize::Xl);
        s.put_back(&a, x4);
        s.push("d", item("d1", VmSize::S));
        assert_eq!(ids(&mut s), ["d1"]);
        assert_eq!(s.position("x4"), Some(1));
        s.release("x5");
        assert_eq!(ids(&mut s), ["x4"]);
        // The XL cap counts XLs only, and memory still holds for them.
        assert!(s.ever_fits(VmSize::Xl));
        let none = Sched::new(Capacity { max_xl: 0, ..s.cap }, 99);
        assert!(!none.ever_fits(VmSize::Xl) && none.ever_fits(VmSize::L));
        let mut tight = Sched::new(Capacity { mem_mib: 32768 + 128 + 4096 + 128, vcpus: 1000, overhead_mib: 128, max_vms: 1000, max_xl: 4 }, 99);
        tight.push("a", item("x", VmSize::Xl));
        tight.push("a", item("y", VmSize::Xl));
        tight.push("b", item("s", VmSize::S));
        assert_eq!(ids(&mut tight), ["x", "s"], "y waits for memory, under the cap");
    }

    #[test]
    fn an_account_at_its_limit_or_not_allowed_is_passed_over() {
        let mut s = sched(100, 1);
        for id in ["a1", "a2"] {
            s.push("a", item(id, VmSize::S));
        }
        s.push("b", item("b1", VmSize::S));
        assert_eq!(s.next(|a, _| a != "a").unwrap().1.id, "b1");
        assert_eq!(ids(&mut s), ["a1"], "a2 waits for a1");
        s.release("a1");
        assert!(s.remove("a2") && !s.remove("a2"));
        assert!(s.is_empty());
    }
}
