//! What erasing a participant leaves that is K5's own and not the kit's: the
//! copies kept when two versions of a file clashed are named after the writer
//! whose version was replaced ([`super::conflicts::copy_name`]), and the
//! Thread line, the inbox note and the Access Audit line about such a copy
//! name the file, and sometimes the writer. The erasure's answer says so
//! ([`entry`]) and names the copies found. Nothing is renamed or deleted.
//!
//! A copy somebody opened is a document of its own, with its own history: the
//! erasure doesn't reach it, so it is marked, with the command that does.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use k2_core::brand::CLI_NAME;
use k2_core::product_name;
use k2_mpc_base::store::{DocKey, DocStore};
use serde_json::{json, Value};
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

use super::conflicts::{plain_name, split_ext, K2Names, Names, UNNAMED_AGENT};
use super::host::{conflict_folder_of, conflict_roots, Principal};
use super::target::Target;

/// What can be neither looked for nor named ([`look`]).
const BESIDE_A_LINK: &str = concat!("\n  ", product_name!(), " can't find a copy that somebody renamed or moved, nor look beside a link the file was opened through");
/// Which documents removing a person doesn't cover, as a person reads it: every
/// live kind there is (a test holds it to [`super::target::Tier`]), until K5
/// offers removing a person from live documents.
macro_rules! live_docs_keep_people {
    () => {
        concat!(product_name!(), " doesn't offer removing a person from live documents yet: Markdown and other text files (CSV too), and slides, timelines and 3D scenes while they open live")
    };
}
pub(super) use live_docs_keep_people;

/// Most copies the answer names; the rest is a number.
pub const MOST: usize = 20;

/// One kept copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copy {
    /// Relative to the workspace, `/`-separated; whole when it is kept elsewhere.
    pub rel: String,
    pub abs: PathBuf,
    /// K5 has it as a document, with a history of its own.
    pub has_history: bool,
    /// This file's history names it. Else it is found by its name alone, and
    /// may have been kept of another file that had this name.
    pub recorded: bool,
}

/// What tells a participant's copies. Asked before the erasure, which takes
/// what the document's records say about it away.
#[derive(Debug, Default)]
pub struct Traces {
    /// The names it may stand under in a copy's file name: what it is called
    /// now, its login, and what this document's versions called it.
    pub names: BTreeSet<String>,
    /// File names ([`nfc`]) of the copies that keep a version it wrote, as
    /// the versions say.
    pub copies: BTreeSet<String>,
}

impl Traces {
    pub fn add(&mut self, more: Traces) {
        self.names.extend(more.names);
        self.copies.extend(more.copies);
    }
}

/// `s` with each accented letter as one character: a Mac's file names may
/// have it as two.
fn nfc(s: &str) -> String {
    s.nfc().collect()
}

/// The last part of a path as a version records it, [`nfc`].
fn file_name(recorded: &str) -> String {
    nfc(recorded.rsplit(['/', '\\']).next().unwrap_or(recorded))
}

/// The versions that name `pid`, as the writer or as the one it was written
/// for. `Err`: they can't be read.
pub fn versions_with(pid: &str, key: &DocKey, store: Option<&DocStore>) -> Result<Vec<u64>, String> {
    let store = store.ok_or("no store")?;
    let Some(id) = store.find(key).map_err(|e| e.to_string())? else { return Ok(Vec::new()) };
    let versions = store.blob_versions(id).map_err(|e| e.to_string())?;
    Ok(versions.into_iter().filter(|(_, v)| v.author == pid || v.on_behalf_of.as_deref() == Some(pid)).map(|(n, _)| n).collect())
}

/// What `pid` is known by here ([`Traces`]).
pub fn traces_of(pid: &str, key: &DocKey, store: Option<&DocStore>) -> Traces {
    let (mut names, mut copies) = (BTreeSet::new(), BTreeSet::new());
    match Principal::parse(pid) {
        Some(Principal::Person(login)) => {
            names.insert(K2Names.person_name(&login));
            names.insert(login);
        }
        Some(Principal::Agent(id)) => names.extend(K2Names.agent_name(&id)),
        None => {}
    }
    if let Some(versions) = store.and_then(|s| s.blob_versions(s.find(key).ok()??).ok()) {
        // A copy keeps the version before the save that records it.
        copies.extend(versions.windows(2).filter_map(|w| {
            let ((before, kept), (n, save)) = (&w[0], &w[1]);
            let theirs = *n == before + 1 && kept.author == pid && kept.author_name != UNNAMED_AGENT;
            save.conflict_copy.as_deref().filter(|_| theirs).map(file_name)
        }));
        names.extend(versions.into_iter().filter(|(_, v)| v.author == pid).map(|(_, v)| v.author_name));
    }
    let names = names.into_iter().map(|n| plain_name(&n)).filter(|n| !n.is_empty() && n != UNNAMED_AGENT).collect();
    Traces { names, copies }
}

/// The writer's part of `file`, when it is the name of a copy kept of a file
/// called `of`: `notes (conflict <writer> 2026-12-25 141000).md` or
/// `notes (<writer>'s version).md`, with ` 2`, ` 3` … when that was taken.
fn writer_in<'a>(file: &'a str, of: &str) -> Option<&'a str> {
    let (stem, ext) = split_ext(of);
    let rest = file.strip_prefix(stem)?.strip_suffix(ext)?.strip_prefix(" (")?;
    let (inner, again) = rest.rsplit_once(')')?;
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !(again.is_empty() || again.strip_prefix(' ').is_some_and(number)) {
        return None;
    }
    if let Some(who) = inner.strip_suffix("'s version") {
        return Some(who);
    }
    let (who, day_and_time) = inner.strip_prefix("conflict ")?.split_at_checked(inner.len().checked_sub("conflict ".len() + 18)?)?;
    let stamp = day_and_time.bytes().map(|b| if b.is_ascii_digit() { b'0' } else { b }).eq(*b" 0000-00-00 000000");
    stamp.then_some(who)
}

/// Where the writer stands in the name of a copy whose file had another name
/// when it was kept: somewhere after the first ` (`. Where exactly can't be
/// told, as a file's name and a writer's may both hold one.
fn writer_within(file: &str) -> Option<&str> {
    file.split_once(" (").map(|(_, rest)| rest)
}

/// The file names of the copies `t`'s own history says were kept of it, under
/// whatever name it had then: a rename carries the history along. And why
/// there may be more, when it can't say all.
fn recorded_in(t: &Target, store: Option<&DocStore>) -> (BTreeSet<String>, Option<&'static str>) {
    const UNREAD: &str = "this file's history can't be read, so there may be more copies";
    const THINNED: &str = "some older versions of this file are gone from its history, so there may be more copies";
    let versions = match store.map(|s| s.find(&t.key()).and_then(|id| id.map(|id| s.blob_versions(id)).transpose())) {
        Some(Ok(v)) => v.unwrap_or_default(),
        None | Some(Err(_)) => return (BTreeSet::new(), Some(UNREAD)),
    };
    // Versions are numbered from 1 without a gap until some are thinned out.
    let whole = versions.iter().zip(1..).all(|((id, _), n)| *id == n);
    (versions.into_iter().filter_map(|(_, v)| v.conflict_copy.as_deref().map(file_name)).collect(), (!whole).then_some(THINNED))
}

/// Whether `name` stands in `text` as a word of its own, in any case: "Ann"
/// in "Ann Lee", not in "Annual".
fn holds(text: &str, name: &str) -> bool {
    let (text, name) = (nfc(&text.to_lowercase()), nfc(&name.to_lowercase()));
    let inside = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || is_combining_mark(c));
    !name.is_empty() && text.match_indices(&name).any(|(at, m)| !inside(text[..at].chars().next_back()) && !inside(text[at + m.len()..].chars().next()))
}

/// What a look for copies came to.
struct Looked {
    copies: Vec<Copy>,
    /// Places where copies may lie that weren't looked through, and why.
    not: Vec<String>,
    /// Copies this file's history names that aren't in any place looked
    /// through.
    missing: Vec<String>,
    /// Why there may be copies nobody can name.
    maybe_more: Option<&'static str>,
}

/// The copies kept of `t` that are `who`'s: those its history names, whatever
/// it was called then, and those called after its name now. Of the first the
/// history says who wrote them; where only the file name speaks, one that may
/// hold one of the names counts. The history also decides which are its own: a
/// file that had this name before may have left copies too
/// ([`Copy::recorded`]). Looked through: the folder the file is in, and every conflict folder between it
/// and its workspace's edge ([`conflict_roots`]). A place that couldn't be, or
/// lies above that edge (it may be somebody else's), is only named.
fn look(t: &Target, who: &Traces, store: Option<&DocStore>) -> Looked {
    let (recorded, maybe_more) = recorded_in(t, store);
    let named = |writer: Option<&str>| writer.is_some_and(|w| who.names.iter().any(|n| holds(w, n)));
    let theirs = |copy: &str| who.copies.contains(copy) || named(writer_within(copy));
    let mut found = Looked { copies: Vec::new(), not: Vec::new(), missing: Vec::new(), maybe_more };
    let Some((of, beside)) = t.abs.file_name().and_then(|n| n.to_str()).zip(t.abs.parent()) else {
        found.not.push("the file's name can't be read".into());
        return found;
    };
    let of = nfc(of);
    let shown = |p: &Path| match p.strip_prefix(&t.root) {
        Ok(r) if r.as_os_str().is_empty() => "the document's folder".to_string(),
        Ok(r) => r.to_string_lossy().replace('\\', "/"),
        Err(_) => p.to_string_lossy().into_owned(),
    };
    let mut folders = BTreeSet::from([beside.to_path_buf()]);
    let roots = conflict_roots(&t.abs);
    for root in roots.iter().flatten() {
        match conflict_folder_of(root) {
            Ok(real) => folders.extend(real),
            Err(_) => found.not.push(format!("{} (it leads out of the workspace or can't be read)", shown(&k2_core::workspace_dot_dir(root).join("conflicts")))),
        }
    }
    if roots.is_none() {
        found.not.push("the .k2/conflicts of its workspace (which workspace the file is in can't be told)".into());
    }
    // Any other conflict folder on the way up is named, not looked through:
    // above that edge, or in a workspace's own folder of another name than the
    // one in use ([`k2_core::paths::WORKSPACE_DOT_DIR_NAMES`]). (By the
    // path as it was given: for a file reached through a link, one may lie
    // above the link's place, which isn't known here: [`BESIDE_A_LINK`].)
    for dir in t.abs.ancestors().skip(1) {
        let looked_in = roots.iter().flatten().any(|r| r == dir).then(|| k2_core::workspace_dot_dir(dir));
        for own in k2_core::paths::WORKSPACE_DOT_DIR_NAMES.iter().map(|n| dir.join(n)).filter(|o| looked_in.as_ref() != Some(o)) {
            use std::io::ErrorKind::{NotADirectory, NotFound};
            let place = own.join("conflicts");
            let why = match std::fs::symlink_metadata(&place) {
                Ok(_) => "copies may lie there",
                Err(e) if matches!(e.kind(), NotFound | NotADirectory) => continue,
                Err(_) => "it can't be read",
            };
            let above = if dir.starts_with(&t.root) { "" } else { "above this workspace; " };
            found.not.push(format!("{} ({above}{why})", place.display()));
        }
    }
    for dir in folders {
        let listed = std::fs::read_dir(&dir).and_then(|es| es.map(|e| e.and_then(|e| Ok((e.file_name(), e.file_type()?)))).collect::<Result<Vec<_>, _>>());
        let Ok(listed) = listed else {
            found.not.push(format!("{} (it can't be read)", shown(&dir)));
            continue;
        };
        for (file, kind) in listed {
            let Some(file) = file.to_str().filter(|_| kind.is_file()) else { continue };
            let name = nfc(file);
            let recorded = recorded.contains(&name);
            if !named(writer_in(&name, &of)) && !(recorded && theirs(&name)) {
                continue;
            }
            let abs = dir.join(file);
            let rel = shown(&abs);
            let key = DocKey { space: t.project_id.clone(), path: rel.clone() };
            let has_history = store.is_some_and(|s| matches!(s.find(&key), Ok(Some(_))));
            found.copies.push(Copy { rel, abs, has_history, recorded });
        }
    }
    found.copies.sort_by(|a, b| b.recorded.cmp(&a.recorded).then_with(|| a.rel.cmp(&b.rel)));
    let here = |name: &String| found.copies.iter().any(|c| c.recorded && c.abs.file_name().and_then(|f| f.to_str()).is_some_and(|f| nfc(f) == *name));
    found.missing = recorded.iter().filter(|n| theirs(n) && !here(n)).cloned().collect();
    found
}

/// The documents that keep an earlier history of `t`'s path: K5 sets one aside
/// under a name of its own when another file takes the path
/// ([`super::carry`]). They are in the store, with no file on the disk, so
/// no command opens them. `Err`: the store couldn't be asked.
fn earlier_histories(t: &Target, store: &DocStore) -> Result<Vec<String>, String> {
    let folder = t.rel.rsplit_once('/').map_or("", |(f, _)| f);
    let (mut found, mut after) = (Vec::new(), None::<String>);
    loop {
        let page = store.keys_under(&t.project_id, folder, after.as_deref(), 1000).map_err(|e| e.to_string())?;
        found.extend(page.keys.iter().map(|k| k.path.clone()).filter(|p| super::carry::shelf_of(p).as_ref() == Some(&t.rel)));
        match page.next {
            Some(n) => after = Some(n),
            None => return Ok(found),
        }
    }
}

/// `s` for a line on a terminal: no control characters.
fn plain(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { '_' } else { c }).collect()
}

/// `s` as one word of a shell line.
fn quoted(s: &str) -> String {
    format!("'{}'", plain(s).replace('\'', r"'\''"))
}

/// How to remove `pid` from the copy at `path`: the command, or in words where
/// it can't be one line for every shell (Windows has two that quote
/// differently, and neither takes a control character).
fn how_to_erase(pid: &str, pseudonym: &str, path: &Path, windows: bool) -> String {
    let path = path.to_string_lossy();
    if windows || [pid, pseudonym, &path].iter().any(|s| s.contains(char::is_control)) {
        return format!("remove the person there too, with {CLI_NAME} doc erase-participant on this copy: {}", plain(&path));
    }
    format!("remove the person there too: {CLI_NAME} doc erase-participant --participant {} --pseudonym {} {}", quoted(pid), quoted(pseudonym), quoted(&path))
}

/// The entry in an erasure's `notReached`, in the form of the kit's own: it is
/// always there, and says what was found.
pub fn entry(t: &Target, who: &Traces, store: Option<&DocStore>, pid: &str, pseudonym: &str) -> Value {
    let earlier = store.map_or_else(|| Ok(Vec::new()), |s| earlier_histories(t, s));
    say(look(t, who, store), earlier, pid, pseudonym)
}

/// [`entry`]'s words for what was found.
fn say(looked: Looked, earlier: Result<Vec<String>, String>, pid: &str, pseudonym: &str) -> Value {
    let Looked { copies, mut not, missing, maybe_more } = looked;
    let earlier = earlier.unwrap_or_else(|_| {
        not.push("earlier histories of this path (the document store can't be read)".into());
        Vec::new()
    });
    let everywhere = not.is_empty() && missing.is_empty() && maybe_more.is_none() && earlier.is_empty();
    let mut how = concat!(
        "a note in an inbox can be deleted there; ",
        product_name!(),
        "'s line on the Thread and the line in the Access Audit stay, and this file's own history goes on naming the copies"
    )
    .to_string();
    if copies.is_empty() && !everywhere {
        how.push_str(". No copy with the name in its file name was found in the places looked through");
    } else if copies.is_empty() {
        how.push_str(". No copy with the name in its file name was found");
    } else if copies[0].recorded {
        how.push_str(". Copies with the name in their file name; delete those you don't need:");
    }
    let by_name_alone = copies.iter().position(|c| !c.recorded);
    for (i, c) in copies.iter().take(MOST).enumerate() {
        if by_name_alone == Some(i) {
            how.push_str(if i == 0 { ". " } else { "\n  " });
            how.push_str("Copies called after this file's name, which its history doesn't name; they may be another file's, so look before you delete one:");
        }
        how.push_str(&format!("\n  {}", plain(&c.rel)));
        if c.has_history {
            how.push_str(&format!("\n    this copy has a history of its own; {}", how_to_erase(pid, pseudonym, &c.abs, cfg!(windows))));
        }
    }
    let more = copies.len().saturating_sub(MOST);
    if more > 0 {
        how.push_str(&format!("\n  and {more} more"));
    }
    for name in missing.iter().take(MOST) {
        how.push_str(&format!("\n  named in this file's history, but not in any place looked through (deleted, renamed or moved): {}", plain(name)));
    }
    if missing.len() > MOST {
        how.push_str(&format!("\n  and {} more of those", missing.len() - MOST));
    }
    if let Some(why) = maybe_more {
        how.push_str(&format!("\n  {why}"));
    }
    for place in &not {
        how.push_str(&format!("\n  not looked through: {}", plain(place)));
    }
    for rel in earlier.iter().take(MOST) {
        how.push_str(&format!("\n  not reached: an earlier history of this path, with its own versions and names; no command opens it yet: {}", plain(rel)));
    }
    if earlier.len() > MOST {
        how.push_str(&format!("\n  and {} more of those", earlier.len() - MOST));
    }
    // Always: whether somebody ever opened it that way isn't kept.
    how.push_str(BESIDE_A_LINK);
    json!({
        "what": "KeptCopies",
        "describe": concat!("the names of copies ", product_name!(), " kept of this file, and ", product_name!(), "'s messages about them: they can still hold the person's name"),
        "k2": how,
        "copies": copies.iter().take(MOST).map(|c| json!({ "path": c.rel, "hasHistory": c.has_history, "inThisFilesHistory": c.recorded })).collect::<Vec<_>>(),
        "more": more,
        "earlierHistories": earlier,
        "notLookedThrough": not,
        "notFound": missing,
        "maybeMore": maybe_more,
    })
}

/// The first line of an erasure's `notReached`: it renames the person in the
/// document's records and clears their comments, and never writes the file or
/// the content of a saved version.
pub fn the_file() -> Value {
    json!({ "what": "TheFile", "describe": "the file and its saved versions: their contents weren't changed; they may still hold the person's name or words" })
}

/// What an erasure of `pid` never reaches besides, one line each.
pub fn never_reached(pid: &str) -> Vec<Value> {
    // Comment `--hint` fields remain in place during participant erasure and
    // are listed here accordingly.
    let words = json!({ "what": "Words", "describe": "words that name the person: others' comments, a version's name, an agent's display name, and the --hint of any comment" });
    let others = json!({ "what": "OtherDocuments", "describe": concat!("every other document: this removed the person from this one file. ", live_docs_keep_people!()) });
    let memory = json!({ "what": "Memory", "describe": concat!(product_name!(), "'s memory: until the document is closed, ", product_name!(), " may keep the person's id in it") });
    let access = access_left(pid).map(|describe| json!({ "what": "Access", "describe": describe }));
    let disk = json!({ "what": "ServerDisk", "describe": "some records of this document on the server's disk: they may still hold the person's name or words" });
    [others, words, memory, disk].into_iter().chain(access).collect()
}

/// Who can still bring `pid` back into the file. `None`: the login is gone,
/// so nobody opens it as them and no agent may name them.
fn access_left(pid: &str) -> Option<&'static str> {
    use k2_core::connect_users::{list_users, Role};
    const OPENS: &str = "the person's access: they, or an agent working for them, can still open this file and are in it anew then; to keep them out, take their access away first";
    match Principal::parse(pid) {
        // The list, not one login's role: that can't tell "gone" from "can't be read".
        Some(Principal::Person(login)) if login != k2_core::notify_prefs::OWNER => match list_users().map(|all| all.into_iter().find(|u| u.username == login).map(|u| u.role)) {
            // A Voice & Chat only login opens no document, but agents serve it.
            Ok(Some(role)) if role < Role::Member => Some("the person's login: an agent working for them can still write in this file under their name"),
            Ok(None) => None,
            Ok(Some(_)) | Err(_) => Some(OPENS),
        },
        _ => Some(OPENS),
    }
}

/// What a purge of comments never reaches besides.
pub fn purge_never_reaches() -> [Value; 3] {
    let opened = json!({ "what": "OpenedCopies", "describe": concat!("the comments of copies of this file that were opened in ", product_name!(), ": each is a document of its own") });
    // The kit keeps them with the connection, not in the document's records.
    let notes = json!({ "what": "LiveNotes", "describe": "notes on what someone is doing: they may hold the same words until that person disconnects" });
    let disk = json!({ "what": "ServerDisk", "describe": "some records of this document on the server's disk: they may still hold the same words" });
    [opened, notes, disk]
}

#[cfg(test)]
#[path = "kept_copies_tests.rs"]
mod tests;
