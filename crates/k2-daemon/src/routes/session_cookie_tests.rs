use super::*;

const APP: &str = "Host: skin.studio.k2.dev\r\n";

fn head(lines: &str) -> String {
    format!("POST /cli/auth/logout HTTP/1.1\r\n{lines}\r\n")
}

#[test]
fn a_request_that_names_a_session_badly_still_names_one() {
    for (query, lines) in [
        ("token=ok", ""),
        ("token=", ""),
        ("token", ""),
        ("a=1&token=", ""),
        ("token=a%26b", ""),
        ("", "Authorization: Bearer ok\r\n"),
        ("", "authorization: bearer a&b\r\n"),
        ("", "Authorization: Bearer\r\n"),
        ("", "Authorization: Bearer \r\n"),
    ] {
        assert!(names_a_session(query, &head(lines)), "{query:?} {lines:?}");
    }
    for (query, lines) in [("", ""), ("a=token", "Cookie: k2_session=ok\r\n"), ("mytoken=1", ""), ("", "Authorization: Basic eDp5\r\n")] {
        assert!(!names_a_session(query, &head(lines)), "{query:?} {lines:?}");
    }
}

#[test]
fn a_logout_clears_the_cookie_unless_it_names_another_session() {
    for (secure, name) in [(true, "__Host-k2_session"), (false, "k2_session")] {
        let cookie = |v: &str| head(&format!("Cookie: {name}={v}\r\n"));
        let own = clear_lines(&cookie("aa11"), secure, "aa11");
        assert_eq!(own, http::session_cookie_clear_lines(secure));
        // The cookie is only ever set for the exact host: one shape to clear.
        assert!(!own.contains("Domain") && !http::session_cookie_set_value("aa11", secure, 9).contains("Domain"), "{own}");
        assert_eq!(clear_lines(&head(""), secure, "aa11"), own);
        assert_eq!(clear_lines(&cookie("bb22"), secure, "aa11"), "", "another tab's");
        assert_eq!(clear_lines(&cookie("bb22"), secure, ""), "", "nothing was ended");
        for lines in [APP.to_string(), format!("{APP}Cookie: {name}=aa11\r\n")] {
            assert_eq!(clear_lines(&head(&lines), secure, "aa11"), "", "an App's address: {lines}");
        }
    }
}

/// Both gates run on the cookie, and on an App's address there is nothing.
#[test]
fn only_this_server_s_own_page_signs_out_by_the_cookie() {
    let lo = Some(std::net::IpAddr::from([127, 0, 0, 1]));
    let facts = Facts::new(super::super::dispatcher::Ingress::Loopback, lo, &[]);
    let ask = |lines: &str| to_sign_out("POST", "/cli/auth/logout", &head(lines), &facts, false);
    let page = "Host: 127.0.0.1\r\nOrigin: http://127.0.0.1\r\nX-K2-Client: web\r\n";
    assert_eq!(ask(&format!("{page}Cookie: k2_session=aa11\r\n")).ok(), Some(Some("aa11".to_string())));
    assert_eq!(ask(page).ok(), Some(None), "no cookie");
    let refused = |lines: &str| ask(&format!("{lines}Cookie: k2_session=aa11\r\n")).expect_err(lines).body;
    assert!(refused("Host: 127.0.0.1\r\nOrigin: http://127.0.0.1\r\n").contains("csrf_required"));
    assert!(refused("Host: 127.0.0.1\r\nOrigin: https://elsewhere.example\r\nX-K2-Client: web\r\n").contains("origin_refused"));
    assert!(refused("Host: 127.0.0.1\r\nX-K2-Client: web\r\n").contains("origin_refused"), "a POST with no Origin");
    let on_app = format!("{APP}Origin: https://skin.studio.k2.dev\r\nX-K2-Client: web\r\nCookie: k2_session=aa11\r\n");
    assert_eq!(ask(&on_app).ok(), Some(None));
}
