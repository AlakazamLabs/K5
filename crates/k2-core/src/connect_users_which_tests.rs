use super::super::*;
use crate::tunnel::test_support::with_temp_home;

const PW: &str = "password123";

/// A session goes on for its login, one from an older version too, and ends
/// when the login is removed. Another login's stays.
#[test]
fn a_session_goes_on_for_its_login_and_ends_with_it() {
    with_temp_home(|| {
        for name in ["one_c", "two_c"] {
            add_user(name, PW).expect("add");
        }
        let (one, two) = (create_session("one_c"), create_session("two_c"));
        assert_eq!(validate_session(&one).as_deref(), Some("one_c"));
        update_sessions(|s| {
            s.sessions.iter_mut().for_each(|r| r.login_id = None);
            Ok(())
        })
        .expect("saved as an older version does");
        assert!(session_is_live(&one) && session_is_live(&two));
        remove_user("one_c").expect("remove");
        assert!(!session_is_live(&one));
        assert_eq!(validate_session(&one), None);
        assert_eq!(validate_session(&two).as_deref(), Some("two_c"));
    });
}
