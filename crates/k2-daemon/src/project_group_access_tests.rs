//! Every project route has a rule for agents, and a project's outsider gets
//! nothing from any of them.

use super::*;
use crate::routes::route_policy::ROUTES;
use crate::sidecar_routes::{AgentCaller, Caller};
use serde_json::{json, Value};

const PREFIX: &str = "/cli/project-group/";

fn workspace(label: &str) -> (String, String) {
    let id = uuid::Uuid::new_v4().to_string();
    let handle = format!("pga-{label}-{}", &id[..8]);
    k2_core::db::shared()
        .lock()
        .execute(
            "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
            rusqlite::params![id, handle, format!("/tmp/{handle}")],
        )
        .expect("project");
    (id, handle)
}

fn connect(a: &str, b: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::WorkspaceRelation::create(&conn, &uuid::Uuid::new_v4().to_string(), a, b, "collaborator").expect("connect");
}

fn agent(ws: &str) -> Caller {
    Caller::Agent(AgentCaller { project_id: ws.into(), map_key: Some(ws.into()), args: vec![], sandboxed: false })
}

fn tab(ws: &str) -> Caller {
    Caller::Shell { project_id: ws.into() }
}

fn post(path: &str, body: &Value, caller: &Caller) -> (String, Value) {
    let r = routes::dispatch_post_as(&format!("{PREFIX}{path}"), body.to_string().as_bytes(), caller, "test");
    (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{path}: {e}: {}", r.body)))
}

/// As both doors read: the stand-in answer, else the route's own.
fn get(path: &str, group: &str, caller: &Caller) -> (String, Value) {
    let path = format!("{PREFIX}{path}");
    let params: HashMap<String, String> = [("group".to_string(), group.to_string())].into();
    let r = routes::chat_read_refusal(&path, &params, caller).unwrap_or_else(|| routes::dispatch(&path, &params).expect("a project route"));
    (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{path}: {e}: {}", r.body)))
}

fn code(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or("")
}

fn members(gid: &str) -> Vec<String> {
    project_groups::list_members(gid).expect("members").into_iter().map(|m| m.workspace_id).collect()
}

/// All of a project a change could move.
fn state(gid: &str) -> String {
    let g = project_groups::get_group_by_id(gid);
    let views = project_groups::member_default_views(gid).expect("views");
    let messages = project_groups::list_messages(gid, None, Some(100)).expect("messages").messages;
    format!(
        "{g:?} {:?} {views:?} {:?} {:?} {:?}",
        members(gid),
        project_groups::list_dashboards(gid).expect("dashboards"),
        project_groups::get_group_icon(gid),
        messages.iter().map(|m| &m.body).collect::<Vec<_>>()
    )
}

struct Fx {
    _home: crate::test_support::TempHome,
    _db: k2_core::db::TestDbGuard,
    member: (String, String),
    outsider: (String, String),
    /// The member's project, its name, and its dashboard.
    gid: String,
    name: String,
    dash: String,
}

fn fx() -> Fx {
    let home = crate::test_support::TempHome::new();
    let db = k2_core::db::scoped_for_test();
    let (member, outsider) = (workspace("member"), workspace("outsider"));
    let name = format!("pga-{}", uuid::Uuid::new_v4());
    let gid = project_groups::create_group(&name).expect("project").id;
    project_groups::add_member(&gid, &member.0).expect("member");
    project_groups::post_message(&gid, "owner", "for members only").expect("a line");
    let dash = project_groups::list_dashboards(&gid).expect("dashboards")[0].id.clone();
    Fx { _home: home, _db: db, member, outsider, gid, name, dash }
}

impl Fx {
    /// A body every route finds what it needs in, for project `group`.
    fn body(&self, group: &str, workspace: &str) -> Value {
        json!({
            "group": group, "workspace": workspace, "name": format!("pga-new-{}", uuid::Uuid::new_v4()), "body": "let me in",
            "pinned": true, "sortOrder": 7, "dataUrl": "data:image/png;base64,AAAA", "color": "#112233", "view": "chatter",
            "dashboardId": self.dash, "layoutJson": { "version": 1, "panes": [] }, "order": [self.dash],
            "pane": { "kind": "htmlDoc", "workspaceId": self.member.0, "filePath": "/tmp/x.html" },
        })
    }
}

/// Walks the server's own route table, so a new project route without a rule
/// for agents is found here.
#[test]
fn every_project_route_answers_an_outsider_with_a_refusal_and_changes_nothing() {
    let f = fx();
    let before = state(&f.gid);
    let mut walked = 0;
    for r in ROUTES.iter().filter(|r| r.path.starts_with(PREFIX)) {
        let path = r.path.strip_prefix(PREFIX).expect("prefix");
        let rule = rule(r.path).unwrap_or_else(|| panic!("{}: say in project_group_access what an agent may do with it", r.path));
        for who in [agent(&f.outsider.0), tab(&f.outsider.0)] {
            for group in [&f.gid, &f.name, &f.name[..f.name.len() - 2].to_string()] {
                let mut answers = vec![];
                if r.get.is_some() {
                    answers.push(get(path, group, &who));
                }
                if r.post.is_some() {
                    answers.push(post(path, &f.body(group, &f.outsider.0), &who));
                }
                for (status, v) in answers {
                    walked += 1;
                    assert!(!v.to_string().contains("for members only") && !v.to_string().contains(&f.member.0), "{path}: {v}");
                    match (rule, path) {
                        // Its own are there: the walk makes some.
                        (Rule::OwnOnly, _) => assert!(status == "200 OK" && v["groups"].is_array() && !v.to_string().contains(&f.gid), "{path}: {v}"),
                        (Rule::Open, "create") => assert_eq!(status, "200 OK", "a project of its own: {v}"),
                        (Rule::Open, "read") => assert_eq!(status, "403 Forbidden", "people only: {v}"),
                        (Rule::Open, _) => panic!("{path}: why is it open to every agent?"),
                        _ => assert_eq!((status.as_str(), code(&v)), ("403 Forbidden", "not_a_member"), "{path}: {v}"),
                    }
                }
            }
        }
        assert_eq!(state(&f.gid), before, "{path} changed the project");
    }
    assert!(walked > 26 * 6, "{walked}");
}

#[test]
fn a_member_reads_and_changes_its_project() {
    let f = fx();
    let me = agent(&f.member.0);
    for path in ["show", "messages", "resources", "html-docs", "icon"] {
        assert_eq!(get(path, &f.name, &me).0, "200 OK", "{path}");
    }
    let listed = get("list", "", &me).1;
    assert_eq!(listed["groups"].as_array().expect("groups").iter().map(|g| g["id"].as_str().expect("id")).collect::<Vec<_>>(), [f.gid.as_str()]);
    for path in [
        "pin", "sort", "set-icon", "set-color", "set-default-view", "set-member-default-view", "set-poc", "msg", "dashboard/save-layout",
        "dashboard/rename", "dashboard/create", "dashboard/add-pane", "dashboard/remove-pane",
    ] {
        let (status, v) = post(path, &f.body(&f.name, &f.member.1), &me);
        assert_eq!(status, "200 OK", "{path}: {v}");
    }
    let all: Vec<String> = project_groups::list_dashboards(&f.gid).expect("dashboards").into_iter().map(|d| d.id).collect();
    let (status, v) = post("dashboard/reorder", &json!({ "group": f.gid, "order": all }), &me);
    assert_eq!(status, "200 OK", "{v}");
    let (status, v) = post("dashboard/delete", &json!({ "group": f.gid, "dashboardId": f.dash }), &me);
    assert_eq!(status, "200 OK", "{v}");
    let (status, v) = post("rename", &json!({ "group": f.gid, "name": "pga renamed" }), &me);
    assert_eq!((status.as_str(), v["name"].as_str()), ("200 OK", Some("pga renamed")), "{v}");
    let (status, v) = post("delete", &json!({ "group": f.gid }), &me);
    assert_eq!(status, "200 OK", "{v}");
    assert!(project_groups::get_group_by_id(&f.gid).is_none());
}

#[test]
fn an_app_pass_and_an_api_session_read_no_project_and_people_read_all() {
    let f = fx();
    for path in ["list", "show", "messages", "resources", "html-docs", "icon"] {
        for c in [Caller::WrongCredential, Caller::Invalid] {
            let (status, v) = get(path, &f.gid, &c);
            assert_eq!(status, "403 Forbidden", "{path}: {c:?}: {v}");
        }
        for c in [Caller::Owner, Caller::Login { username: "pat".into() }] {
            let (status, v) = get(path, &f.gid, &c);
            assert_eq!(status, "200 OK", "{path}: {c:?}: {v}");
            assert!(path != "list" || v.to_string().contains(&f.gid), "{v}");
        }
    }
}

#[test]
fn current_membership_is_what_counts() {
    let f = fx();
    let (maker, _) = workspace("maker");
    connect(&maker, &f.outsider.0);
    let (status, made) = post("create", &json!({ "name": "pga made" }), &agent(&maker));
    let gid = made["id"].as_str().expect("id").to_string();
    assert_eq!((status.as_str(), made["memberCount"].as_i64(), made["pocWorkspaceId"].as_str()), ("200 OK", Some(1), Some(maker.as_str())), "{made}");
    assert!(made["note"].as_str().is_some_and(|n| n.contains("point of contact") && n.contains("project poc \"pga made\"")), "{made}");
    // It adds a colleague, hands over and is taken out: now it's a stranger.
    for (path, ws) in [("add-member", &f.outsider.0), ("set-poc", &f.outsider.0), ("remove-member", &maker)] {
        let (status, v) = post(path, &json!({ "group": gid, "workspace": ws }), &agent(&maker));
        assert_eq!(status, "200 OK", "{path}: {v}");
    }
    let (status, v) = post("add-member", &json!({ "group": gid, "workspace": maker }), &agent(&maker));
    assert_eq!((status.as_str(), code(&v)), ("403 Forbidden", "not_a_member"), "{v}");
    assert_eq!(get("show", &gid, &agent(&maker)).0, "403 Forbidden");
    assert_eq!(members(&gid), [f.outsider.0.clone()]);
    // A project a person makes starts empty.
    let (_, v) = post("create", &json!({ "name": "pga by a person" }), &Caller::Owner);
    assert_eq!((v["memberCount"].as_i64(), v.get("note")), (Some(0), None), "{v}");
}

#[test]
fn a_member_adds_whom_it_is_connected_to() {
    let f = fx();
    let me = agent(&f.member.0);
    let add = |ws: &str, who: &Caller| post("add-member", &json!({ "group": f.name, "workspace": ws }), who);
    for name in [f.outsider.0.clone(), f.outsider.1.clone(), format!("/tmp/{}", f.outsider.1)] {
        let (status, v) = add(&name, &me);
        assert_eq!((status.as_str(), code(&v)), ("403 Forbidden", crate::comms::NOT_CONNECTED), "{name}: {v}");
        assert!(v["error"]["hint"].as_str().is_some_and(|h| h.contains(&format!("connections add {}", f.outsider.1))), "{v}");
    }
    assert_eq!(members(&f.gid), [f.member.0.clone()]);
    assert_eq!(add("no-such-workspace-pga", &me).0, "404 Not Found");

    connect(&f.outsider.0, &f.member.0);
    let (status, v) = add(&f.outsider.1, &me);
    assert_eq!((status.as_str(), v["alreadyMember"].as_bool()), ("200 OK", Some(false)), "{v}");
    assert_eq!(members(&f.gid), [f.member.0.clone(), f.outsider.0.clone()]);

    // Whom a person added stays, and naming it again is no new addition.
    let (stranger, _) = workspace("stranger");
    assert_eq!(add(&stranger, &Caller::Owner).0, "200 OK", "people add anyone");
    let (status, v) = add(&stranger, &me);
    assert_eq!((status.as_str(), v["alreadyMember"].as_bool()), ("200 OK", Some(true)), "{v}");
}

/// The hire's record as the hire routes write it.
fn hired(actor: &str, by: &str, ws: &(String, String)) {
    let caller = k2_core::hire::HireCaller::Agent { workspace_id: by.to_string() };
    crate::hire_routes::ledger_hire(&caller, actor, &ws.0, &ws.1, &format!("/tmp/{}", ws.1), "/cli/agents/hire");
}

#[test]
fn an_agent_hired_from_the_workspace_counts_as_connected() {
    let f = fx();
    let me = &f.member.0;
    k2_core::workspace::settings::set_agents_can_hire_agents(me, true).expect("may hire");
    let (by_agent, by_tab, by_other) = (workspace("by-agent"), workspace("by-tab"), workspace("by-other"));
    hired(&format!("agent:{me}"), me, &by_agent);
    hired(&format!("shell:{me}"), me, &by_tab);
    hired(&format!("agent:{}", f.outsider.0), &f.outsider.0, &by_other);
    let add = |ws: &str, who: &Caller| post("add-member", &json!({ "group": f.gid, "workspace": ws }), who);

    for who in [agent(me), tab(me)] {
        let (status, v) = add(&by_other.0, &who);
        assert_eq!((status.as_str(), code(&v)), ("403 Forbidden", "not_connected"), "another's hire: {v}");
    }
    let (status, v) = add(&by_tab.0, &agent(me));
    assert_eq!((status.as_str(), code(&v)), ("403 Forbidden", "not_connected"), "a person's hire isn't the agent's: {v}");
    assert_eq!(add(&by_tab.0, &tab(me)).0, "200 OK");
    assert_eq!(add(&by_agent.0, &agent(me)).0, "200 OK");
    assert_eq!(members(&f.gid), [me.clone(), by_tab.0, by_agent.0.clone()]);

    // The switch off: who is in stays, a new addition asks.
    k2_core::workspace::settings::set_agents_can_hire_agents(me, false).expect("may not");
    let later = workspace("later");
    hired(&format!("agent:{me}"), me, &later);
    assert_eq!(code(&add(&later.0, &agent(me)).1), "not_connected");
    assert!(members(&f.gid).contains(&by_agent.0));
}

#[test]
fn a_prefix_two_projects_share_names_only_the_agents_own() {
    let f = fx();
    for n in ["pga-same one", "pga-same two", "pga-same secret"] {
        project_groups::create_group(n).expect("project");
    }
    for n in ["pga-same one", "pga-same two"] {
        project_groups::add_member(&project_groups::resolve_group(n).expect("id"), &f.member.0).expect("member");
    }
    let (_, v) = get("show", "pga-same", &agent(&f.member.0));
    assert_eq!(code(&v), "ambiguous_id", "{v}");
    let text = v.to_string();
    assert!(text.contains("pga-same one") && text.contains("pga-same two") && !text.contains("secret"), "{text}");
    let (status, v) = get("show", "pga-same", &agent(&f.outsider.0));
    assert_eq!(status, "404 Not Found", "{v}");
    assert!(!v.to_string().contains("pga-same one"), "{v}");
}

#[test]
fn what_was_asked_about_is_what_is_changed() {
    let f = fx();
    let body = json!({ "group": f.name, "workspace": f.member.1 }).to_string();
    let run = change(&format!("{PREFIX}add-member"), body.as_bytes(), &f.member.0, false).unwrap_or_else(|r| panic!("{}", r.body));
    assert_eq!(serde_json::from_slice::<Value>(&run).expect("json"), json!({ "group": f.gid, "workspace": f.member.0 }));
}
