//! `_admin_agent_me` (`cli/src/admin-agent.sh`): does this session see the
//! K5 Admin Agent's commands? The request of [`Kind::Cards`] (connect 1 s,
//! at most 1 s, one try) for another route.

use super::{Channel, Client, Error, Kind, Response};
use std::time::Instant;

/// Where `_admin_agent_me` asks.
pub const ENDPOINT: &str = "/cli/admin-agent/me";

impl Client {
    /// `_admin_agent_me`'s request: the GET of [`ENDPOINT`], on the cell
    /// socket when [`Client::has_cell_socket`], else over TCP, as
    /// [`Client::permission_enabled`] sends its own. The caller reads the
    /// answer. Needs a passport.
    pub fn admin_agent_me(&mut self) -> Result<Response, Error> {
        let channel = if self.has_cell_socket() {
            Channel::Uds
        } else {
            Channel::Tcp
        };
        self.run(Kind::Cards, channel, ENDPOINT, &[], &[], Instant::now())
            .map_err(|f| f.error)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::*;
    use super::ENDPOINT;

    /// `_admin_agent_me`'s GET: the passport as Bearer on either channel,
    /// no query; one try, connect 1 s, at most 1 s.
    #[test]
    fn the_admin_agent_me_get() {
        assert_eq!(Kind::Cards.connect_timeout(), Duration::from_secs(1));
        assert!(Kind::Cards.once());
        let c = Client::new(
            "127.0.0.1",
            9,
            "/p",
            Auth::Passport {
                passport: Passport::new("s.x").unwrap(),
                sock: Some(PathBuf::from("/tmp/k5-admin.sock")),
            },
        );
        assert_eq!(c.max_time(Kind::Cards), Duration::from_secs(1));
        for channel in [Channel::Uds, Channel::Tcp] {
            let (_, r) = c.build(Kind::Cards, channel, ENDPOINT, &[], &[]).unwrap();
            assert_eq!(
                (r.method, r.target.as_str()),
                (Method::Get, "/cli/admin-agent/me")
            );
            assert!(r.body.is_none());
            let names: Vec<&str> = r.headers.iter().map(|(n, _)| n.as_str()).collect();
            assert_eq!(names, ["Authorization", VERSION_HEADER, VIA_HEADER]);
            assert_eq!(r.headers[0].1, "Bearer s.x");
        }
        let shell = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../cli/src/admin-agent.sh"),
        )
        .unwrap();
        for line in [
            r#"_k2_cfg_add header "Authorization: Bearer ${SCOPED_TOKEN}""#,
            r#"out="$(_K2_CURL_TRIES=1 _k2_curl "$_K2_CFG" -s -G --unix-socket "$sock" "http://localhost/cli/admin-agent/me" \"#,
            r#"_k2_cfg_auth "$SCOPED_TOKEN""#,
            r#"_k2_daemon_base base; out="$(_K2_CURL_TRIES=1 _k2_curl "$_K2_CFG" -s -G "${base}/cli/admin-agent/me" \"#,
            r#"--connect-timeout 1 --max-time 1 -w $'\n%{http_code}' 2>/dev/null)" || out="""#,
        ] {
            assert!(
                shell.contains(line),
                "_admin_agent_me's request moved: {line}"
            );
        }
    }
}
