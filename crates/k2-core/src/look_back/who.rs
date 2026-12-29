//! Whose look back it is, and which rows are theirs.
//!
//! - A login is its own person: rows the daemon stamped with its name, from
//!   the day the login was made (a name used again never inherits the earlier
//!   person's rows).
//! - The owner's connection (the owner token) names no person. Two cases:
//!   1. **No login exists and none ever did** ([`Person::only`]): it is the one
//!      person of this server. [`super::gather`] takes that back when any row
//!      names somebody, or when anything couldn't be read.
//!   2. **Exactly one login is linked to it**: that is the person's own word
//!      that this connection is them, and what was written in the message box
//!      over it counts for that login, from [`Person::computer`] on. Nothing
//!      else under it does: agents and scripts fall back to it too, and their
//!      rows look like a person's anywhere but in the message box.
//! - Otherwise the answer says so ([`NOT_LINKED`]) and counts nothing. One
//!   login that isn't linked is somebody else than who sits at the computer.

use crate::connect_users::{login_facts, LoginFact};
use crate::notify_prefs::People;

/// Who asks, from the credential only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asker {
    OwnerToken,
    Login(String),
}

/// The key of whoever holds the owner token when it is no login.
pub const OWNER_KEY: &str = "owner";
/// [`Person::word`] when nobody can say whose the owner token is.
pub const NOT_LINKED: &str = "not_linked";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    /// [`LoginFact::key`], or [`OWNER_KEY`].
    pub key: String,
    /// The login's name, lower case. None: the owner token alone.
    pub login: Option<String>,
    /// Unix seconds: the login was made. Nothing from before it counts.
    pub since: i64,
    /// No login exists and none was ever removed.
    pub only: bool,
    /// The owner's connection is this login, for rows from this moment on.
    pub computer: Option<i64>,
}

impl LoginFact {
    /// What a login is kept under: its id (a removed login's id is never given
    /// out again), or its name while it has none.
    pub fn key(&self) -> String {
        if self.id.is_empty() { format!("login:{}", self.username) } else { self.id.clone() }
    }
}

/// The person behind `asker`. `Ok(None)`: a login that isn't there any more.
pub fn person(asker: &Asker) -> Result<Option<Person>, String> {
    let (logins, removed) = login_facts()?;
    let people = people()?;
    Ok(decide(asker, &logins, removed, |name| people.is_linked(name), super::link::since))
}

/// The one login linked to the owner's connection, by its key; `Err(())`:
/// several are.
pub(super) fn sole_linked() -> Result<Result<Option<String>, ()>, String> {
    let (logins, _) = login_facts()?;
    let people = people()?;
    let mut linked = logins.iter().filter(|l| !l.disabled && people.is_linked(&l.username));
    let first = linked.next().map(LoginFact::key);
    Ok(if linked.next().is_some() { Err(()) } else { Ok(first) })
}

/// Settings nobody can read must not pass for "nobody is linked".
fn people() -> Result<People, String> {
    let settings = crate::app_settings::load_surely(&["ownerAccounts"]).map_err(|_| "the settings can't be read".to_string())?;
    Ok(People { users: crate::connect_users::list_users()?, linked: settings.owner_accounts })
}

fn decide(
    asker: &Asker,
    logins: &[LoginFact],
    removed: usize,
    linked: impl Fn(&str) -> bool,
    linked_since: impl Fn(&str) -> Option<i64>,
) -> Option<Person> {
    let own: Vec<&LoginFact> = logins.iter().filter(|l| !l.disabled && linked(&l.username)).collect();
    let me = match asker {
        Asker::Login(name) => Some(logins.iter().find(|l| l.username.eq_ignore_ascii_case(name.trim()))?),
        Asker::OwnerToken => own.first().copied().filter(|_| own.len() == 1),
    };
    Some(match me {
        Some(l) => {
            let (key, since) = (l.key(), l.created_at.timestamp());
            let computer = (own.len() == 1 && own[0] == l).then(|| linked_since(&key)).flatten().map(|at| at.max(since));
            Person { key, login: Some(l.username.to_ascii_lowercase()), since, only: false, computer }
        }
        None => Person {
            key: OWNER_KEY.into(),
            login: None,
            since: 0,
            only: logins.is_empty() && removed == 0,
            computer: None,
        },
    })
}

impl Person {
    /// The owner token on a server where it can't be told whose it is.
    pub fn not_linked(&self) -> bool {
        self.login.is_none() && !self.only
    }

    /// Who the answer is about, as the page reads it.
    pub fn word(&self) -> &'static str {
        if self.not_linked() { NOT_LINKED } else { "you" }
    }

    /// Is a row stamped with login `name` at `at` this person's?
    pub(super) fn wrote(&self, name: &str, at: i64) -> bool {
        at >= self.since && self.is(name)
    }

    /// Was a line somebody wrote by hand over the owner's connection at `at`
    /// this person? `stamp`: the owner's name it carries, `owner` while no
    /// login was linked.
    pub(super) fn at_computer(&self, stamp: &str, at: i64) -> bool {
        self.only || (self.computer.is_some_and(|from| at >= from) && (stamp == OWNER_KEY || self.is(stamp)))
    }

    fn is(&self, name: &str) -> bool {
        self.login.as_deref().is_some_and(|l| l.eq_ignore_ascii_case(name.trim()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connect_users::Role;
    use chrono::TimeZone;

    fn login(name: &str, role: Role) -> LoginFact {
        LoginFact { id: format!("id-{name}"), username: name.into(), role, disabled: false, created_at: chrono::Utc.timestamp_opt(1_000, 0).unwrap() }
    }

    fn first(_: &str) -> Option<i64> {
        Some(0)
    }

    #[test]
    fn a_login_is_itself_and_never_the_owner_token() {
        let l = [login("ada", Role::Owner), login("bo", Role::Admin)];
        let p = decide(&Asker::Login("Ada".into()), &l, 0, |_| false, first).expect("ada");
        assert_eq!((p.key.as_str(), p.login.as_deref(), p.since, p.only, p.computer), ("id-ada", Some("ada"), 1_000, false, None));
        assert!(p.wrote("ADA", 1_000) && !p.wrote("ada", 999) && !p.wrote("bo", 5_000) && !p.at_computer("owner", 5_000));
        assert!(decide(&Asker::Login("gone".into()), &l, 0, |_| false, first).is_none());
    }

    /// Two people: one at the computer without a login, one with the only
    /// login, an Owner's. Neither may get the other's year or choice.
    #[test]
    fn one_login_that_isnt_linked_is_somebody_else() {
        for role in [Role::Owner, Role::Admin, Role::Member] {
            let l = [login("bo", role)];
            let bo = decide(&Asker::Login("bo".into()), &l, 0, |_| false, first).expect("bo");
            assert!(!bo.only && bo.computer.is_none() && !bo.at_computer("owner", 5_000), "{role:?}");
            let token = decide(&Asker::OwnerToken, &l, 0, |_| false, first).expect("token");
            assert!(token.not_linked() && token.key == OWNER_KEY && !token.at_computer("owner", 5_000), "{role:?}");
        }
    }

    #[test]
    fn the_only_person_needs_no_login_ever() {
        let p = decide(&Asker::OwnerToken, &[], 0, |_| false, first).expect("token");
        assert!(p.only && p.word() == "you" && p.at_computer("Rosa", 5));
        let p = decide(&Asker::OwnerToken, &[], 1, |_| false, first).expect("token");
        assert!(!p.only && p.word() == NOT_LINKED, "a login was removed");
    }

    #[test]
    fn the_owner_token_is_a_login_only_when_exactly_one_is_linked() {
        let l = [login("ada", Role::Admin), login("bo", Role::Admin)];
        let one = |asker: &Asker| decide(asker, &l, 0, |n| n == "bo", |_| Some(3_000)).expect("somebody");
        let bo = one(&Asker::OwnerToken);
        assert_eq!((bo.key.as_str(), bo.computer), ("id-bo", Some(3_000)));
        assert_eq!(bo, one(&Asker::Login("bo".into())), "the same person on either connection");
        assert!(bo.at_computer("owner", 3_000) && bo.at_computer("bo", 3_000));
        assert!(!bo.at_computer("owner", 2_999) && !bo.at_computer("ada", 3_000), "not before the link, not under another name");
        assert_eq!(one(&Asker::Login("ada".into())).computer, None, "bo's link is nothing to ada");
        // The first link counts back to the login's own day, never further.
        assert_eq!(decide(&Asker::OwnerToken, &l, 0, |n| n == "bo", first).expect("bo").computer, Some(1_000));
        // No record of the link: nothing over that connection counts.
        assert_eq!(decide(&Asker::OwnerToken, &l, 0, |n| n == "bo", |_| None).expect("bo").computer, None);
        // One that is turned off is nobody's connection, but somebody still.
        let mut off = l.clone();
        off[1].disabled = true;
        let token = decide(&Asker::OwnerToken, &off, 0, |n| n == "bo", first).expect("token");
        assert!(token.not_linked() && !token.only);
        assert!(!decide(&Asker::OwnerToken, &off[1..], 0, |n| n == "bo", first).expect("token").only);
        // Two are linked: nobody.
        assert!(decide(&Asker::OwnerToken, &l, 0, |_| true, first).expect("token").not_linked());
        assert_eq!(decide(&Asker::Login("bo".into()), &l, 0, |_| true, first).expect("bo").computer, None);
    }
}
