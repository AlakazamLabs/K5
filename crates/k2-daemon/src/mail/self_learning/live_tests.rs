//! One step of the self-learning filter against a real, throwaway Stalwart:
//! `tests/mail/stalwart-spam-filter-e2e.py` starts the server, runs this once
//! per step and reads the server back itself. Each run is a process of its
//! own on the same home folder and its database on disk, so what one step
//! records is there for the next, also when the script ends it half way.

use super::*;

/// The home's database, with this mail server in it.
fn open_home() {
    let env = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k} is unset"));
    assert!(env("HOME").ends_with("/k5-home"), "only on the script's own home folder");
    k2_core::db::init_database().expect("the home's database");
    use super::super::secrets::{FileSecretStore, SecretStore};
    let key = FileSecretStore::default().store("stalwart-key", &env("SF_LIVE_KEY")).expect("the key");
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT OR IGNORE INTO mail_server (id, status, pinned_version, installed_version, hostname, updated_at) \
         VALUES (1, 'running', ?1, ?1, 'mail.example.test', 1)",
        [super::super::supervisor::STALWART_PINNED_VERSION],
    )
    .expect("the mail server's row");
    conn.execute(
        "UPDATE mail_server SET api_url = ?1, api_key_ref = ?2, installed_at = ?3",
        rusqlite::params![env("SF_LIVE_URL"), key, env("SF_LIVE_INSTALLED_AT").parse::<i64>().expect("installed at")],
    )
    .expect("the mail server's row");
    conn.execute(
        "INSERT OR IGNORE INTO mail_addresses (id, address, domain_id, stalwart_account_id, owner_project_id, status, created_at) \
         VALUES ('a1', 'alice@example.test', 'd1', ?1, 'p1', 'active', 1)",
        [env("SF_LIVE_ACCOUNT")],
    )
    .expect("the mailbox");
}

#[test]
#[ignore = "live: tests/mail/stalwart-spam-filter-e2e.py runs this against a throwaway Stalwart"]
fn live_spam_filter_step_on_a_real_stalwart() {
    let env = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k} is unset"));
    let _lock = crate::mail::mail_server_test_lock();
    open_home();
    let client = super::super::supervisor::mgmt_client_from_row().expect("client");
    let control = env("SF_LIVE_RESTART_URL");
    set_test_restart(Some(Box::new(move || {
        println!("SF_LIVE restart");
        let http = reqwest::blocking::Client::builder().no_proxy().timeout(Duration::from_secs(60)).build().map_err(|e| e.to_string())?;
        http.get(&control).send().and_then(|r| r.error_for_status()).map(|_| ()).map_err(|e| e.to_string())
    })));
    let word = env("SF_LIVE_DO");
    let mut go = true;
    if word == "import" {
        let r = crate::mail::import::handle_import(env("SF_LIVE_IMPORT").as_bytes());
        println!("SF_LIVE answer {} {}", r.status, r.body);
        go = false;
    } else if word != "pass" && word != "set-up" {
        use super::super::spam_filter as sf;
        if word == "on" {
            let counts = sf::count(&client, &load().expect("record"));
            sf::set_test_counts(Some(counts));
        }
        let r = sf::apply_change(sf::parse_change(&word).expect("a change"), "owner");
        println!("SF_LIVE answer {} {}", r.status, r.body);
        go = r.status.starts_with("200");
    }
    if go {
        // `set-up`: the pass as it comes at the end of K5's set-up of the server.
        for line in pass(&client, super::super::defaults::mail_installed_at(), word == "set-up", None).lines {
            println!("SF_LIVE line {line}");
        }
    }
    let r = load().expect("record");
    println!("SF_LIVE status {}", super::super::spam_filter::status_json(&r, &super::super::spam_filter::count(&client, &r)));
}
