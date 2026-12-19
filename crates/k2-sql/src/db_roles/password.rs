//! A login's password: made here, kept in the workspace's vault as the whole
//! connection URL, sent to Postgres only as its SCRAM verifier. K2 keeps the
//! verifier in its own engine vault; the password is nowhere else, and no
//! answer or error holds either.

use super::{record::Role, sql, StepError};
use crate::ops::DbRow;
use crate::secrets::SecretStore;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_vault::{Actor, Delivery, Kind, LocalVault, Namespace, PutMode, PutRequest, Requester, Scope, SecretBytes, SecretStatus, SecretStore as _, Selector, Use};
use std::sync::Arc;

/// What marks a vault entry as this role's: K2 overwrites no other.
fn origin(database_id: &str, name: &str) -> String {
    format!("system:db-role:{database_id}:{name}")
}

fn vault() -> Result<Arc<LocalVault>, StepError> {
    crate::host::get()
        .vault_get()
        .map_err(|(_, hint)| StepError::failed("vault_not_open", format!("The vault isn't open, so there's nowhere to keep the password: {hint}")))
}

fn vault_failed(what: &str, e: k2_vault::VaultError) -> StepError {
    StepError::failed("vault", format!("The vault couldn't {what}: {} ({}). Nothing was changed.", e.hint, e.code))
}

fn selector(project_id: &str, name: &str) -> Selector {
    Selector::user(Scope::workspace(project_id), name)
}

/// One role at a time looks whether an entry is free and writes it: two
/// databases of a workspace may ask for the same name at once, each under
/// its own database's lock.
fn entries() -> std::sync::MutexGuard<'static, ()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// The vault entry a login's URL goes to: the one asked for, the one it has,
/// or `<ROLE>_DATABASE_URL`.
pub fn entry_name(asked: Option<&str>, role: &Role) -> Result<String, StepError> {
    let name = asked.map(str::to_string).or_else(|| role.vault_name.clone()).unwrap_or_else(|| super::names::vault_name(&role.name));
    if k2_vault::model::validate_name(&name, true).is_err() || k2_vault::delivery::validate_env_name(&name).is_err() {
        return Err(StepError::usage(
            "usage",
            format!("{name} can't be the vault entry's name: a command reads it as an environment variable, so it is A-Z, 0-9 and _ and none the system uses (LD_…, PATH). Add --vault <NAME>, such as MY_{name}."),
        ));
    }
    Ok(name)
}

/// A new password put in the vault, before Postgres knows it.
/// [`Kept::undo`] puts the old one back when Postgres refuses.
pub struct Kept {
    vault: Arc<LocalVault>,
    at: Selector,
    old: Option<SecretBytes>,
    /// It was disabled, or not there.
    was_off: bool,
    pub name: String,
    pub verifier: String,
    pub verifier_ref: String,
}

/// Is the entry there, and the one K2 made for this role?
fn is_ours(vault: &LocalVault, project_id: &str, name: &str, database_id: &str, role: &str) -> bool {
    vault.meta(&selector(project_id, name), &Actor::Owner).is_ok_and(|m| m.origin == origin(database_id, role))
}

/// Write the URL. `there`: our own entry gets a new version. Else it is made,
/// and that fails when a person has made one of the name since we looked.
fn put(vault: &LocalVault, project_id: &str, name: &str, row: &DbRow, role: &Role, url: &[u8], there: bool) -> Result<(), k2_vault::VaultError> {
    let mut r = PutRequest::new(Namespace::User, Scope::workspace(project_id), name, Kind::Dsn);
    // Not in every session's environment: only `db run --role` and what it
    // was granted to get it. A grant may hand it over as env.
    r.default_delivery = Some(Delivery::None);
    r.delivery_ceiling = Some(Delivery::Env);
    r.origin = origin(&row.id, &role.name);
    r.description = format!("the login {} of database {} ({CLI_NAME} db run --role {} -- <command>)", role.name, row.name, role.name);
    r.mode = if there { PutMode::Rotate } else { PutMode::Create };
    r.human_given_override = Some(false);
    vault.put(r, SecretBytes::from_slice(url), &Actor::System("db".into())).map(|_| ())
}

/// Can `name` hold this role's URL? Only an entry that isn't there (`None`),
/// or one K2 made for this same role: its version.
pub fn check_entry(project_id: &str, name: &str, row: &DbRow, role: &Role) -> Result<Option<u64>, StepError> {
    match vault()?.meta(&selector(project_id, name), &Actor::Owner) {
        Err(e) if e.status == 404 => Ok(None),
        Err(e) => Err(vault_failed("be read", e)),
        Ok(m) if m.origin == origin(&row.id, &role.name) && m.status != SecretStatus::Destroyed => Ok(Some(u64::from(m.latest_version))),
        Ok(_) => Err(name_taken(name)),
    }
}

fn name_taken(name: &str) -> StepError {
    StepError::refused("vault_name_taken", format!("Your vault already has {name}, and {PRODUCT_NAME} didn't make it for this role. Add --vault <other name>."))
}

/// Is the entry's value the very next one after `was` (`None`: it wasn't
/// there)? A step writes down what it found, so a cut-off one can be told:
/// it got as far as the new password, and that wasn't taken back since.
pub fn next_after(project_id: &str, name: &str, database_id: &str, role: &str, was: Option<u64>) -> Result<bool, StepError> {
    match vault()?.meta(&selector(project_id, name), &Actor::Owner) {
        Err(e) if e.status == 404 => Ok(false),
        Err(e) => Err(vault_failed("be read", e)),
        Ok(m) => Ok(m.origin == origin(database_id, role) && u64::from(m.latest_version) == was.unwrap_or(0) + 1),
    }
}

/// Make a password for `role` and keep it: the URL in the workspace's vault,
/// the verifier in K2's own. Postgres comes after.
pub fn make(secrets: &dyn SecretStore, project_id: &str, name: &str, row: &DbRow, role: &Role) -> Result<Kept, StepError> {
    let _turn = entries();
    let there = check_entry(project_id, name, row, role)?.is_some();
    let v = vault()?;
    let at = selector(project_id, name);
    let was_off = !matches!(v.meta(&at, &Actor::Owner), Ok(m) if m.status == SecretStatus::Active);
    let old = if was_off { None } else { Some(read(&v, &at)?) };
    let password = crate::secrets::generate_secret().map_err(|e| StepError::failed("internal", format!("No password could be made: {e}")))?;
    let url = crate::ops::role_login_url(row, &role.pg_role, &password)?;
    let verifier = sql::verifier(&password);
    let verifier_ref = secrets.store("role", &verifier).map_err(|e| StepError::failed("vault", format!("{PRODUCT_NAME} couldn't keep the login's verifier: {e}. Nothing was changed.")))?;
    let mut kept = Kept { vault: v, at, old, was_off, name: name.to_string(), verifier, verifier_ref };
    // A disabled entry takes a value again only once it is on.
    if there {
        let _ = kept.vault.enable(&kept.at, &Actor::Owner);
    }
    if let Err(e) = put(&kept.vault, project_id, name, row, role, url.as_bytes(), there) {
        kept.put_back(secrets, project_id, row, role);
        return Err(if e.code == "secret_exists" { name_taken(name) } else { vault_failed("keep the new password", e) });
    }
    Ok(kept)
}

impl Kept {
    /// Postgres still has the old password (or no login at all): so has the
    /// vault again.
    pub fn undo(&mut self, secrets: &dyn SecretStore, project_id: &str, row: &DbRow, role: &Role) {
        let _turn = entries();
        self.put_back(secrets, project_id, row, role);
    }

    fn put_back(&mut self, secrets: &dyn SecretStore, project_id: &str, row: &DbRow, role: &Role) {
        // Only our own: a person's of the same name stays as it is.
        let ours = is_ours(&self.vault, project_id, &self.name, &row.id, &role.name);
        let back = match &self.old {
            _ if !ours => Ok(()),
            Some(url) => put(&self.vault, project_id, &self.name, row, role, url.expose(), true),
            None if self.was_off => match self.vault.disable(&self.at, &Actor::Owner) {
                Err(e) if e.status == 404 => Ok(()),
                r => r,
            },
            None => Ok(()),
        };
        if let Err(e) = back {
            eprintln!("[db] {}: the vault entry of role {} didn't go back: {} ({})", row.name, role.name, e.hint, e.code);
        }
        forget_verifier(secrets, Some(&self.verifier_ref));
    }
}

pub fn forget_verifier(secrets: &dyn SecretStore, sref: Option<&str>) {
    if let Some(r) = sref {
        if let Err(e) = secrets.delete(r) {
            eprintln!("[db] an old login verifier wasn't removed: {e}");
        }
    }
}

/// The entry of `role`, when it is on and still the one K2 made for it. A
/// value someone else put under the name may lead to another database.
fn own_entry(v: &LocalVault, project_id: &str, role: &Role) -> Result<k2_vault::SecretMeta, StepError> {
    let name = role.vault_name.as_deref().ok_or_else(|| no_password(role))?;
    match v.meta(&selector(project_id, name), &Actor::Owner) {
        Ok(m) if m.origin == origin(&role.database_id, &role.name) && m.status == SecretStatus::Active => Ok(m),
        Ok(_) => Err(no_password(role)),
        Err(e) if e.status == 404 => Err(no_password(role)),
        Err(e) => Err(StepError::failed("vault", format!("The vault couldn't be read: {} ({}).", e.hint, e.code))),
    }
}

/// `k2v://…`: how a `.env` file or a service names the entry.
pub fn reference(project_id: &str, role: &Role) -> Result<String, StepError> {
    let meta = own_entry(&*vault()?, project_id, role)?;
    let entry = &meta.name;
    crate::host::display_vault_ref(&meta).ok_or_else(|| StepError::failed("vault", format!("{entry} has no reference")))
}

/// A login that is off or gone: its entry is disabled, so nothing reads a
/// URL that can't work. A later login of the same role turns it on again.
pub fn turn_off(project_id: &str, row: &DbRow, role: &Role) -> Result<(), StepError> {
    let Some(name) = role.vault_name.as_deref() else { return Ok(()) };
    let (v, at) = (vault()?, selector(project_id, name));
    match v.meta(&at, &Actor::Owner) {
        Ok(m) if m.origin == origin(&row.id, &role.name) && m.status == SecretStatus::Active => {
            v.disable(&at, &Actor::Owner).map_err(|e| StepError::failed("vault", format!("The vault entry {name} couldn't be turned off: {} ({}).", e.hint, e.code)))
        }
        Err(e) if e.status != 404 => Err(StepError::failed("vault", format!("The vault entry {name} couldn't be read: {} ({}).", e.hint, e.code))),
        _ => Ok(()),
    }
}

fn read(v: &LocalVault, at: &Selector) -> Result<SecretBytes, StepError> {
    v.resolve(at, Use::System, &Requester::System("db".into())).map(|r| r.value).map_err(|e| vault_failed("be read", e))
}

/// A database that went to another cluster has another port: the URLs of its
/// logins follow. Answers each entry that has a new address now (`Ok`), and
/// each whose address couldn't be checked, with why; nothing for one that is
/// right. The next start looks again.
pub fn follow_port(database_id: &str) -> Vec<Result<String, String>> {
    let found = || -> Result<(DbRow, Vec<Role>), StepError> { Ok((crate::ops::row_by_id(database_id)?, super::record::roles(database_id)?)) };
    let (row, roles) = match found() {
        Ok(f) => f,
        Err(e) => return vec![Err(format!("the addresses of its logins: {}", e.hint))],
    };
    let follow = |role: &Role| -> Result<Option<String>, StepError> {
        let Some(name) = role.vault_name.as_deref() else { return Ok(None) };
        let _turn = entries();
        let (v, at) = (vault()?, selector(&row.project_id, name));
        own_entry(&v, &row.project_id, role)?;
        let have = read(&v, &at)?;
        let have = std::str::from_utf8(have.expose()).map_err(|_| no_password(role))?;
        let want = crate::ops::role_login_url(&row, &role.pg_role, password_in(have).ok_or_else(|| no_password(role))?)?;
        if want == have {
            return Ok(None);
        }
        put(&v, &row.project_id, name, &row, role, want.as_bytes(), true).map_err(|e| vault_failed("keep the new address", e))?;
        Ok(Some(name.to_string()))
    };
    let done: Vec<Result<String, String>> = roles
        .iter()
        .filter(|r| r.login)
        .filter_map(|role| follow(role).map_err(|e| format!("{}: {}", role.vault_name.as_deref().unwrap_or(&role.name), e.hint)).transpose())
        .collect();
    for e in done.iter().filter_map(|r| r.as_ref().err()) {
        eprintln!("[db] {}: the address of a login wasn't checked: {e}", row.name);
    }
    done
}

/// The password in a URL K2 made (`…://role:password@host…`).
fn password_in(url: &str) -> Option<&str> {
    let (_, rest) = url.split_once("://")?;
    let (creds, _) = rest.split_once('@')?;
    creds.split_once(':').map(|(_, p)| p).filter(|p| !p.is_empty())
}

/// The login's password now, from the vault. For `db run --role` and the
/// settling of a step K2 lost sight of; never for an answer people read.
/// `no_password`: the vault has none of K2's for it. Any other failure: the
/// vault couldn't say.
pub fn current(project_id: &str, role: &Role) -> Result<String, StepError> {
    let v = vault()?;
    let meta = own_entry(&v, project_id, role)?;
    let value = read(&v, &selector(project_id, &meta.name))?;
    let url = std::str::from_utf8(value.expose()).map_err(|_| no_password(role))?;
    password_in(url).map(str::to_string).ok_or_else(|| no_password(role))
}

fn no_password(role: &Role) -> StepError {
    StepError::refused("no_password", format!("Your vault has no password that {PRODUCT_NAME} made for {}{}. Make a new one: {CLI_NAME} db role password {}.", role.name, role.vault_name.as_deref().map(|n| format!(" under {n}")).unwrap_or_default(), role.name))
}

/// Who else was handed the login's URL, as far as K2 knows: every grant on
/// its vault entry, in words an agent can act on.
pub fn holders(project_id: &str, role: &Role) -> Result<Vec<(String, String)>, StepError> {
    use k2_vault::ConsumerKind as K;
    let Some(name) = role.vault_name.as_deref() else { return Ok(Vec::new()) };
    let grants = match vault()?.grants(&selector(project_id, name), &Actor::Owner) {
        Ok(g) => g,
        Err(e) if e.status == 404 => return Ok(Vec::new()),
        Err(e) => return Err(vault_failed("say who has the old password", e)),
    };
    let label = |sql: &str, id: &str| -> Option<String> {
        use rusqlite::OptionalExtension as _;
        super::record::with(|c| c.query_row(sql, [id], |r| r.get::<_, String>(0)).optional()).ok().flatten()
    };
    let mut out: Vec<(String, String)> = grants
        .iter()
        .map(|g| {
            let id = g.consumer.id.as_str();
            match g.consumer.kind {
                K::PublishedService | K::App => ("app", label("SELECT app_id FROM apps WHERE service_id = ?1", id).unwrap_or_else(|| id.to_string())),
                K::Job => {
                    let job = id.rsplit('/').next().unwrap_or(id);
                    ("job", label("SELECT name FROM jobs WHERE id = ?1", job).unwrap_or_else(|| job.to_string()))
                }
                K::Workspace if id == "*" => ("workspace", "every workspace".to_string()),
                K::Workspace => ("workspace", label("SELECT name FROM projects WHERE id = ?1", id).unwrap_or_else(|| id.to_string())),
                K::Compute => ("compute job", id.split('/').next_back().map(|n| if n == "*" { "any of your nodes" } else { n }).unwrap_or(id).to_string()),
                K::Session => ("session", id.to_string()),
                _ => ("other", id.to_string()),
            }
        })
        .map(|(k, n)| (k.to_string(), n))
        .collect();
    out.sort();
    out.dedup();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_password_is_read_out_of_the_url_k2_made() {
        assert_eq!(password_in("postgresql://jobs__loader:ab12@127.0.0.1:5432/jobs"), Some("ab12"));
        assert_eq!(password_in("postgresql://jobs__loader@127.0.0.1:5432/jobs"), None);
        assert_eq!(password_in("nonsense"), None);
    }
}
