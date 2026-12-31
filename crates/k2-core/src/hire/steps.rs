//! Per-workspace hire steps, shared by converge (`/v1/w`, `k2 agent hire`)
//! and create (the recipe). Each returns whether it changed anything, so a
//! converge re-run reports `changed: false`.

use std::path::Path;

use super::recipe::{HeartbeatIn, InlineLayer, SkillIn, WikiNote};
use super::HireError;
use crate::workspace::context_layers::{self, ContextError};

/// How the ROLE.md is made when the workspace has none yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersonaSource {
    /// The default scaffold for the role.
    Default,
    /// A ROLE.md body (frontmatter is generated).
    Body(String),
    /// A whole ROLE.md file as given (`k2 agent hire --persona <file>` and
    /// the CLI's template file, frontmatter included).
    Raw(String),
    /// The words of a whole file ([`role_words`]); `kind`: its `type:`.
    Words { kind: Option<String>, body: String },
}

/// What a role file says in words.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoleWords {
    pub name: Option<String>,
    pub role: Option<String>,
    pub kind: Option<String>,
    pub body: String,
    /// The other settings the file had: left out.
    pub left_out: Vec<String>,
}

/// The settings of a role file that start, allow or set something.
const NOT_WORDS: &[&str] = &["launch", "hooks", "env", "command", "args", "permissions", "mcp", "mcpServers", "mcp_servers"];

/// The words of a whole ROLE.md: the text below its settings, and of the
/// settings only `name` (or `display_name`), `role` and `type`, one line each.
/// One of [`NOT_WORDS`] is refused by its name: only an Owner or Admin gives
/// those. Any other (`description`) is left out, and named in the answer.
pub fn role_words(raw: &str) -> Result<RoleWords, HireError> {
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let Some(settings) = crate::workspace::launch_profile::extract_frontmatter(raw) else {
        return Ok(RoleWords { body: raw.to_string(), ..Default::default() });
    };
    let bad = |what: String| HireError::new(403, "role_words_only", format!("a Member login gives a new agent its role in words: {what}. Take it out of the file, or ask an Owner or Admin to hire this agent"));
    let read: Option<std::collections::BTreeMap<String, serde_yaml::Value>> =
        serde_yaml::from_str(settings).map_err(|e| bad(format!("the settings at the top of the file can't be read ({e})")))?;
    let mut out = RoleWords::default();
    for (key, value) in read.unwrap_or_default() {
        let place = match key.as_str() {
            "name" | "display_name" => &mut out.name,
            "role" => &mut out.role,
            "type" => &mut out.kind,
            k if NOT_WORDS.iter().any(|n| n.eq_ignore_ascii_case(k)) => return Err(bad(format!("the setting `{key}` isn't taken"))),
            _ => {
                out.left_out.push(key.chars().filter(|c| !c.is_control()).take(40).collect());
                continue;
            }
        };
        let text = match &value {
            serde_yaml::Value::Null => continue,
            serde_yaml::Value::String(s) => s.trim().to_string(),
            serde_yaml::Value::Number(n) => n.to_string(),
            serde_yaml::Value::Bool(b) => b.to_string(),
            _ => return Err(bad(format!("the setting `{key}` isn't one line of text"))),
        };
        crate::workspace::agent::one_line(&key, &text).map_err(HireError::usage)?;
        *place = Some(text).filter(|t| !t.is_empty());
    }
    if let Some(name) = out.name.as_deref() {
        crate::workspace::display::validate_display_name(name).map_err(HireError::usage)?;
    }
    // Below the line that closes the settings.
    let below = &raw[settings.as_ptr() as usize - raw.as_ptr() as usize + settings.len()..];
    out.body = below.trim_start_matches('\n').split_once('\n').map(|(_, text)| text.trim_start_matches(['\r', '\n']).to_string()).unwrap_or_default();
    Ok(out)
}

pub(crate) fn ctx_err(e: ContextError) -> HireError {
    let status = match &e {
        ContextError::NotFound(_) => 404,
        ContextError::DuplicateLayer(_) => 409,
        ContextError::Db(_) => 500,
        _ => 400,
    };
    HireError::new(status, e.code(), e.hint().to_string())
}

/// The technical agent name (persona frontmatter `name:`): the folder name
/// with anything but `[A-Za-z0-9_-]` turned into `-`.
pub fn technical_agent_name(path: &str) -> String {
    let base = Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "workspace".into());
    let s: String = base
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    if s.is_empty() {
        "agent".into()
    } else {
        s
    }
}

/// Write the persona if the workspace has none. Never replaces one (that
/// is `k2 agent set --persona`'s job, with backups).
pub fn ensure_persona(path: &str, role: Option<&str>, source: &PersonaSource) -> Result<bool, HireError> {
    let dir = crate::workspace::agent_identity::workspace_agent_path(path);
    if crate::workspace::agent_identity::persona_present_in(&dir) {
        return Ok(false);
    }
    let agent_name = technical_agent_name(path);
    let (role_s, agent_type, prompt) = match source {
        PersonaSource::Body(b) => (role.unwrap_or("custom").to_string(), None, Some(b.clone())),
        PersonaSource::Words { kind, body } => (role.unwrap_or("custom").to_string(), kind.clone(), Some(body.clone())),
        PersonaSource::Raw(_) | PersonaSource::Default => {
            (role.map(str::to_string).unwrap_or_else(|| agent_name.clone()), None, None)
        }
    };
    crate::workspace::agent::create(path.to_string(), agent_name.clone(), role_s, prompt, agent_type)
        .map_err(|e| HireError::internal(format!("persona: {e}")))?;
    if let PersonaSource::Raw(content) = source {
        crate::workspace::agent_editor::k2_agents_save_agent_md(path.to_string(), agent_name, content.clone())
            .map_err(|e| HireError::internal(format!("persona write: {e}")))?;
    }
    Ok(true)
}

pub fn set_display_name(path: &str, name: &str) -> Result<bool, HireError> {
    let name = name.trim();
    if name.is_empty() || crate::workspace::display::agent_display_name(path) == name {
        return Ok(false);
    }
    crate::workspace::display::set_agent_display_name(path, name).map_err(HireError::usage)?;
    Ok(true)
}

/// A hire's `preset` must name a preset that exists: its id, the first
/// word of its command (`claude`, `codex`), or its label (`Cursor Agent`),
/// matched in full and ignoring case. Anything else is refused (400
/// `usage`) before anything is written. Disabled presets count: they exist.
///
/// Returns the value to save as `default_agent`: an id or a command word as
/// given (the two ways the launch resolver reads it), a label as its
/// preset's id (the resolver doesn't read labels). A label two presets
/// share is refused with their ids.
pub fn check_preset(value: Option<&str>) -> Result<Option<String>, HireError> {
    let Some(v) = value.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let presets = {
        let db = crate::db::shared();
        let conn = db.lock();
        crate::db::schema::AgentPreset::list(&conn).map_err(|e| HireError::internal(format!("read presets: {e}")))?
    };
    if presets.iter().any(|p| p.id == v || p.command.split_whitespace().next() == Some(v)) {
        return Ok(Some(v.to_string()));
    }
    let by_label: Vec<&str> = presets.iter().filter(|p| p.label.trim().eq_ignore_ascii_case(v)).map(|p| p.id.as_str()).collect();
    match by_label.as_slice() {
        [id] => return Ok(Some((*id).to_string())),
        [] => {}
        ids => return Err(HireError::usage(format!("preset {v} is the label of more than one preset; pass one of their ids: {}", ids.join(", ")))),
    }
    // Name the fix: the server's presets, as `k2 preset list` orders
    // them, each by its command word and its id.
    let choices: Vec<String> = presets
        .iter()
        .map(|p| match p.command.split_whitespace().next() {
            Some(word) => format!("{word} ({})", p.id),
            None => p.id.clone(),
        })
        .collect();
    let choices = if choices.is_empty() { "none (add one: `{cli} preset add`)".replace("{cli}", crate::brand::CLI_NAME) } else { choices.join(", ") };
    Err(HireError::usage(format!("preset {v} no longer exists on this server; pick one of: {choices}")))
}

pub fn set_color(path: &str, color: &str) -> Result<bool, HireError> {
    let color = color.trim().to_ascii_lowercase();
    if !super::recipe::color_ok(&color) {
        return Err(HireError::usage("color: a hex color like #4f46e5"));
    }
    let db = crate::db::shared();
    let conn = db.lock();
    let n = conn
        .execute(
            "UPDATE projects SET color = ?1 WHERE path = ?2 AND COALESCE(color, '') != ?1",
            rusqlite::params![color, path],
        )
        .map_err(|e| HireError::internal(format!("color: {e}")))?;
    Ok(n > 0)
}

/// `default_agent` / `default_model` / `db_agent_access` (the settings
/// allowlist validates the field).
pub fn set_setting(path: &str, field: &str, value: &str) -> Result<bool, HireError> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(false);
    }
    let current = current_setting(path, field);
    if current.as_deref() == Some(value) {
        return Ok(false);
    }
    crate::workspace::settings::update_project_setting(path, field, value).map_err(HireError::usage)?;
    Ok(true)
}

pub(crate) fn current_setting(path: &str, field: &str) -> Option<String> {
    if field == "db_agent_access" {
        return Some(crate::workspace::settings::db_agent_access_for_path(path));
    }
    let col = match field {
        "default_agent" => "default_agent",
        "default_model" => "default_model",
        _ => return None,
    };
    let db = crate::db::shared();
    let conn = db.lock();
    conn.query_row(
        &format!("SELECT {col} FROM projects WHERE path = ?1"),
        rusqlite::params![path],
        |r| r.get::<_, Option<String>>(0),
    )
    .ok()
    .flatten()
}

/// A hire's wiki notes. `caller` an API key: a linked wiki takes them only
/// at its owner-approved location ([`crate::wiki::NoteWriter::ApiKey`]).
pub fn write_wiki_notes(path: &str, notes: &[WikiNote], caller: &super::HireCaller) -> Result<Vec<serde_json::Value>, HireError> {
    let writer = match caller {
        super::HireCaller::ApiKey { .. } => crate::wiki::NoteWriter::ApiKey,
        _ => crate::wiki::NoteWriter::Workspace,
    };
    let mut out = Vec::new();
    for n in notes {
        let rel = crate::wiki::write_note_as(Path::new(path), &n.id, &n.body, writer).map_err(HireError::usage)?;
        out.push(serde_json::json!({ "id": n.id, "path": rel }));
    }
    Ok(out)
}

pub fn add_context(path: &str, ids: &[String]) -> Result<bool, HireError> {
    let mut changed = false;
    for id in ids {
        let id = id.trim();
        if id.is_empty() {
            return Err(HireError::usage("context catalog id must not be empty"));
        }
        match context_layers::add_layer(path, None, Some(id), None) {
            Ok(_) => changed = true,
            Err(ContextError::DuplicateLayer(_)) => {}
            Err(e) => return Err(ctx_err(e)),
        }
    }
    Ok(changed)
}

pub fn sanitize_layer_label(label: &str) -> Result<String, String> {
    let t = label.trim();
    if t.is_empty() {
        return Err("missing layer label".into());
    }
    if !t.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-') {
        return Err("layer label must match [a-zA-Z0-9._-]+ (no spaces or other punctuation)".into());
    }
    Ok(t.to_string())
}

/// Write `.k2/context/<label>.md` then stack it. Returns whether the stack grew.
pub fn add_inline_layer(path: &str, label: &str, markdown: &str) -> Result<bool, HireError> {
    let safe = sanitize_layer_label(label).map_err(HireError::usage)?;
    let rel = format!(".k2/context/{safe}.md");
    let dest = Path::new(path).join(&rel);
    // The workspace's own file: written only in the workspace, folders too.
    crate::workspace::own_file::write(path, &dest, markdown).map_err(HireError::usage)?;
    match context_layers::add_layer(path, Some(&rel), None, Some(&safe)) {
        Ok(_) => Ok(true),
        Err(ContextError::DuplicateLayer(_)) => Ok(false),
        Err(e) => Err(ctx_err(e)),
    }
}

pub fn add_inline_layers(path: &str, layers: &[InlineLayer]) -> Result<bool, HireError> {
    let mut changed = false;
    for l in layers {
        changed |= add_inline_layer(path, &l.label, &l.markdown)?;
    }
    Ok(changed)
}

/// Create each skill and write its SKILL.md text.
pub fn write_skills(path: &str, skills: &[SkillIn]) -> Result<Vec<String>, HireError> {
    let mut out = Vec::new();
    for sk in skills {
        crate::skills::crud::create(path, &sk.name, None).map_err(HireError::usage)?;
        crate::skills::crud::write_skill_md(path, &sk.name, &sk.body)
            .map_err(|e| HireError::internal(format!("skill {}: {e}", sk.name)))?;
        out.push(sk.name.clone());
    }
    Ok(out)
}

pub fn add_heartbeats(path: &str, hbs: &[HeartbeatIn]) -> Result<Vec<String>, HireError> {
    let mut out = Vec::new();
    for hb in hbs {
        crate::heartbeats::k2_heartbeat_add_with_instructions(
            path.to_string(),
            hb.name.clone(),
            hb.frequency.clone(),
            super::recipe::heartbeat_spec_json(hb),
            hb.instructions.clone(),
        )
        .map_err(|e| HireError::usage(format!("heartbeat {}: {e}", hb.name)))?;
        out.push(hb.name.clone());
    }
    Ok(out)
}
