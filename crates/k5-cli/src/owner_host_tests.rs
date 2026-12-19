use super::*;

fn home(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("k5-owner-host-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("home");
    d
}

/// As they are set, before anything is settled.
fn settings(home: &Path, env: &[(&str, &str)]) -> Settings {
    crate::daemon::settings_with(|n| env.iter().find(|(k, _)| *k == n).map(|(_, v)| OsString::from(v)), home, home, |_| None)
}

/// A home with both token files and a published port.
fn lived_in(tag: &str) -> PathBuf {
    let h = home(tag);
    for f in FILES {
        std::fs::write(h.join(f), "owner\n").expect("token");
    }
    std::fs::write(h.join("heartbeat.port"), "4711\n").expect("port");
    std::fs::write(h.join("tunnel.json"), "{\"subdomain\":\"acme\"}").expect("tunnel.json");
    h
}

fn policy() -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../cli/src/cli-tools-policy.sh");
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
}

/// Each line is the shell's, the brand's names aside.
#[test]
fn the_lines_are_the_shell_s() {
    let p = policy();
    let words = |l: String| l.replace(product_name!(), "K2").replace(&format!("{} daemon", cli_name!()), "k2 daemon");
    for (line, key) in [(no_token_line("$1"), "$1"), (allow_line("$1"), "$1"), (not_running_line("$1"), "$1"), (not_an_address("$1"), "$1")] {
        assert!(p.contains(&format!("echo \"{}\" >&2", words(line.clone()))), "{key}: {line}");
    }
    assert!(p.contains(&format!("printf \"{}\" \"$key\" >&2", words(question("%s")))), "{}", question("%s"));
    assert!(p.contains("_k2_owner_hosts_file() { printf '%s' \"${K2_HOME}/owner-token-hosts\"; }"));
}

#[test]
fn an_address_is_scheme_host_and_port() {
    for (host, port, key, again) in [
        ("0.0.0.0", "1", "http://0.0.0.0:1", "0.0.0.0"),
        ("https://Box.Example/", "443", "https://box.example:443", "https://box.example"),
        ("Https://box.example", "443", "https://box.example:443", "https://box.example"),
        ("https://box.example:443", "38471", "https://box.example:443", "https://box.example"),
        ("hTTp://box.example", "7", "http://box.example:7", "box.example"),
        ("fe80::1", "7", "http://[fe80::1]:7", "[fe80::1]"),
        ("[FE80::1]", "7", "http://[fe80::1]:7", "[fe80::1]"),
        ("box", "", "http://box:80", "box"),
        ("https://box", "", "https://box:443", "https://box"),
        ("http://box", "", "http://box:80", "box"),
        ("127.0.0.1", "", "http://127.0.0.1:", "127.0.0.1"),
        ("localhost", "", "http://localhost:", "localhost"),
        ("0.0.0.0", "", "http://0.0.0.0:80", "0.0.0.0"),
        ("My_Server.local", "7", "http://my_server.local:7", "my_server.local"),
    ] {
        let at = Address::parse(host, Some(port)).unwrap_or_else(|| panic!("{host}"));
        assert_eq!((at.key().as_str(), at.host().as_str()), (key, again), "{host}");
    }
    for (url, key) in [
        ("https://box.example", "https://box.example:443"),
        ("Https://box.example", "https://box.example:443"),
        ("http://box.example/a", "http://box.example:80"),
        ("HTTPS://Box.example:8443/x", "https://box.example:8443"),
        ("http://[fe80::1]:7/", "http://[fe80::1]:7"),
        ("http://[fe80::1]", "http://[fe80::1]:80"),
    ] {
        assert_eq!(Address::parse(url, None).map(|a| a.key()).as_deref(), Some(key), "{url}");
    }
}

#[test]
fn any_other_text_is_no_address() {
    for t in [
        "", "http://", "https://", "gopher://box", "ab:cd://box", "gopher:80//box.example", "http://https://box", "http://box//x", "file:///x", "://box", "u@box", "http://u@box", "127.0.0.1@box.example", "127.0.0.1\\@box", "box?x", "box#x",
        "box\n", "box\nhttp://b:1", "box\r", "box\u{1b}[2K", "box\u{7f}", "bo x", "box ", " box", "b\u{f6}x", "box%41", "box:", "box:0", "box:70000", "box:x", "box:1:x",
        "[::1", "::1]", "[box]", "[]", "[::1]x", "[::g]", "-box",
    ] {
        assert_eq!(Address::parse(t, None), None, "{t:?}");
        assert_eq!(Address::parse(t, Some("4711")), None, "{t:?} as K2_HOST");
    }
    assert_eq!(Address::parse("box/x", Some("1")), None, "K2_HOST takes no path");
    assert_eq!(Address::parse("http://box/\u{1b}", None), None);
    assert_eq!(Address::parse("box", Some("x")), None);
    let h = home("write");
    for k in ["", "http://a:1\nhttp://b:1", "http://a:1\r", "http://A:1", "http://a:1 "] {
        assert!(allow(&h, k).is_err(), "{k:?}");
    }
    assert!(!h.join(HOSTS_FILE).exists());
}

#[test]
fn this_computer_is_known_by_its_own_names_only() {
    let h = home("names");
    std::fs::write(h.join("heartbeat.port"), "4711\n").expect("port");
    std::fs::write(h.join("tunnel.json"), "{\"subdomain\": \"Acme\", \"relays\": [{\"subdomain\":\"acme-two\"},\n {\"subdomain\":\"acme-three\"}]}").expect("tunnel.json");
    let at = |name: &str, port: &str| place(&Address::parse(name, Some(port)).unwrap_or_else(|| panic!("{name}")), &h, false);
    for mine in ["127.0.0.1", "localhost", "LOCALHOST"] {
        assert_eq!((at(mine, "4711"), at(mine, ""), at(mine, "4712")), (Place::Here, Place::Here, Place::Other), "{mine}");
    }
    // With a scheme and no port, the scheme's.
    assert_eq!((at("http://127.0.0.1", "4711"), at("http://127.0.0.1", "")), (Place::Here, Place::Other));
    // Other ways to write this computer are other addresses.
    for other in ["::1", "[::1]", "127.0.0.2", "127.9.8.7", "https://127.0.0.1", "https://localhost"] {
        assert_eq!(at(other, "4711"), Place::Other, "{other}");
    }
    for mine in ["acme.k2.dev", "acme.k5.dev", "acme-two.k5.dev", "https://acme-three.k5.dev:443"] {
        assert_eq!((at(mine, "443"), at(mine, "4711")), (Place::Name, Place::Name), "{mine}");
    }
    assert_eq!(at("acme.k2.dev", "9"), Place::Other);
    assert_eq!(at("acme.box.example", "443"), Place::Other);
    // The names the daemon keeps for this server, for the tunnel token it has.
    let tunnel = |token: &str| std::fs::write(h.join("tunnel.json"), format!("{{\"subdomain\":\"acme\",\"token\":\"{token}\"}}")).expect("tunnel.json");
    tunnel("tok-1");
    let mine = { use sha2::Digest; sha2::Sha256::digest(b"tok-1").iter().map(|b| format!("{b:02x}")).collect::<String>() };
    for (whose, there) in [(mine.as_str(), Place::Name), ("4c6b0cca4a3d8f3b", Place::Other)] {
        std::fs::write(h.join("tunnel-names.json"), format!("{{\"v\":1,\"owner\":\"{whose}\",\"names\":[{{\"zone\":\"box.example\",\"fqdn\":\"Acme.box.example\"}}]}}")).expect("names");
        assert_eq!((at("acme.box.example", "443"), at("beta.box.example", "443")), (there, Place::Other), "{whose}");
    }
    for other in ["0.0.0.0", "00.0.0.0", "::", "::0", "0:0:0:0:0:0:0:0", "192.0.2.1", "2001:db8::1", "127.1", "localhost.", "x.localhost", "xacme.k2.dev", "a.acme.k2.dev", "acme.app.k2.dev", "acme.example", "acme.k2.dev.example", "acme", "k2.dev", ".k2.dev"] {
        assert_eq!(at(other, "4711"), Place::Other, "{other}");
    }
}

#[test]
fn each_kind_of_address_and_credential() {
    let h = lived_in("settle");
    let run = |env: &[(&str, &str)], verb: &str, gated: bool, offline: bool| settle(&Run { settings: &settings(&h, env), verb, gated, offline });
    let at = |env: &[(&str, &str)], verb: &str, gated: bool| run(env, verb, gated, false);
    let to = |host: &str, port: &str, key: Key, elsewhere: bool| Settled { host: host.into(), port: port.into(), key, elsewhere, port_fixed: elsewhere };
    let away = [("K2_HOST", "0.0.0.0"), ("K2_PORT", "9")];
    let with = |more: &[(&'static str, &'static str)]| [&away[..], more].concat();
    let key = "http://0.0.0.0:9".to_string();
    let there = |k: Key| to("0.0.0.0", "9", k, true);
    // B: this computer, as written.
    assert_eq!(at(&[], "activity", true), Ok(to("127.0.0.1", "4711", Key::Load, false)));
    assert_eq!(at(&[("K2_HOST", "localhost"), ("K2_PORT", "4711")], "activity", true), Ok(to("127.0.0.1", "4711", Key::Load, false)));
    assert_eq!(at(&[("K2_HOST", "http://127.0.0.1")], "activity", true), Ok(to("127.0.0.1", "4711", Key::Load, false)));
    // B: its own name, at 127.0.0.1 once heard.
    let name = |k: &str| to("127.0.0.1", "4711", Key::Unheard(k.into()), false);
    assert_eq!(at(&[("K2_HOST", "https://acme.k5.dev"), ("K2_PORT", "443")], "activity", true), Ok(name("https://acme.k5.dev:443")));
    assert_eq!(at(&[("K2_HOST", "Https://acme.k5.dev:443")], "activity", true), Ok(name("https://acme.k5.dev:443")));
    // B: every other spelling is another address, nothing rewritten.
    for (host, port, k, shown) in [
        ("::1", "4711", "http://[::1]:4711", "[::1]"),
        ("127.0.0.2", "4711", "http://127.0.0.2:4711", "127.0.0.2"),
        ("https://127.0.0.1", "4711", "https://127.0.0.1:4711", "https://127.0.0.1"),
        ("127.0.0.1", "4712", "http://127.0.0.1:4712", "127.0.0.1"),
    ] {
        assert_eq!(at(&[("K2_HOST", host), ("K2_PORT", port)], "activity", true), Err(Stop::Ask(k.into(), to(shown, port, Key::Load, true))), "{host}");
    }
    assert_eq!(at(&away, "activity", true), Err(Stop::Ask(key.clone(), there(Key::Load))));
    assert_eq!(at(&away, "connect", false), Ok(there(Key::Withheld(key.clone()))));
    assert_eq!(at(&away, "daemon", true), Ok(there(Key::Withheld(key.clone()))), "a daemon verb goes without the token");
    assert_eq!(run(&away, "activity", true, true), Ok(there(Key::Withheld(key.clone()))), "a help line has none");
    assert_eq!(run(&[], "activity", true, true), Ok(to("127.0.0.1", "4711", Key::Load, false)), "a help line here");
    assert_eq!(at(&[("K2_HOST", "gopher://x")], "activity", true), Err(Stop::NotAnAddress));
    for port in ["41o0", "0", "70000"] {
        let odd = at(&[("K2_PORT", port)], "activity", true).expect("the port's own refusal is next");
        assert_eq!((odd.port.as_str(), odd.elsewhere, matches!(odd.key, Key::Withheld(_))), (port, false, true), "{port}");
    }
    // A: a given token, the address exactly as named.
    let fixed = |t: Settled| Settled { port_fixed: true, ..t };
    assert_eq!(at(&with(&[("K2_HOOK_TOKEN", "given")]), "activity", true), Ok(fixed(there(Key::No))), "a given token");
    for (host, port, shown) in [("https://127.0.0.1", "4711", "https://127.0.0.1"), ("[::1]", "4711", "[::1]"), ("acme.k2.dev", "4711", "acme.k2.dev"), ("127.0.0.1", "1", "127.0.0.1")] {
        let t = at(&[("K2_HOST", host), ("K2_PORT", port), ("K2_HOOK_TOKEN", "given")], "activity", true).expect("as named");
        assert_eq!((t.host.as_str(), t.port.as_str(), t.port_fixed, t.key), (shown, port, true, Key::No), "{host}");
    }
    // C: a session somebody named another address in: as a given token.
    let passport = [("K2_HOOK_TOKEN", "s.p"), ("K2_HOOK_SOCK", "/x")];
    assert_eq!(at(&with(&passport), "activity", true), Ok(fixed(there(Key::No))), "a passport, another address");
    allow(&h, &key).expect("allow");
    allow(&h, &key).expect("again");
    assert_eq!(std::fs::read_to_string(h.join(HOSTS_FILE)).expect("file"), format!("{key}\n"));
    assert_eq!(at(&away, "activity", true), Ok(there(Key::Load)));
    for other in [[("K2_HOST", "0.0.0.0"), ("K2_PORT", "8")], [("K2_HOST", "https://0.0.0.0"), ("K2_PORT", "9")]] {
        assert!(matches!(at(&other, "activity", true), Err(Stop::Ask(..))), "{other:?}");
    }
    assert!(matches!(at(&with(&[("K2_HOOK_SOCK", "/x")]), "activity", true), Err(Stop::Ask(..))), "a session: allowed or not");
}

/// C: a session at the address K2 gave it follows the server to its new port
/// after a restart; once somebody names another port it doesn't.
#[test]
fn a_session_at_its_own_address() {
    let h = lived_in("ports");
    let gone = { let l = std::net::TcpListener::bind("127.0.0.1:0").expect("a port"); l.local_addr().expect("its address").port().to_string() };
    let session = |port: &str, more: &[(&'static str, &'static str)]| {
        let mut env = vec![("K2_PORT", port.to_string()), ("K2SO_PORT", port.to_string()), ("K2_HOOK_TOKEN", "s.p".into()), ("K2_HOOK_SOCK", "/x".into())];
        env.extend(more.iter().map(|(k, v)| (*k, v.to_string())));
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
        settle(&Run { settings: &settings(&h, &env), verb: "activity", gated: true, offline: false }).expect("settled")
    };
    let moved = session(&gone, &[]);
    assert_eq!((moved.port.as_str(), moved.elsewhere, moved.port_fixed), ("4711", false, false), "its own address: the published port");
    let named = session(&gone, &[("K5_PORT", "1")]);
    assert_eq!((named.port.as_str(), named.port_fixed), ("1", true), "another port named: as named");
    let host = session(&gone, &[("K2_HOST", "localhost")]);
    assert_eq!((host.port.as_str(), host.port_fixed), (gone.as_str(), true), "another host named: as named");
}

/// The question's yes, from a terminal on any system.
#[test]
fn a_yes_ends_as_a_console_ends_it() {
    for y in [&b"y"[..], b"Y", b"yes", b"YES", b"y\r", b"yes\r"] {
        assert!(is_yes(y), "{y:?}");
    }
    for n in [&b""[..], b"n", b"\r", b"y\r\r", b" y", b"yes please"] {
        assert!(!is_yes(n), "{n:?}");
    }
}

/// Only an answer K2 gives counts, a server's that is still starting too.
#[test]
fn k2_is_known_by_its_boot_status() {
    let ok = |body: &str| is_k2s_answer(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{body}").as_bytes());
    for phase in ["starting", "migrating", "ready", "error"] {
        assert!(ok(&format!("{{\"view\":\"public\",\"phase\":\"{phase}\",\"protocol\":1}}")), "{phase}");
    }
    for body in ["", "{}", "ok", "{\"phase\":\"ready\"}", "{\"protocol\":1}", "{\"phase\":\"other\",\"protocol\":1}", "{\"phase\":\"ready\",\"protocol\":\"x\"}"] {
        assert!(!ok(body), "{body}");
    }
    assert!(!is_k2s_answer(b"HTTP/1.1 404 Not Found\r\n\r\n{\"phase\":\"ready\",\"protocol\":1}"));
    let quiet = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = quiet.local_addr().expect("its address").port();
    drop(quiet);
    assert!(!answers_as_k2(&port.to_string(), 1) && !answers_as_k2("x", 1));
}

/// The settings as they are read never have the owner token, whatever the
/// address; settled, only an address that takes it.
#[test]
fn no_token_before_the_address_is_settled() {
    let h = lived_in("order");
    for env in [&[][..], &[("K2_HOST", "0.0.0.0")], &[("K2_HOST", "https://acme.k5.dev")]] {
        let s = settings(&h, env);
        assert_eq!((&s.auth, s.owner_from_disk, token(&s, &FILES)), (&Auth::None, false, String::new()), "{env:?}");
    }
    let here = quiet(settings(&h, &[]));
    assert_eq!((&here.auth, token(&here, &["daemon.token"])), (&Auth::Owner("owner".into()), "owner".into()));
    for env in [&[("K2_HOST", "0.0.0.0")][..], &[("K2_HOST", "a b")], &[("K2_NO_OWNER_FALLBACK", "1")], &[("K2_HOST", "https://acme.k5.dev")], &[("K2_HOST", "::1")]] {
        let s = quiet(settings(&h, env));
        assert_eq!((&s.auth, token(&s, &FILES)), (&Auth::None, String::new()), "{env:?}");
    }
}

#[cfg(unix)]
#[test]
fn the_file_is_the_person_s_and_never_a_link() {
    use std::os::unix::fs::PermissionsExt;
    let h = home("file");
    allow(&h, "http://a:1").expect("allow");
    let f = h.join(HOSTS_FILE);
    assert_eq!(std::fs::metadata(&f).expect("file").permissions().mode() & 0o777, 0o600);
    let other = h.join("other");
    std::fs::rename(&f, &other).expect("move");
    std::os::unix::fs::symlink(&other, &f).expect("link");
    assert!(!allowed(&h, "http://a:1"));
    assert!(allow(&h, "http://b:1").is_err());
    assert_eq!(std::fs::read_to_string(&other).expect("other"), "http://a:1\n");
}
