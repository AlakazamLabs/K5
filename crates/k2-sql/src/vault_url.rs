//! The workspace's `DATABASE_URL` in the vault when a database is made.
//!
//! It becomes the new database's when there is none, or when it points to a
//! database that was dropped. One that points anywhere else is somebody's
//! choice and stays as it is. The answer says which it was.

use k2_core::brand::CLI_NAME;
use k2_vault::SecretStore as _;
use serde_json::{json, Value};

const NAME: &str = "DATABASE_URL";

#[derive(Debug, PartialEq)]
enum Points {
    Nowhere,
    Here,
    Dropped(String),
    Elsewhere,
}

/// Keep the DSN of `v` (a create's answer) as the workspace's
/// `DATABASE_URL`: `{ref, name}`, with a `note` when it replaced a dropped
/// one's. `{name, note}` when it was left as it is, `{error}` when it
/// couldn't be kept.
pub(crate) fn keep(project_id: &str, v: &Value) -> Value {
    let was = match points(project_id, v["dsn"].as_str().unwrap_or_default()) {
        Ok(p) => p,
        Err(e) => return json!({ "error": e }),
    };
    if was == Points::Elsewhere {
        return json!({
            "name": NAME,
            "note": format!("{NAME} in the vault is for something else, or has settings of its own, so it stays as it is ({CLI_NAME} db dsn --ref makes it this workspace's default database)"),
        });
    }
    let r = super::routes::dsn_ref(project_id, v, false);
    let body: Value = match serde_json::from_str(&r.body) {
        Ok(b) => b,
        Err(e) => return json!({ "error": format!("the vault's answer can't be read: {e}") }),
    };
    if !r.status.starts_with("200") {
        return json!({ "error": body["error"]["hint"] });
    }
    let mut out = json!({ "ref": body["ref"], "name": body["name"] });
    if let Points::Dropped(db) = was {
        out["note"] = json!(format!("this workspace's default database; it pointed to {db}, which was dropped"));
    }
    out
}

/// [`keep`] when `v` is the workspace's default database, else nothing.
pub(crate) fn keep_default(project_id: &str, v: &Value) -> Value {
    let default = super::ops::active_default_name_in(&k2_core::db::shared().lock(), project_id);
    if default.is_some() && default.as_deref() == v["name"].as_str() {
        keep(project_id, v)
    } else {
        Value::Null
    }
}

/// What [`keep`] did, for a person, when there is something to say.
pub(crate) fn said(kept: &Value) -> Option<String> {
    if let Some(why) = kept.get("error") {
        return Some(format!("no {NAME} reference was kept: {}", why.as_str().unwrap_or("no reason given")));
    }
    match (kept["ref"].as_str(), kept["note"].as_str()) {
        (Some(r), note) => Some(format!("kept {r} as {NAME} ({})", note.unwrap_or("this workspace's default database"))),
        (None, note) => note.map(String::from),
    }
}

fn points(project_id: &str, new: &str) -> Result<Points, String> {
    let vault = crate::host::get().vault_get().map_err(|(_, hint)| hint)?;
    let sel = k2_vault::Selector::user(k2_vault::Scope::workspace(project_id), NAME);
    match vault.meta(&sel, &k2_vault::Actor::System("db".into())) {
        Err(e) if e.status == 404 => return Ok(Points::Nowhere),
        Err(e) => return Err(e.hint),
        Ok(m) if m.status == k2_vault::SecretStatus::Destroyed => return Ok(Points::Nowhere),
        // Switched off by a person: theirs to switch on.
        Ok(m) if m.status != k2_vault::SecretStatus::Active => return Ok(Points::Elsewhere),
        Ok(_) => {}
    }
    let url = vault
        .resolve(&sel, k2_vault::Use::System, &k2_vault::Requester::System("db".into()))
        .map_err(|e| e.hint)?;
    let is = std::str::from_utf8(url.value.expose()).ok().and_then(Url::of);
    let (Some(is), Some(new)) = (is, Url::of(new)) else { return Ok(Points::Elsewhere) };
    // One with a login or settings of its own was written by somebody.
    if !is.plain || !is.here() {
        return Ok(Points::Elsewhere);
    }
    if is.db == new.db && is.port == new.port {
        return Ok(if is.user == new.user { Points::Here } else { Points::Elsewhere });
    }
    // The dropped one of that name, at the port of the cluster it was in.
    let gone = super::ops::dropped(project_id, is.db).map_err(|e| e.hint().to_string())?
        && super::ops::cluster_of_or_was(None, is.db).map_err(|e| e.hint().to_string())?.is_some_and(|c| c.port == is.port);
    Ok(if gone { Points::Dropped(is.db.to_string()) } else { Points::Elsewhere })
}

/// The parts of a Postgres URL.
struct Url<'a> {
    user: &'a str,
    host: &'a str,
    port: u16,
    db: &'a str,
    /// Nothing after the database's name.
    plain: bool,
}

impl<'a> Url<'a> {
    fn of(url: &'a str) -> Option<Self> {
        let url = url.trim();
        let rest = url.strip_prefix("postgres://").or_else(|| url.strip_prefix("postgresql://"))?;
        // What comes after a ? or # names no host, whatever is in it.
        let end = rest.find(['?', '#']).unwrap_or(rest.len());
        let (at, db) = rest[..end].split_once('/')?;
        let (who, place) = at.rsplit_once('@').unwrap_or(("", at));
        let (host, port) = match place.rsplit_once(':') {
            Some((h, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => (h, p.parse().ok()?),
            _ => (place, 5432),
        };
        let user = who.split(':').next().unwrap_or_default();
        (!db.is_empty() && !db.contains('/')).then_some(Self { user, host, port, db, plain: end == rest.len() })
    }

    /// On this computer, at a port of a cluster K2 has databases in.
    fn here(&self) -> bool {
        ["127.0.0.1", "localhost", "[::1]"].contains(&self.host) && super::cluster::k2_clusters().iter().any(|c| c.port == self.port)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sysops::FakeSystemOps;
    use crate::{host, ops, routes};

    /// The URL the vault has, without its password.
    fn kept(id: &str) -> Option<String> {
        let vault = host::ensure_standalone_test_vault();
        let sel = k2_vault::Selector::user(k2_vault::Scope::workspace(id), NAME);
        match vault.resolve(&sel, k2_vault::Use::System, &k2_vault::Requester::System("db".into())) {
            Ok(r) => Some(std::str::from_utf8(r.value.expose()).expect("text").rsplit('@').next().expect("a host").to_string()),
            Err(e) if e.status == 404 => None,
            Err(e) => panic!("{}", e.hint),
        }
    }

    /// `k2 db create` keeps its DATABASE_URL when there is none or the one
    /// there is for a dropped database, and leaves any other alone.
    #[test]
    fn a_create_replaces_only_a_dropped_databases_url() {
        let _home = k2_core::test_env::TempHome::new();
        let _g = crate::sql_server_test_lock();
        k2_core::db::init_for_tests();
        let _ = host::ensure_standalone_test_vault();
        let id = uuid::Uuid::new_v4().to_string();
        let dir = std::env::temp_dir().join(format!("k2-url-{id}"));
        std::fs::create_dir_all(&dir).expect("a folder");
        let path = dir.to_string_lossy().into_owned();
        {
            let h = k2_core::db::shared();
            let conn = h.lock();
            for t in ["sql_grants", "sql_server", "sql_clusters", "sql_databases"] {
                conn.execute(&format!("DELETE FROM {t}"), []).expect(t);
            }
            conn.execute("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', 16, 'localhost', 1)", []).expect("the server");
            conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, 'url', ?2)", [&id, &path]).expect("a workspace");
        }
        let fake: &'static FakeSystemOps = Box::leak(Box::new(FakeSystemOps::baked()));
        let create = |more: Value| {
            let mut body = json!({ "project": path });
            body.as_object_mut().expect("a body").extend(more.as_object().expect("more").clone());
            let r = routes::with_fake_ops(fake, || routes::handle_create(body.to_string().as_bytes()));
            assert!(r.status.starts_with("200"), "{}", r.body);
            assert!(!r.body.contains("_agent:"), "no password: {}", r.body);
            serde_json::from_str::<Value>(&r.body).expect("JSON")
        };
        let drop = |db: &str| ops::drop_database_db(fake, &id, Some(db)).map(|_| ()).map_err(|e| e.hint().to_string()).expect("drop");
        let first = ops::pg_ident_for_project(&id);

        let v = create(json!({ "clientId": "try" }));
        assert!(v["kept"]["ref"].is_string() && v["kept"].get("note").is_none(), "there was none: {v}");
        assert_eq!(kept(&id).as_deref(), Some(format!("127.0.0.1:5432/{first}").as_str()));
        drop("try");
        let v = create(json!({ "clientId": "try" }));
        assert!(v["kept"]["ref"].is_string(), "{v}");
        assert!(v["kept"]["note"].as_str().is_some_and(|n| n.contains(&format!("pointed to {first}, which was dropped"))), "it says so: {v}");
        assert_eq!(kept(&id), Some(format!("127.0.0.1:5432/{first}_2")));
        // Again: its own, so no word about it.
        assert!(create(json!({ "clientId": "try" }))["kept"].get("note").is_none());

        // Somebody's own choice stays, also when the default one is new.
        let theirs = json!({ "dsn": "postgres://u:p@db.example.com:5432/shop" });
        assert!(routes::dsn_ref(&id, &theirs, false).status.starts_with("200"));
        drop("try");
        let v = create(json!({ "clientId": "try" }));
        assert!(v["kept"].get("ref").is_none(), "{v}");
        assert!(v["kept"]["note"].as_str().is_some_and(|n| n.contains("stays as it is") && n.contains("db dsn --ref")), "{v}");
        assert_eq!(kept(&id).as_deref(), Some("db.example.com:5432/shop"));

        // Nor is another computer's URL that only mentions this one, a server
        // at a port of somebody else's, one with settings of its own, or the
        // name another workspace's dropped database had.
        let other = uuid::Uuid::new_v4().to_string();
        k2_core::db::shared()
            .lock()
            .execute("INSERT INTO sql_databases (id, project_id, name, status, created_at) VALUES (?1, ?1, 'their_shop', 'dropped', 1)", [&other])
            .expect("a record");
        for url in [
            format!("postgres://u:p@db.example.com/shop?x=@127.0.0.1/{first}"),
            format!("postgres://u:p@127.0.0.1:15432/{first}"),
            format!("postgres://u:p@127.0.0.1:5432/{first}?sslmode=disable"),
            "postgres://u:p@127.0.0.1:5432/their_shop".to_string(),
        ] {
            assert!(routes::dsn_ref(&id, &json!({ "dsn": url }), false).status.starts_with("200"));
            let v = create(json!({ "clientId": "try" }));
            assert!(v["kept"].get("ref").is_none(), "{url}: {v}");
            assert_eq!(kept(&id).as_deref(), url.split_once("u:p@").map(|(_, at)| at.rsplit('@').next().expect("a host")), "{url}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A URL at another cluster's port is another database's, also when the
    /// dropped one had its name: it stays.
    #[test]
    fn a_dropped_name_at_another_port_stays() {
        let _home = k2_core::test_env::TempHome::new();
        let _g = crate::sql_server_test_lock();
        k2_core::db::init_for_tests();
        let _ = host::ensure_standalone_test_vault();
        let id = uuid::Uuid::new_v4().to_string();
        let dir = std::env::temp_dir().join(format!("k2-url-{id}"));
        std::fs::create_dir_all(&dir).expect("a folder");
        let path = dir.to_string_lossy().into_owned();
        {
            let h = k2_core::db::shared();
            let conn = h.lock();
            for t in ["sql_grants", "sql_server", "sql_clusters", "sql_databases"] {
                conn.execute(&format!("DELETE FROM {t}"), []).expect(t);
            }
            conn.execute("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', 16, 'localhost', 1)", []).expect("the server");
            conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, 'url', ?2)", [&id, &path]).expect("a workspace");
            for (major, port) in [(16, 5432), (17, 5433)] {
                let mut c = crate::cluster::Cluster::layout(major, port, "baked");
                c.role = "k2".into();
                c.state = "online".into();
                crate::cluster::record_in(&conn, &c, true).expect("a cluster");
            }
        }
        let fake: &'static FakeSystemOps = Box::leak(Box::new(FakeSystemOps::baked()));
        let create = || {
            let body = json!({ "project": path, "clientId": "try" });
            let r = routes::with_fake_ops(fake, || routes::handle_create(body.to_string().as_bytes()));
            assert!(r.status.starts_with("200"), "{}", r.body);
            serde_json::from_str::<Value>(&r.body).expect("JSON")
        };
        let first = ops::pg_ident_for_project(&id);
        create();
        assert_eq!(kept(&id).as_deref(), Some(format!("127.0.0.1:5432/{first}").as_str()));
        ops::drop_database_db(fake, &id, Some("try")).expect("drop");
        let at = format!("postgres://u:p@127.0.0.1:5433/{first}");
        assert!(routes::dsn_ref(&id, &json!({ "dsn": at }), false).status.starts_with("200"));
        let v = create();
        assert!(v["kept"].get("ref").is_none(), "{v}");
        assert_eq!(kept(&id), Some(format!("127.0.0.1:5433/{first}")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_url_is_taken_apart() {
        let of = |url| Url::of(url).map(|u| (u.user, u.host, u.port, u.db, u.plain));
        for (url, want) in [
            ("postgres://shop_agent:p@127.0.0.1:5433/shop", Some(("shop_agent", "127.0.0.1", 5433, "shop", true))),
            ("postgresql://u:p@localhost/shop?sslmode=disable", Some(("u", "localhost", 5432, "shop", false))),
            ("postgres://u:p%40x@[::1]:5433/shop", Some(("u", "[::1]", 5433, "shop", true))),
            ("postgres://u:p@db.example.com/shop?x=@127.0.0.1/ws_gone", Some(("u", "db.example.com", 5432, "shop", false))),
            ("postgres://u:p@127.0.0.1:5432/", None),
            ("mysql://u:p@127.0.0.1/shop", None),
            ("", None),
        ] {
            assert_eq!(of(url), want, "{url}");
        }
    }
}
