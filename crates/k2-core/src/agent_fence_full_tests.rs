//! A system folder too full to list: `/tmp` stays closed and the session
//! starts, the others keep the refusal ([`full::listed`]).

use super::*;
use full::{listed, Listed};

/// `<top>/tmp` and `<top>/var`, one of them with 300 entries.
struct Two(PathBuf);

impl Two {
    fn full(name: &str) -> Two {
        let top = canon(&std::env::temp_dir()).join(format!("k2-full-{}", uuid::Uuid::new_v4().simple()));
        for d in ["tmp/theirs", "tmp/k5/bin", "var/theirs", "var/lib"] {
            std::fs::create_dir_all(top.join(d)).unwrap();
        }
        for n in 0..300 {
            std::fs::write(top.join(name).join(format!("entry-{n:03}")), "").unwrap();
        }
        Two(top)
    }
    fn at(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
    /// Both folders and K5's programs in `tmp`, around `closed`, of which
    /// `gone` is gone.
    fn listed(&self, closed: &[&str], gone: &[&str]) -> Listed {
        let base: Vec<String> = ["tmp", "var", "tmp/k5/bin"].iter().map(|d| s(&self.at(d))).collect();
        let of = |rels: Vec<&&str>| rels.into_iter().map(|c| self.at(c)).collect::<Vec<_>>();
        let there = of(closed.iter().filter(|c| !gone.contains(c)).collect());
        listed(&base, of(closed.iter().collect()), || there, &[self.at("tmp")], ROOM)
    }
}

impl Drop for Two {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Less than 300 entries take, more than a few do.
const ROOM: usize = 4 * 1024;

fn opens(l: &Listed, p: &Path) -> bool {
    l.ro.iter().any(|r| p.starts_with(r))
}

#[test]
fn a_full_tmp_is_closed_and_the_rest_stays() {
    let t = Two::full("tmp");
    let l = t.listed(&["tmp/theirs", "tmp/k5", "var/theirs"], &[]);
    assert!(l.tmp_closed && full::size(&l.ro) <= ROOM);
    for no in ["tmp", "tmp/theirs", "tmp/entry-001", "tmp/k5", "tmp/k5/secret", "tmp/later", "var/theirs"] {
        assert!(!opens(&l, &t.at(no)), "{no}: {:?}", l.ro);
    }
    for yes in ["tmp/k5/bin/x", "var/lib/x"] {
        assert!(opens(&l, &t.at(yes)), "{yes}: {:?}", l.ro);
    }
    // Nothing is open that the full list wouldn't have opened.
    let base = [s(&t.at("tmp")), s(&t.at("var")), s(&t.at("tmp/k5/bin"))];
    let whole = Listed { ro: resolve_then_carve(&base, &[t.at("tmp/theirs"), t.at("tmp/k5"), t.at("var/theirs")]), tmp_closed: false };
    assert!(l.ro.iter().all(|r| opens(&whole, Path::new(r))), "{:?}", l.ro);
}

#[test]
fn a_tmp_with_nothing_closed_in_it_or_few_entries_stays_open() {
    let t = Two::full("tmp");
    let l = t.listed(&["var/theirs"], &[]);
    assert!(!l.tmp_closed && opens(&l, &t.at("tmp/entry-001")), "one rule for all of it: {:?}", l.ro);
    let t = Two::full("var");
    let l = t.listed(&["tmp/theirs"], &[]);
    assert!(!l.tmp_closed && opens(&l, &t.at("var/entry-001")) && !opens(&l, &t.at("tmp/theirs")), "{:?}", l.ro);
}

#[test]
fn a_full_var_is_listed_whole_and_refused_later() {
    let t = Two::full("var");
    for closed in [&["var/theirs"][..], &["var/theirs", "tmp/theirs"]] {
        let l = t.listed(closed, &[]);
        assert!(!l.tmp_closed && full::size(&l.ro) > ROOM && opens(&l, &t.at("var/entry-001")), "{closed:?}");
    }
}

/// A registered folder that is gone never costs a start; a `/tmp` it was
/// listed for stays closed all the same.
#[test]
fn a_folder_that_is_gone_costs_no_start() {
    let t = Two::full("var");
    let l = t.listed(&["var/away"], &["var/away"]);
    assert!(!l.tmp_closed && l.ro.contains(&s(&t.at("var"))), "{:?}", l.ro);
    assert!(full::size(&t.listed(&["var/theirs", "var/away"], &["var/away"]).ro) > ROOM, "one that is there still counts");
    let t = Two::full("tmp");
    let l = t.listed(&["tmp/away"], &["tmp/away"]);
    assert!(l.tmp_closed && !opens(&l, &t.at("tmp/entry-001")), "{:?}", l.ro);
}

/// Only what isn't there is gone: not a link that leads nowhere, nor what
/// can't be looked at.
#[test]
fn a_folder_out_of_reach_isnt_gone() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let t = Two::full("var");
    assert!(full::is_gone(&t.at("tmp/away")) && full::is_gone(&t.at("tmp/away/")) && !full::is_gone(&t.at("tmp/theirs")));
    symlink(t.at("nowhere"), t.at("tmp/link")).unwrap();
    assert!(!full::is_gone(&t.at("tmp/link")) && !full::is_gone(&t.at("tmp/link/")), "a link that leads nowhere");
    assert!(!full::is_gone(&t.at("var/entry-001/x")), "a file on the way");
    let shut = t.at("tmp/shut");
    std::fs::create_dir_all(shut.join("ws")).unwrap();
    std::fs::set_permissions(&shut, PermissionsExt::from_mode(0o000)).unwrap();
    let gone = full::is_gone(&shut.join("ws"));
    std::fs::set_permissions(&shut, PermissionsExt::from_mode(0o755)).unwrap();
    assert!(!gone, "a folder that can't be looked in");
}

/// `/tmp` inside `/var` (by a link, or mounted there a second time): closed
/// under each name, and `/var` stays open around it.
#[test]
fn a_full_tmp_is_closed_under_each_of_its_names() {
    let t = Two::full("var/lib");
    let base = [s(&t.at("var")), s(&t.at("tmp"))];
    let closed = vec![t.at("var/lib/theirs"), t.at("tmp/theirs")];
    let l = listed(&base, closed.clone(), || closed, &[t.at("tmp"), t.at("var/lib")], ROOM);
    assert!(l.tmp_closed && !opens(&l, &t.at("var/lib/entry-001")) && !opens(&l, &t.at("tmp/k5")) && opens(&l, &t.at("var/theirs")), "{:?}", l.ro);
}
