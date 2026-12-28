use std::ffi::OsStr;
use std::path::Path;

use super::{LOGIN, check_version};

#[test]
fn only_version_2_keeps_accounts_apart() {
    for printed in [
        // What the real one prints.
        "opencode v2.6.7\n",
        "2.6.7\n",
        "v2.0.0",
        "opencode 2.7.0-beta.1",
    ] {
        assert_eq!(check_version(printed.as_bytes()), Ok(()), "{printed}");
    }
    for (printed, is) in [
        ("1.19.6\n", "this is version 1"),
        ("opencode v3.0.0", "this is version 3"),
        ("22.0.0", "this is version 22"),
        // The first number is that of the program.
        ("1.19.6 (needs 2.0.0)", "this is version 1"),
        ("", "this one does not say its version"),
        ("2", "this one does not say its version"),
        ("v.6", "this one does not say its version"),
    ] {
        let why = check_version(printed.as_bytes()).unwrap_err();
        assert!(why.ends_with(is), "{printed}: {why}");
        assert!(why.contains("`@opencode/cli`"), "{why}");
    }
    assert!(check_version(b"\xff").is_err());
}

#[test]
fn a_home_has_the_database_and_only_a_sign_in_gets_other_directories() {
    assert_eq!(
        (LOGIN.home, LOGIN.file),
        ("OPENCODE_DB", Some("opencode.db"))
    );
    let own = [("XDG_DATA_HOME", "data"), ("XDG_STATE_HOME", "state")];
    assert_eq!(LOGIN.signing, own);
    // Without the option, it would start a server and leave it.
    assert_eq!(LOGIN.sign_in, ["auth", "login", "--standalone"]);
    // An agent at work would pass it on to its commands.
    let mut variables = LOGIN.variables();
    assert!(variables.all(|name| !name.starts_with("XDG_")));
    // Nobody signs out, so nobody may say so.
    assert_eq!(LOGIN.sign_out, None);
}

#[test]
fn the_logins_of_the_user_are_where_their_variable_says() {
    let default = LOGIN.default.unwrap();
    let usual = "/home/me/.local/share/opencode";
    for (set, expected) in [
        (None, usual),
        (Some("/data"), "/data/opencode"),
        // The XDG specification ignores both.
        (Some("data"), usual),
        (Some(""), usual),
    ] {
        let path = default.path(Path::new("/home/me"), set.map(OsStr::new));
        assert_eq!(path, Path::new(expected), "{set:?}");
    }
}
