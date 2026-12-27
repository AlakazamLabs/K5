//! The file types inside each multiplayer core ([`crate::docs_cores`]), and
//! which of them the server's people switched off.
//!
//! A core's switch says whether its files can be live docs at all. A type's
//! says the same for the files of that type alone: off, no live doc of them
//! opens for anyone, people or agents, and people see the file the usual way
//! or its preview.
//!
//! The setting is `AppSettings.multiplayer_types_off` (wire
//! `multiplayerTypesOff`, e.g. `{"text": ["tables"]}`), empty by default. It
//! names what is OFF, by core and type, so a type added later follows its
//! core, and an extension may move between cores without taking a choice
//! with it. Which file has which type is the daemon's to say
//! (`k2-docs`, `docs::types`).

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::docs_cores;

/// The settings key (wire name).
pub const SETTING_KEY: &str = "multiplayerTypesOff";

/// At most this many entries in one core's list of a write.
const MAX_LIST: usize = 64;

/// One file type of a core.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileType {
    /// Stable, unique in its core.
    pub id: &'static str,
    pub name: &'static str,
}

const fn t(id: &'static str, name: &'static str) -> FileType {
    FileType { id, name }
}

/// The type for everything a core opens that has no group of its own.
pub const OTHER: &str = "other";

/// Where a core's kinds are the kit's own (Markdown, slides, timelines, fab,
/// 3D, CAD), the ids are the kit's. The Text core's and the any-file core's
/// are groups for people over what the kit detects, not kit families: the
/// kit has a stylesheet as code and an SVG as markup, a person looks for
/// both under web pages. The ids are stored, so they never change; one whose
/// files move to another core simply counts for nothing.
///
/// The types of core `id`, in the order Settings lists them (an unknown
/// core: none).
pub fn types_of(id: &str) -> &'static [FileType] {
    match id {
        docs_cores::MARKDOWN => &const { [t("markdown", "Markdown")] },
        docs_cores::TEXT => &const {
            [
                t("plain", "Plain text"),
                t("tables", "Tables"),
                t("web", "Web pages"),
                t("data", "Data and settings"),
                t("code", "Code"),
                t(OTHER, "Everything else that is text"),
            ]
        },
        docs_cores::ANY_FILE => &const {
            [
                t("images", "Photos and images"),
                t("pdf", "PDF"),
                t("documents", "Office documents"),
                t("spreadsheets", "Spreadsheets"),
                t("presentations", "Presentations"),
                t("artwork", "Layered images and vector art"),
                t("media", "Sound and video"),
                t(OTHER, "Anything else"),
            ]
        },
        // Its files don't ask this switch: the core's own is the one.
        docs_cores::BOARD => &[],
        docs_cores::SLIDES => &const { [t("pptx", "Slides")] },
        docs_cores::TIMELINE => {
            &const { [t("otio", ".otio timelines"), t("fcpxml", ".fcpxml timelines"), t("prproj", ".prproj timelines")] }
        }
        docs_cores::FAB => &const { [t("photoplot", "Photoplot files"), t("drill", "Drill files")] },
        docs_cores::BLEND => &const { [t("blend", "3D scenes")] },
        docs_cores::CAD => &const { [t("dxf", ".dxf drawings"), t("dwg", ".dwg drawings")] },
        _ => &[],
    }
}

fn is_known(core: &str, id: &str) -> bool {
    types_of(core).iter().any(|t| t.id == id)
}

/// The stored choice: per core, the types that are off. Whatever this
/// version doesn't know (a newer version's core, type or shape) stays in it
/// as it was and counts for nothing. Reading never fails: a failure here
/// would lose every other setting with it.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(transparent)]
pub struct TypesOff(BTreeMap<String, Value>);

impl<'de> Deserialize<'de> for TypesOff {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match Value::deserialize(d)? {
            Value::Object(o) => TypesOff(o.into_iter().collect()),
            _ => TypesOff::default(),
        })
    }
}

impl TypesOff {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether type `id` of `core` is off.
    pub fn is_off(&self, core: &str, id: &str) -> bool {
        is_known(core, id) && self.list(core).iter().any(|v| v.as_str() == Some(id))
    }

    /// The types of `core` that are off, in [`types_of`]'s order.
    pub fn off_in(&self, core: &str) -> Vec<&'static str> {
        types_of(core).iter().map(|t| t.id).filter(|id| self.is_off(core, id)).collect()
    }

    fn list(&self, core: &str) -> &[Value] {
        self.0.get(core).and_then(Value::as_array).map_or(&[], Vec::as_slice)
    }
}

/// A refused value as the refusal shows it, never longer than a line.
fn shown(v: &str) -> String {
    let mut s: String = v.chars().take(60).collect();
    if s.len() < v.len() {
        s.push('…');
    }
    s
}

/// Check the `multiplayerTypesOff` of a settings write, if it has one, and
/// make it what is stored: an object of known core ids to lists of that
/// core's type ids, each once, plus the entries `current` holds for the same
/// core that this version doesn't know. A list replaces its core's; cores
/// the write doesn't name stay. The refusal names the first bad entry.
pub fn check_update(partial: &mut Value, current: &TypesOff) -> Result<(), String> {
    let Some(v) = partial.get_mut(SETTING_KEY) else { return Ok(()) };
    let Some(obj) = v.as_object_mut() else {
        return Err(format!("{SETTING_KEY} must be an object of core ids to lists of file types (got {})", shown(&v.to_string())));
    };
    for (core, list) in obj.iter_mut() {
        if docs_cores::by_id(core).is_none() {
            return Err(format!("{SETTING_KEY}.{}: no such core ({})", shown(core), docs_cores::ids_list()));
        }
        if types_of(core).is_empty() {
            return Err(format!("{SETTING_KEY}.{core} has no file types to switch: turn the whole core on or off ({} doc cores off {core})", crate::brand::CLI_NAME));
        }
        let Some(asked) = list.as_array() else {
            return Err(format!("{SETTING_KEY}.{core} must be a list of file types (got {})", shown(&list.to_string())));
        };
        if asked.len() > MAX_LIST {
            return Err(format!("{SETTING_KEY}.{core} has {} entries; at most {MAX_LIST}", asked.len()));
        }
        if let Some(bad) = asked.iter().find(|a| !a.as_str().is_some_and(|id| is_known(core, id))) {
            let ids: Vec<&str> = types_of(core).iter().map(|t| t.id).collect();
            return Err(format!("{SETTING_KEY}.{core}: no such file type: {} ({})", shown(&bad.to_string()), ids.join(", ")));
        }
        let known = types_of(core).iter().map(|t| Value::from(t.id)).filter(|id| asked.contains(id));
        let kept = current.list(core).iter().filter(|v| !v.as_str().is_some_and(|id| is_known(core, id))).cloned();
        *list = Value::Array(known.chain(kept).collect());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_settings::{load, reset, save, settings_file, update, AppSettings};
    use serde_json::json;

    fn off(v: Value) -> TypesOff {
        serde_json::from_value(v).expect("reading never fails")
    }

    fn stored() -> Value {
        serde_json::from_str(&std::fs::read_to_string(settings_file()).expect("settings.json")).expect("json")
    }

    fn write_stored(v: &Value) {
        let file = settings_file();
        std::fs::create_dir_all(file.parent().expect("folder")).expect("folder");
        std::fs::write(file, v.to_string()).expect("write settings.json");
    }

    /// Every core has types; ids are short, lower case and unique in their
    /// core; names describe, they never name a company's product.
    #[test]
    fn every_core_has_types_with_stable_ids_and_neutral_names() {
        for c in docs_cores::CORES {
            let types = types_of(c.id);
            assert_eq!(types.is_empty(), c.view == docs_cores::CoreView::Garden, "{}", c.id);
            for (i, t) in types.iter().enumerate() {
                assert!(t.id.len() <= 13 && t.id.bytes().all(|b| b.is_ascii_lowercase()), "{}/{}", c.id, t.id);
                assert!(types[..i].iter().all(|o| o.id != t.id), "{}/{} twice", c.id, t.id);
                let lower = t.name.to_lowercase();
                for mark in [
                    "blender", "premiere", "final cut", "gerber", "excellon", "adobe", "apple", "autocad", "autodesk",
                    "photoshop", "illustrator", "word", "excel", "powerpoint", "microsoft", "google",
                ] {
                    assert!(!lower.contains(mark), "{}/{}: {}", c.id, t.id, t.name);
                }
            }
        }
        assert!(types_of("word").is_empty());
    }

    #[test]
    fn a_write_names_known_types_once_and_is_refused_by_its_first_bad_entry() {
        let check = |v: Value| {
            let mut p = json!({ SETTING_KEY: v });
            check_update(&mut p, &TypesOff::default()).map(|()| p[SETTING_KEY].clone())
        };
        assert_eq!(check(json!({"text": ["code", "tables", "code"], "cad": []})), Ok(json!({"text": ["tables", "code"], "cad": []})));
        assert_eq!(
            check(json!({"word": ["docx"]})).expect_err("core"),
            "multiplayerTypesOff.word: no such core (markdown, text, any-file, board, slides, timeline, fab, blend, cad)"
        );
        assert_eq!(
            check(json!({"text": ["tables", "json"]})).expect_err("type"),
            "multiplayerTypesOff.text: no such file type: \"json\" (plain, tables, web, data, code, other)"
        );
        let err = check(json!({"board": []})).expect_err("the Board has no types");
        assert!(err.starts_with("multiplayerTypesOff.board has no file types to switch"), "{err}");
        // A type is its core's: the same id elsewhere is unknown.
        assert!(check(json!({"any-file": ["tables"]})).is_err());
        for bad in [json!(null), json!(true), json!(["text"]), json!({"text": "tables"}), json!({"text": null}), json!({"text": [1]}), json!({"text": {"tables": true}})] {
            assert!(check(bad.clone()).is_err(), "{bad}");
        }
        let err = check(json!({"text": vec!["tables"; MAX_LIST + 1]})).expect_err("size");
        assert_eq!(err, "multiplayerTypesOff.text has 65 entries; at most 64");
        let err = check(json!({ "x".repeat(100_000): [] })).expect_err("long name");
        assert!(err.len() < 300, "a refusal stays short: {}", err.len());
        let mut other = json!({"defaultAgent": "codex"});
        check_update(&mut other, &TypesOff::default()).expect("not in the write");
        assert_eq!(other, json!({"defaultAgent": "codex"}));
    }

    /// Empty on a fresh server and on an updated one; a write replaces the
    /// lists it names and leaves the other cores' and `multiplayerCores`;
    /// a refused write leaves the file as it was; reset empties it.
    #[test]
    fn the_setting_is_empty_until_written_and_merges_per_core() {
        crate::test_env::with_temp_home(|_| {
            assert!(AppSettings::default().multiplayer_types_off.is_empty());
            write_stored(&json!({"multiplayerCores": {"text": true, "any-file": false}}));
            assert!(load().multiplayer_types_off.is_empty(), "an older file: nothing off");
            update(json!({ SETTING_KEY: {"text": ["tables", "code"]} })).expect("write");
            let s = update(json!({ SETTING_KEY: {"any-file": ["pdf"]} })).expect("write");
            assert_eq!(s.multiplayer_types_off, off(json!({"text": ["tables", "code"], "any-file": ["pdf"]})));
            let s = update(json!({ SETTING_KEY: {"text": ["web"]} })).expect("write");
            assert_eq!(s.multiplayer_types_off.off_in("text"), ["web"], "a list replaces its core's");
            assert_eq!(stored()["multiplayerCores"], json!({"text": true, "any-file": false}), "the cores' switches stay");
            let before = stored();
            update(json!({ SETTING_KEY: {"text": ["nope"]}, "defaultAgent": "codex" })).expect_err("unknown type");
            assert_eq!(stored(), before, "a refused write writes nothing");
            assert!(reset().expect("reset").multiplayer_types_off.is_empty());
        });
    }

    /// Back to a version without the key and forward again. Such a version
    /// reads the file with the same `load` (a key it has no field for is
    /// passed over: shown here with a key this version has no field for) and
    /// drops the key when it saves. `multiplayerCores` stays both ways; the
    /// types are all on again, never a broken file.
    #[test]
    fn an_older_version_and_back_keeps_the_cores() {
        crate::test_env::with_temp_home(|_| {
            write_stored(&json!({"multiplayerCores": {"text": true, "cad": false}, "aLaterVersionsKey": {"text": ["tables"]}, "defaultAgent": "codex"}));
            let s = load();
            assert_eq!(s.default_agent, "codex", "the unknown key broke nothing");
            save(&s).expect("save");
            let after = stored();
            assert!(after.get("aLaterVersionsKey").is_none(), "what an older version leaves");
            assert_eq!(after["multiplayerCores"], json!({"text": true, "cad": false}));
            // Forward: that file, without our key, in this version.
            let mut older = after;
            older.as_object_mut().expect("object").remove(SETTING_KEY);
            write_stored(&older);
            let s = load();
            assert!(s.multiplayer_types_off.is_empty());
            assert!(docs_cores::is_on(&s.multiplayer_cores, "text") && !docs_cores::is_on(&s.multiplayer_cores, "cad"));
        });
    }

    /// A newer version's file: its unknown cores, types and shapes count for
    /// nothing here, stay through writes of this version (also one of the
    /// same core), and are there for the newer version afterwards.
    #[test]
    fn a_newer_versions_entries_count_for_nothing_and_stay() {
        crate::test_env::with_temp_home(|_| {
            write_stored(&json!({
                "multiplayerCores": {"text": true},
                "defaultAgent": "codex",
                SETTING_KEY: {"word": ["docx"], "text": ["tables", "poems", {"id": "later"}], "cad": {"off": "all"}},
            }));
            let s = load();
            assert_eq!(s.default_agent, "codex", "the other settings are read");
            assert_eq!(s.multiplayer_types_off.off_in("text"), ["tables"]);
            assert!(!s.multiplayer_types_off.is_off("text", "poems") && !s.multiplayer_types_off.is_off("word", "docx"));
            assert!(s.multiplayer_types_off.off_in("cad").is_empty());
            update(json!({"defaultAgent": "claude"})).expect("another setting");
            update(json!({ SETTING_KEY: {"text": ["code"]} })).expect("the same core");
            update(json!({ SETTING_KEY: {"any-file": ["pdf"]} })).expect("another core");
            assert_eq!(
                stored()[SETTING_KEY],
                json!({"word": ["docx"], "text": ["code", "poems", {"id": "later"}], "cad": {"off": "all"}, "any-file": ["pdf"]})
            );
            assert_eq!(stored()["multiplayerCores"], json!({"text": true}));
            // What an earlier build let be stored for the Board stays, unused.
            write_stored(&json!({ SETTING_KEY: {"board": ["board"]} }));
            assert!(!load().multiplayer_types_off.is_off("board", "board"));
            update(json!({ SETTING_KEY: {"text": ["web"]} })).expect("write");
            assert_eq!(stored()[SETTING_KEY], json!({"board": ["board"], "text": ["web"]}));
            // A value that is no object at all: nothing off, nothing else lost.
            for junk in [json!("text"), json!(null), json!(["text"]), json!(7)] {
                write_stored(&json!({"multiplayerCores": {"text": true}, "defaultAgent": "codex", SETTING_KEY: junk}));
                let s = load();
                assert!(s.multiplayer_types_off.is_empty(), "{junk}");
                assert_eq!(s.default_agent, "codex", "{junk}");
                assert!(docs_cores::is_on(&s.multiplayer_cores, "text"), "{junk}");
            }
        });
    }
}
