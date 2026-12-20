//! File tabs in a workspace's shared layout (hidden tabs, 0.47.7).
//!
//! The saved layout (`workspace_layouts`, the primary workspace row) is the
//! shared structure every client adopts: its columns (`tabs`, then each
//! `extraGroups[*].tabs`) and which tab sits in which column. A file is
//! "shown as a tab" when any column holds a tab with a `file-viewer` item
//! for it (`filePath`, absolute, as the app writes it).
//!
//! - [`shown_files`]: the files the layout shows, workspace-relative
//!   (`GET /cli/docs/held`'s `hasTab`).
//! - [`ensure_file_tab`]: a tab for a file at the end of the first column,
//!   through the same revision-checked write the app's saves use
//!   ([`crate::sidecar::edit_layout`]). Nothing else in the layout changes:
//!   no column's selected tab, no focus; a file already shown is left as it
//!   is (`k5 doc open --tab`).

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::{json, Value};

use crate::sidecar::LayoutWrite;

/// Every column's tab list: `tabs`, then each `extraGroups[*].tabs`.
fn columns(layout: &Value) -> impl Iterator<Item = &Value> {
    let extra = layout.get("extraGroups").and_then(Value::as_array).into_iter().flatten();
    std::iter::once(layout)
        .chain(extra)
        .filter_map(|g| g.get("tabs")?.as_array())
        .flatten()
}

/// The `filePath` of every file-viewer item in any column, as written.
pub fn file_tab_paths(layout: &Value) -> Vec<String> {
    columns(layout)
        .filter_map(|tab| tab.get("paneGroups")?.as_object())
        .flat_map(|panes| panes.values())
        .filter_map(|pane| pane.get("items")?.as_array())
        .flatten()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("file-viewer"))
        .filter_map(|item| item.get("filePath").and_then(Value::as_str))
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect()
}

/// `file` (absolute) inside `root`, `/`-separated; `None` outside it. A
/// file that exists is compared in its canonical form, the way a doc's own
/// path is resolved (an in-workspace symlink, a symlinked home, `/var` and
/// `/private/var` name the file they lead to); one that doesn't, as written.
pub fn rel_in(root: &Path, file: &str) -> Option<String> {
    let strip = |f: &Path, r: &Path| -> Option<String> {
        let rel = f.strip_prefix(r).ok()?;
        let s = rel.to_string_lossy().replace('\\', "/");
        (!s.is_empty()).then_some(s)
    };
    let f = Path::new(file);
    if let Ok(cf) = dunce::canonicalize(f) {
        let cr = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        return strip(&cf, &cr);
    }
    strip(f, root)
}

/// The workspace-relative files `layout` shows as a tab (any column).
pub fn shown_in(layout: &Value, root: &Path) -> BTreeSet<String> {
    file_tab_paths(layout).iter().filter_map(|p| rel_in(root, p)).collect()
}

/// The files the workspace's saved layout (its primary workspace's row)
/// shows as a tab, workspace-relative. No layout: none.
pub fn shown_files(project_id: &str, root: &Path) -> Result<BTreeSet<String>, String> {
    let Some(workspace_id) = crate::db::read(|conn| crate::sidecar::primary_workspace_id(conn, project_id)) else {
        return Ok(BTreeSet::new());
    };
    let (stored, _) = crate::db_ops::workspace_layout_load_with_revision_read(project_id, &workspace_id)?;
    let Some(raw) = stored.filter(|r| !r.trim().is_empty()) else {
        return Ok(BTreeSet::new());
    };
    let layout: Value = serde_json::from_str(&raw).map_err(|e| format!("stored layout is not JSON: {e}"))?;
    Ok(shown_in(&layout, root))
}

/// A tab holding one file viewer for `file` (absolute), the shape the
/// app's `serializeTab(makeFileTab(file))` writes: unpinned, unlocked.
pub fn file_tab_json(file: &str) -> Value {
    let pane = uuid::Uuid::new_v4().to_string();
    let title = file.rsplit(['/', '\\']).find(|s| !s.is_empty()).unwrap_or(file);
    json!({
        "id": uuid::Uuid::new_v4().to_string(),
        "title": title,
        "mosaicTree": pane,
        "paneGroups": {
            pane.clone(): {
                "id": pane,
                "items": [{
                    "id": uuid::Uuid::new_v4().to_string(),
                    "type": "file-viewer",
                    "filePath": file,
                    "pinned": false,
                }],
                "activeItemIndex": 0,
            }
        },
        "locked": false,
    })
}

/// The most tabs (all columns together) a layout may hold for a tab to be
/// added to it by [`add_file_tab`]: a runaway `doc open --tab` stops here
/// instead of growing every client's layout without end.
pub const TAB_CAP: usize = 100;

/// What [`add_file_tab`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddTab {
    Added,
    /// A column shows the file already: nothing changed.
    Already,
    /// The layout holds [`TAB_CAP`] tabs or more: nothing changed.
    Full,
}

/// `rel` (`/`-separated, inside `root`) as a path under `root`, joined part
/// by part so the separators are the system's own.
fn path_under(root: &Path, rel: &str) -> std::path::PathBuf {
    let mut p = root.to_path_buf();
    for part in rel.split('/').filter(|s| !s.is_empty()) {
        p.push(part);
    }
    p
}

/// Add a tab for `rel` (inside `root`) to the end of `layout`'s first
/// column, unless a column shows it already or the layout is full.
/// Nothing else changes: no selected tab, no focused column.
pub fn add_file_tab(layout: &mut Value, root: &Path, rel: &str) -> AddTab {
    if shown_in(layout, root).contains(rel) {
        return AddTab::Already;
    }
    if columns(layout).count() >= TAB_CAP {
        return AddTab::Full;
    }
    let file = path_under(root, rel).to_string_lossy().into_owned();
    let tab = file_tab_json(&file);
    match layout.get_mut("tabs").and_then(Value::as_array_mut) {
        Some(tabs) => tabs.push(tab),
        None => layout["tabs"] = Value::Array(vec![tab]),
    }
    AddTab::Added
}

/// [`add_file_tab`] on the workspace's saved layout, through the
/// revision-checked write ([`crate::sidecar::edit_layout`]: compare and
/// set, tried again on a concurrent save). `Unchanged` when a tab for the
/// file is already there; an error when the layout is full.
pub fn ensure_file_tab(project_id: &str, root: &Path, rel: &str) -> Result<LayoutWrite, String> {
    let mut full = false;
    let r = crate::sidecar::edit_layout(project_id, |layout| match add_file_tab(layout, root, rel) {
        AddTab::Added => true,
        AddTab::Already => false,
        AddTab::Full => {
            full = true;
            false
        }
    })?;
    if full && matches!(r, LayoutWrite::Unchanged { .. }) {
        return Err(format!("the workspace has {TAB_CAP} tabs or more: close some, then ask again"));
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file_tab(id: &str, file: &str) -> Value {
        json!({
            "id": id,
            "title": "x",
            "mosaicTree": format!("pg-{id}"),
            "paneGroups": { format!("pg-{id}"): { "id": format!("pg-{id}"), "items": [{ "id": format!("i-{id}"), "type": "file-viewer", "filePath": file }], "activeItemIndex": 0 } },
        })
    }

    fn terminal_tab(id: &str) -> Value {
        json!({ "id": id, "paneGroups": { "p": { "items": [{ "id": "t", "type": "terminal", "paneGroupId": "p" }] } } })
    }

    #[test]
    fn a_file_shown_in_any_column_counts() {
        let root = Path::new("/w/acme");
        let layout = json!({
            "version": 2,
            "tabs": [terminal_tab("a"), file_tab("b", "/w/acme/notes/plan.md")],
            "extraGroups": [
                { "tabs": [file_tab("c", "/w/acme/readme.md")] },
                { "tabs": [file_tab("d", "/w/other/elsewhere.md"), terminal_tab("e")] },
            ],
            "splitCount": 3,
        });
        let shown = shown_in(&layout, root);
        assert_eq!(shown, ["notes/plan.md", "readme.md"].into_iter().map(String::from).collect::<BTreeSet<_>>());
        assert!(!shown.contains("elsewhere.md"), "another workspace's file is not this one's tab");
    }

    #[test]
    fn adding_a_file_tab_goes_last_in_the_first_column_and_changes_nothing_else() {
        let root = Path::new("/w/acme");
        let before = json!({
            "version": 2,
            "tabs": [terminal_tab("a"), file_tab("b", "/w/acme/a.md")],
            "activeTabId": "a",
            "extraGroups": [{ "tabs": [file_tab("c", "/w/acme/c.md")], "activeTabId": "c" }],
            "activeGroupIndex": 1,
            "splitCount": 2,
        });
        let mut layout = before.clone();
        assert_eq!(add_file_tab(&mut layout, root, "notes/plan.md"), AddTab::Added, "a new tab");
        let tabs = layout["tabs"].as_array().expect("tabs");
        assert_eq!(tabs.len(), 3, "{layout}");
        assert_eq!(&tabs[..2], &before["tabs"].as_array().expect("tabs")[..], "the earlier tabs are as they were");
        let pane = tabs[2]["mosaicTree"].as_str().expect("mosaicTree");
        let item = &tabs[2]["paneGroups"][pane]["items"][0];
        assert_eq!((item["type"].as_str(), item["filePath"].as_str()), (Some("file-viewer"), Some("/w/acme/notes/plan.md")), "{layout}");
        assert_eq!(tabs[2]["title"], "plan.md");
        for k in ["activeTabId", "extraGroups", "activeGroupIndex", "splitCount", "version"] {
            assert_eq!(layout[k], before[k], "{k} is untouched");
        }
        // Again: it is there now, in the first column; nothing changes.
        let once = layout.clone();
        assert_eq!(add_file_tab(&mut layout, root, "notes/plan.md"), AddTab::Already, "no second tab");
        assert_eq!(layout, once);
        // Shown in another column only: no tab is added either.
        assert_eq!(add_file_tab(&mut layout, root, "c.md"), AddTab::Already, "c.md is in the second column");
        assert_eq!(layout, once);
    }

    #[test]
    fn a_layout_with_no_tabs_list_gets_one() {
        let mut layout = json!({ "version": 2 });
        assert_eq!(add_file_tab(&mut layout, Path::new("/w/acme"), "a.md"), AddTab::Added);
        assert_eq!(layout["tabs"].as_array().map(Vec::len), Some(1), "{layout}");
    }

    #[test]
    fn a_full_layout_takes_no_more_tabs() {
        let root = Path::new("/w/acme");
        let tabs: Vec<Value> = (0..TAB_CAP - 1).map(|i| terminal_tab(&format!("t{i}"))).collect();
        let mut layout = json!({ "version": 2, "tabs": tabs, "extraGroups": [{ "tabs": [terminal_tab("x")] }] });
        let before = layout.clone();
        assert_eq!(add_file_tab(&mut layout, root, "a.md"), AddTab::Full, "{TAB_CAP} tabs over two columns");
        assert_eq!(layout, before, "nothing added");
        // One fewer: there is room for one.
        layout["extraGroups"][0]["tabs"] = json!([]);
        assert_eq!(add_file_tab(&mut layout, root, "a.md"), AddTab::Added);
        // A file already shown is Already, full or not.
        assert_eq!(add_file_tab(&mut layout, root, "a.md"), AddTab::Already);
    }

    #[test]
    fn a_windows_path_gets_its_file_name_as_the_title() {
        assert_eq!(file_tab_json(r"C:\Users\ada\ws\plan.md")["title"], "plan.md");
        assert_eq!(file_tab_json("/w/acme/notes/plan.md")["title"], "plan.md");
        assert_eq!(path_under(Path::new("/w/acme"), "notes/plan.md"), Path::new("/w/acme").join("notes").join("plan.md"));
    }

    /// A tab opened through a symlink inside the workspace shows the file
    /// it leads to (the doc's own path is resolved the same way): hasTab is
    /// true for it, and --tab adds no second tab.
    #[cfg(unix)]
    #[test]
    fn a_tab_through_a_symlink_is_the_file_it_leads_to() {
        let dir = std::env::temp_dir().join(format!("k2-layout-tabs-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("dir");
        let root = dunce::canonicalize(&dir).expect("canonical");
        std::fs::write(root.join("real.md"), "x\n").expect("file");
        std::os::unix::fs::symlink(root.join("real.md"), root.join("link.md")).expect("symlink");
        let mut layout = json!({ "version": 2, "tabs": [file_tab("l", &root.join("link.md").to_string_lossy())] });
        let shown = shown_in(&layout, &root);
        assert!(shown.contains("real.md") && !shown.contains("link.md"), "{shown:?}");
        assert_eq!(add_file_tab(&mut layout, &root, "real.md"), AddTab::Already, "no duplicate tab");
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn rel_in_keeps_inside_the_root() {
        let root = Path::new("/w/acme");
        assert_eq!(rel_in(root, "/w/acme/a/b.md").as_deref(), Some("a/b.md"));
        assert_eq!(rel_in(root, "/w/acme"), None, "the root itself is no file");
        assert_eq!(rel_in(root, "/w/acmeish/a.md"), None, "a sibling with the same prefix is outside");
    }
}
