//! `helper cli-refresh` and the brand's retired aliases in
//! `/usr/local/bin`, over the temp root and fakes of `tests.rs`. The real
//! verb code runs with a hand-made brand table (`CliNames`), so these hold
//! for a helper built as any brand; this crate builds with the default one.

use super::*;
use k2_root_proto::verbs::Verb;

use crate::core::{cli_refresh_carrying, cli_refresh_with, cli_text, CliNames, NO_SHELL_CLI};

/// A helper built as `xy`: no aliases.
const XY: CliNames = CliNames { name: "xy", aliases: &[] };
/// A helper built as `k5`, retiring `k2` with a notice, `k2so` silent.
const K5: CliNames = CliNames {
    name: "k5",
    aliases: &[("k2", AliasMode::Notice), ("k2so", AliasMode::Silent)],
};
/// The same, with `k2` in mode tombstone.
const K5_TOMBSTONE: CliNames = CliNames {
    name: "k5",
    aliases: &[("k2", AliasMode::Tombstone), ("k2so", AliasMode::Silent)],
};

fn bin(t: &T, name: &str) -> PathBuf {
    t.p(&format!("{CLI_DIR}/{name}"))
}

/// A box with a stale root-installed CLI under `own`'s name.
fn box_for(own: &str) -> T {
    let t = box_root();
    let p = bin(&t, own);
    std::fs::write(&p, STALE_CLI).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    t
}

fn daemon() -> crate::caller::Caller {
    crate::caller::Caller { pid: DAEMON_PID, uid: Some(K2_UID), user: Some("k2".into()), is_daemon: true, why_not: None }
}

fn refresh(t: &T, names: &CliNames) -> serde_json::Value {
    cli_refresh_with(&t.ctx, &daemon(), names).unwrap()
}

fn link(t: &T, name: &str, target: &str) {
    symlink(target, bin(t, name)).unwrap();
}

fn target(t: &T, name: &str) -> String {
    let p = bin(t, name);
    std::fs::read_link(&p).unwrap_or_else(|e| panic!("{} must be a link: {e}", p.display())).to_string_lossy().into_owned()
}

/// An `xy` helper has no aliases: links and files under other names, even
/// one that points at `xy` itself, are not its to tend.
#[test]
fn an_xy_helper_tends_no_alias_and_leaves_other_brands_files() {
    let t = box_for("xy");
    link(&t, "k2", "xy");
    link(&t, "k2so", "/opt/k2/cli/k2so");
    std::fs::write(bin(&t, "k5"), STALE_CLI).unwrap();
    let v = refresh(&t, &XY);
    assert_eq!(v["result"], "updated", "{v}");
    assert!(v.get("aliases").is_none(), "{v}");
    assert_eq!(std::fs::read_to_string(bin(&t, "xy")).unwrap(), cli_text());
    assert_eq!(target(&t, "k2"), "xy");
    assert_eq!(target(&t, "k2so"), "/opt/k2/cli/k2so");
    assert_eq!(std::fs::read_to_string(bin(&t, "k5")).unwrap(), STALE_CLI);
}

/// A `k5` helper re-points a stale `k2` link (notice) at its own path,
/// once; a silent alias and another brand's link keep their targets.
#[test]
fn a_k5_helper_repoints_a_stale_notice_alias_link_once() {
    let t = box_for("k5");
    link(&t, "k2", "/opt/old/cli/k5");
    link(&t, "k2so", "/opt/old/cli/k5");
    link(&t, "xy", "/opt/old/cli/k5");
    let v = refresh(&t, &K5);
    assert_eq!(v["result"], "updated", "{v}");
    assert_eq!(
        v["aliases"],
        serde_json::json!([{"name": "k2", "result": "repointed", "from": "/opt/old/cli/k5"}])
    );
    assert_eq!(target(&t, "k2"), "/usr/local/bin/k5");
    assert_eq!(target(&t, "k2so"), "/opt/old/cli/k5", "a silent alias is left alone");
    assert_eq!(target(&t, "xy"), "/opt/old/cli/k5", "another brand's name is left alone");

    // Second pass: nothing to do.
    let v = refresh(&t, &K5);
    assert_eq!(v["result"], "unchanged", "{v}");
    assert_eq!(v["aliases"], serde_json::json!([{"name": "k2", "result": "current"}]));
    assert_eq!(target(&t, "k2"), "/usr/local/bin/k5");

    // A link to the command by its bare name, in the same folder, is current too.
    std::fs::remove_file(bin(&t, "k2")).unwrap();
    link(&t, "k2", "k5");
    assert_eq!(refresh(&t, &K5)["aliases"], serde_json::json!([{"name": "k2", "result": "current"}]));
    assert_eq!(target(&t, "k2"), "k5");
}

/// A `k5` helper removes a `k2` link (tombstone) to its command; the
/// command itself and a silent alias stay.
#[test]
fn a_k5_helper_removes_a_tombstone_alias_link() {
    for old in ["/usr/local/bin/k5", "k5", "/opt/old/cli/k5"] {
        let t = box_for("k5");
        link(&t, "k2", old);
        link(&t, "k2so", "/usr/local/bin/k5");
        let v = refresh(&t, &K5_TOMBSTONE);
        assert_eq!(v["result"], "updated", "{v}");
        assert_eq!(v["aliases"], serde_json::json!([{"name": "k2", "result": "removed", "from": old}]), "{old}");
        assert!(std::fs::symlink_metadata(bin(&t, "k2")).is_err(), "{old}: the link is gone");
        assert_eq!(std::fs::read_to_string(bin(&t, "k5")).unwrap(), cli_text(), "{old}");
        assert_eq!(target(&t, "k2so"), "/usr/local/bin/k5", "{old}: a silent alias is left alone");
        // Nothing at the name: nothing to say.
        assert!(refresh(&t, &K5_TOMBSTONE).get("aliases").is_none());
    }
}

/// At a retired alias's name, only a link to this brand's command is
/// tended: a regular file (an old CLI), a folder, or a link to another
/// brand's command keep what they are, in either mode.
#[test]
fn a_retired_name_that_is_not_a_link_to_the_command_is_left_alone() {
    for names in [K5, K5_TOMBSTONE] {
        let t = box_for("k5");
        std::fs::write(bin(&t, "k2"), STALE_CLI).unwrap();
        let v = refresh(&t, &names);
        assert_eq!(v["aliases"], serde_json::json!([{"name": "k2", "result": "skipped", "reason": "not a link"}]));
        assert_eq!(std::fs::read_to_string(bin(&t, "k2")).unwrap(), STALE_CLI, "{names:?}");

        std::fs::remove_file(bin(&t, "k2")).unwrap();
        std::fs::create_dir(bin(&t, "k2")).unwrap();
        let v = refresh(&t, &names);
        assert_eq!(v["aliases"], serde_json::json!([{"name": "k2", "result": "skipped", "reason": "not a link"}]));
        assert!(bin(&t, "k2").is_dir(), "{names:?}");

        std::fs::remove_dir(bin(&t, "k2")).unwrap();
        for other in ["/opt/k2/cli/k2", "/usr/local/bin/xy", "k5.old"] {
            link(&t, "k2", other);
            let v = refresh(&t, &names);
            assert_eq!(
                v["aliases"],
                serde_json::json!([{"name": "k2", "result": "skipped", "reason": "a link to another file"}]),
                "{names:?} {other}"
            );
            assert_eq!(target(&t, "k2"), other, "{names:?}");
            std::fs::remove_file(bin(&t, "k2")).unwrap();
        }
    }
}

/// When the command's own file is not the helper's to refresh (absent, a
/// link, not the K2 CLI), no alias is tended either.
#[test]
fn aliases_are_left_alone_when_the_command_is_not_ours() {
    for names in [K5, K5_TOMBSTONE] {
        let t = box_root();
        link(&t, "k2", "/usr/local/bin/k5");
        let v = refresh(&t, &names);
        assert_eq!((v["result"].as_str(), v["reason"].as_str()), (Some("skipped"), Some("absent")), "{v}");
        assert!(v.get("aliases").is_none(), "{v}");
        assert_eq!(target(&t, "k2"), "/usr/local/bin/k5");

        std::fs::write(bin(&t, "k5"), "#!/bin/bash\necho some other k5\n").unwrap();
        std::fs::set_permissions(bin(&t, "k5"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let v = refresh(&t, &names);
        assert_eq!(v["reason"], "not the CLI this helper installs", "{v}");
        assert!(v.get("aliases").is_none(), "{v}");
        assert_eq!(target(&t, "k2"), "/usr/local/bin/k5");
    }
}

/// What root did to a retired alias is in the audit line.
#[test]
fn the_audit_line_says_what_was_done_to_each_alias() {
    let t = box_for("k5");
    link(&t, "k2", "/opt/old/cli/k5");
    let v = refresh(&t, &K5_TOMBSTONE);
    // The verb runs with the compiled names, so the line is written here
    // from this answer by the function `run` calls.
    crate::audit(&t.ctx, Some(&Verb::HelperCliRefresh), Some(&daemon()), exit::OK, Some(&v));
    let line: serde_json::Value = serde_json::from_str(&t.audit.0.borrow().last().unwrap().clone()).unwrap();
    assert_eq!(line["aliases"], serde_json::json!([{"name": "k2", "result": "removed", "from": "/opt/old/cli/k5"}]));
    assert_eq!(line["cli"], "updated");
}

/// The compiled brand's aliases through the real verb, each linked to the
/// command already: the default brand's one alias (`k2so`) is silent, so
/// nothing at an alias's name is touched and the answer has no `aliases`;
/// brand k5 retires `k2` with a notice (the `K5` table above), so its link
/// is `current` and stays, and `k2so` is left alone.
#[test]
fn the_compiled_brand_tends_no_alias_today() {
    let compiled = CliNames::compiled();
    assert_eq!(compiled.name, CLI_FILE);
    // By the command's name (this crate links no k2-brand): our two brands.
    match CLI_FILE {
        "k2" => assert_eq!(compiled.aliases, &[("k2so", AliasMode::Silent)]),
        "k5" => assert_eq!(compiled.aliases, K5.aliases),
        _ => {}
    }
    let t = stale_box();
    for (alias, _) in compiled.aliases {
        link(&t, alias, CLI_PATH);
    }
    let v = cli_json(&t.call(&["helper", "cli-refresh"]));
    assert_eq!(v["result"], "updated", "{v}");
    let tended: Vec<serde_json::Value> = compiled
        .aliases
        .iter()
        .filter_map(|(alias, mode)| match mode {
            AliasMode::Silent => None,
            AliasMode::Notice => Some(serde_json::json!({"name": alias, "result": "current"})),
            AliasMode::Tombstone => Some(serde_json::json!({"name": alias, "result": "removed", "from": CLI_PATH})),
        })
        .collect();
    if tended.is_empty() {
        assert!(v.get("aliases").is_none(), "{v}");
    } else {
        assert_eq!(v["aliases"], serde_json::Value::from(tended), "{v}");
    }
    for (alias, mode) in compiled.aliases {
        if *mode != AliasMode::Tombstone {
            assert_eq!(target(&t, alias), CLI_PATH);
        }
    }
}

/// A helper built with no shell CLI: `cli-refresh` answers skipped before
/// it opens anything, and writes nothing, for a stale CLI of the
/// helper's own name and for an alias link beside it. Brand-free: the
/// verb code runs with no CLI passed in.
#[test]
fn no_bash_cli_refresh_is_skipped_and_writes_nothing() {
    for names in [XY, K5_TOMBSTONE] {
        let t = box_for(names.name);
        link(&t, "k2", names.name);
        let v = cli_refresh_carrying(&t.ctx, &daemon(), &names, None).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"result": "skipped", "reason": NO_SHELL_CLI}),
            "{}",
            names.name
        );
        assert_eq!(
            std::fs::read_to_string(bin(&t, names.name)).unwrap(),
            STALE_CLI,
            "{}",
            names.name
        );
        assert_eq!(
            target(&t, "k2"),
            names.name,
            "{}: the alias link stays",
            names.name
        );
    }
}

/// This build's `helper version` and `cli-refresh`, through the verb
/// table: ours carries the CLI (its version and hash); one with no shell
/// CLI says null for both and skips.
#[test]
fn helper_version_and_cli_refresh_follow_this_build() {
    let t = box_for(CliNames::compiled().name);
    let v = super::cli_json(&t.call(&["helper", "version"]));
    if cfg!(k2_no_bash) {
        assert_eq!(
            (&v["cliVersion"], &v["cliSha256"]),
            (&serde_json::Value::Null, &serde_json::Value::Null),
            "{v}"
        );
        let r = super::cli_json(&t.call(&["helper", "cli-refresh"]));
        assert_eq!(
            (r["result"].as_str(), r["reason"].as_str()),
            (Some("skipped"), Some(NO_SHELL_CLI))
        );
        assert_eq!(
            std::fs::read_to_string(bin(&t, CliNames::compiled().name)).unwrap(),
            STALE_CLI
        );
    } else {
        assert_eq!(v["cliVersion"], crate::core::VERSION, "{v}");
        assert!(
            v["cliSha256"].as_str().is_some_and(|h| h.len() == 64),
            "{v}"
        );
    }
}

/// 0.47.7: root never runs a file the daemon's user can rewrite. A link at
/// the command to the k5 program beside the daemon, and a copy of the CLI
/// the calling daemon's user owns (any version, even writable), are
/// replaced by root's copy (0755, a regular file); the program the link
/// pointed at is untouched. Any other link, and a copy owned by someone
/// else, are left as before.
#[test]
fn cli_refresh_puts_roots_copy_over_a_link_to_the_k5_program_and_the_daemons_own_copy() {
    use std::os::unix::fs::MetadataExt;
    let t = box_root();
    let program = t.p("/home/k2/.local/bin/k5-cli");
    std::fs::create_dir_all(program.parent().unwrap()).unwrap();
    std::fs::write(&program, "#!/bin/sh\necho the daemon user can rewrite this\n").unwrap();
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;
    let is_link = |p: &Path| std::fs::symlink_metadata(p).unwrap().file_type().is_symlink();

    // The link the daemon made at the k5 program.
    link(&t, "k5", &program.to_string_lossy());
    let v = refresh(&t, &K5);
    assert_eq!((v["result"].as_str(), v["replaced"].as_str()), (Some("updated"), Some("link")), "{v}");
    assert!(!is_link(&bin(&t, "k5")), "a regular file now");
    assert_eq!(std::fs::read_to_string(bin(&t, "k5")).unwrap(), cli_text());
    assert_eq!(mode(&bin(&t, "k5")), 0o755);
    assert_eq!(std::fs::read_to_string(&program).unwrap(), "#!/bin/sh\necho the daemon user can rewrite this\n", "never written through");
    assert_eq!(refresh(&t, &K5)["result"], "unchanged", "root's copy stays");

    // Root's own link to a k5 program that is root's alone (a package's,
    // a root daemon's) stays (review P1-2): never undone at every pass.
    let pkg = t.p("/usr/lib/k5/k5-cli");
    std::fs::create_dir_all(pkg.parent().unwrap()).unwrap();
    std::fs::write(&pkg, "#!/bin/sh\necho root's own\n").unwrap();
    for d in ["/", "/usr", "/usr/lib", "/usr/lib/k5"] {
        std::fs::set_permissions(t.p(d), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::set_permissions(&pkg, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::remove_file(bin(&t, "k5")).unwrap();
    link(&t, "k5", "/usr/lib/k5/k5-cli");
    let v = refresh(&t, &K5);
    assert_eq!((v["result"].as_str(), v["reason"].as_str()), (Some("skipped"), Some("symlink")), "{v}");
    assert_eq!(target(&t, "k5"), "/usr/lib/k5/k5-cli");
    // The same link where a folder on the way is writable by others: replaced.
    std::fs::set_permissions(t.p("/usr/lib/k5"), std::fs::Permissions::from_mode(0o777)).unwrap();
    let v = refresh(&t, &K5);
    assert_eq!((v["result"].as_str(), v["replaced"].as_str()), (Some("updated"), Some("link")), "{v}");
    assert!(!is_link(&bin(&t, "k5")));
    // Dangling: replaced too.
    std::fs::remove_file(bin(&t, "k5")).unwrap();
    link(&t, "k5", "/nowhere/k5-cli");
    assert_eq!(refresh(&t, &K5)["replaced"], "link");

    // Any other link stays (the macOS app's, a package's).
    std::fs::remove_file(bin(&t, "k5")).unwrap();
    link(&t, "k5", "/opt/app/k5");
    let v = refresh(&t, &K5);
    assert_eq!((v["result"].as_str(), v["reason"].as_str()), (Some("skipped"), Some("symlink")), "{v}");
    assert_eq!(target(&t, "k5"), "/opt/app/k5");

    // A copy the calling daemon's user owns: replaced, even at the current
    // version and group-writable.
    std::fs::remove_file(bin(&t, "k5")).unwrap();
    std::fs::write(bin(&t, "k5"), cli_text()).unwrap();
    std::fs::set_permissions(bin(&t, "k5"), std::fs::Permissions::from_mode(0o775)).unwrap();
    let before = std::fs::metadata(bin(&t, "k5")).unwrap().ino();
    // SAFETY: getuid has no preconditions.
    let owner = unsafe { libc::getuid() };
    let me = crate::caller::Caller { uid: Some(owner), ..daemon() };
    let v = cli_refresh_with(&t.ctx, &me, &K5).unwrap();
    assert_eq!((v["result"].as_str(), v["replaced"].as_str()), (Some("updated"), Some("the daemon user's copy")), "{v}");
    assert_ne!(std::fs::metadata(bin(&t, "k5")).unwrap().ino(), before, "a new file, not written through");
    assert_eq!(mode(&bin(&t, "k5")), 0o755);
    assert_eq!(std::fs::read_to_string(bin(&t, "k5")).unwrap(), cli_text());

    // The same current copy, someone else's (the caller's uid differs): as before.
    assert_eq!(refresh(&t, &K5)["result"], "unchanged");
}

/// 0.47.7 (review P2-4): a retired alias linked at the k5 program beside
/// the daemon (a file the daemon's user can rewrite) is tended like one at
/// the command: re-pointed (notice) or removed (tombstone). Root's own link
/// to a k5 program that is root's alone is left.
#[test]
fn a_retired_alias_linked_at_the_k5_program_is_tended() {
    let t = box_for("k5");
    let program = t.p("/home/k2/.local/bin/k5-cli");
    link(&t, "k2", &program.to_string_lossy());
    let v = refresh(&t, &K5);
    assert_eq!(v["aliases"], serde_json::json!([{"name": "k2", "result": "repointed", "from": program.to_string_lossy()}]), "{v}");
    assert_eq!(target(&t, "k2"), "/usr/local/bin/k5");

    let t = box_for("k5");
    link(&t, "k2", &program.to_string_lossy());
    let v = refresh(&t, &K5_TOMBSTONE);
    assert_eq!(v["aliases"][0]["result"], "removed", "{v}");
    assert!(std::fs::symlink_metadata(bin(&t, "k2")).is_err());

    let t = box_for("k5");
    let pkg = t.p("/usr/lib/k5/k5-cli");
    std::fs::create_dir_all(pkg.parent().unwrap()).unwrap();
    std::fs::write(&pkg, "#!/bin/sh\n").unwrap();
    for d in ["/", "/usr", "/usr/lib", "/usr/lib/k5"] {
        std::fs::set_permissions(t.p(d), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::set_permissions(&pkg, std::fs::Permissions::from_mode(0o755)).unwrap();
    link(&t, "k2", "/usr/lib/k5/k5-cli");
    let v = refresh(&t, &K5);
    assert_eq!(v["aliases"][0]["result"], "skipped", "{v}");
    assert_eq!(target(&t, "k2"), "/usr/lib/k5/k5-cli");
}
