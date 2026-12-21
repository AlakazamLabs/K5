//! `POST /cli/db/sql` through the daemon's door: a client that closes its
//! connection stops its statement, over TCP and over an agent's own session
//! socket, and a request has a limit. The database is a stand-in that takes
//! the connection and never answers, so only the client's leaving ends it;
//! what a real Postgres does then is in `k2-sql`'s db_query/real_pg.rs.

use std::time::{Duration, Instant};

use crate::support::app_fixture;

use app_fixture::*;
use k2_daemon::sql::{cluster, ops, secrets::FileSecretStore};
use k2_sql::db_query::{MAX_BODY, ROUTE};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UnixStream};

/// A workspace with a database on record at `port`; the workspace's id.
async fn database_at(env: &Env, daemon: u16, port: u16) -> String {
    let ws = seed_ws(env, "queryws");
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        for t in ["sql_grants", "sql_databases", "sql_clusters", "sql_server"] {
            conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
        }
        conn.execute("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', 16, 'localhost', 1)", []).unwrap();
        let mut c = cluster::Cluster::layout(16, port, "created");
        c.role = "k2".into();
        c.state = "online".into();
        cluster::record_in(&conn, &c, true).unwrap();
    }
    // The route's own first answer installs the SQL host the create needs.
    let r = get(daemon, "/cli/db/list", OWNER, &format!("project={}", ws.id)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let id = ws.id.clone();
    let pg: &'static k2_sql::sysops::FakeSystemOps = Box::leak(Box::new(k2_sql::sysops::FakeSystemOps::baked()));
    tokio::task::spawn_blocking(move || ops::create_database(pg, &FileSecretStore::default(), &id, 1, None, None))
        .await
        .unwrap()
        .expect("create the database");
    ws.id
}

fn head(length: usize, auth: &str) -> String {
    format!("POST {ROUTE} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n{auth}Content-Length: {length}")
}

/// The run's connection to the stand-in; an answer that comes instead is the
/// test's failure.
async fn connects(pg: &TcpListener, client: &mut (impl AsyncReadExt + Unpin)) -> TcpStream {
    let mut said = vec![0u8; 4096];
    tokio::select! {
        c = pg.accept() => c.expect("accept").0,
        n = client.read(&mut said) => panic!("answered with no connection: {}", String::from_utf8_lossy(&said[..n.expect("read")])),
        () = tokio::time::sleep(Duration::from_secs(20)) => panic!("neither a connection nor an answer in 20 seconds"),
    }
}

/// The stand-in's end of a run: how long after `since` its connection closed.
async fn ends(mut pg: TcpStream, since: Instant) -> Duration {
    let mut buf = [0u8; 4096];
    let closed = async { while !matches!(pg.read(&mut buf).await, Ok(0) | Err(_)) {} };
    tokio::time::timeout(Duration::from_secs(60), closed).await.expect("the run ends");
    since.elapsed()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_query_stops_with_its_client_and_has_a_size() {
    let env = setup(&[]);
    let d = k2_daemon::test_harness::start(OWNER).await;
    k2_daemon::vault::boot(&k2_core::paths::k2_home());
    let pg = TcpListener::bind("127.0.0.1:0").await.expect("a stand-in");
    let ws = database_at(&env, d.port, pg.local_addr().unwrap().port()).await;
    let body = json!({ "project": ws, "sql": "SELECT 1", "timeout": 40 }).to_string();
    let auth = format!("Authorization: Bearer {OWNER}\r\n");
    let soon = Duration::from_secs(10);

    // Over TCP.
    let mut client = TcpStream::connect(("127.0.0.1", d.port)).await.expect("the daemon");
    client.write_all(format!("{}\r\n\r\n{body}", head(body.len(), &auth)).as_bytes()).await.expect("the request");
    let conn = connects(&pg, &mut client).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    let left = Instant::now();
    drop(client);
    let took = ends(conn, left).await;
    assert!(took < soon, "a client gone over TCP: the run went on for {took:?}");

    // Over a session's own socket, which hands the request on.
    k2_core::hook_config::set_port(d.port);
    let (mut client, mut server) = UnixStream::pair().expect("a pair");
    let (h, b) = (head(body.len(), &auth), body.clone().into_bytes());
    let handed = tokio::spawn(async move { k2_daemon::agent_isolation::forward_to_tcp(&mut server, &h, &b, "a-session", OWNER).await });
    let conn = connects(&pg, &mut client).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    let left = Instant::now();
    drop(client);
    let took = ends(conn, left).await;
    assert!(took < soon, "a client gone from a session's socket: the run went on for {took:?}");
    tokio::time::timeout(soon, handed).await.expect("the socket's side ends").expect("join");

    // A request over the limit is refused from its length alone.
    let mut client = TcpStream::connect(("127.0.0.1", d.port)).await.expect("the daemon");
    client.write_all(format!("{}\r\n\r\n{{", head(MAX_BODY + 1, &auth)).as_bytes()).await.expect("the request");
    let mut said = vec![0u8; 4096];
    let n = tokio::time::timeout(soon, client.read(&mut said)).await.expect("an answer at once").expect("read");
    let said = String::from_utf8_lossy(&said[..n]);
    assert!(said.starts_with("HTTP/1.1 413 ") && said.contains("too_large"), "{said}");
}
