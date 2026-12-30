use super::{DisplayName, ProjectName};

fn name(name: &str) -> ProjectName {
    name.parse().unwrap()
}

#[test]
fn valid_names_are_accepted() {
    for valid in ["a", "my-app", "app_2", "v1.0", "0day", &"a".repeat(64)] {
        assert!(valid.parse::<ProjectName>().is_ok(), "{valid:?}");
    }
}

#[test]
fn invalid_names_are_rejected() {
    for invalid in [
        "",
        ".",
        "..",
        ".hidden",
        "-x",
        "_x",
        "App",
        "a/b",
        "a b",
        "名前",
        &"a".repeat(65),
    ] {
        let message = invalid.parse::<ProjectName>().unwrap_err().to_string();
        assert!(
            message.starts_with(&format!("invalid project name {invalid:?}: ")),
            "{message}"
        );
    }
}

#[test]
fn display_names_may_hold_anything_but_control_characters() {
    for valid in ["Shop API", " padded ", "名前", "a/b", "App.v2 (old)", "x"] {
        assert_eq!(valid.parse::<DisplayName>().unwrap().as_str(), valid);
    }
    for (invalid, reason) in [
        ("", "it is blank"),
        ("  \t ", "it is blank"),
        ("\u{3000}", "it is blank"),
        ("a\nb", "it contains a control character"),
        ("a\u{1b}[31m", "it contains a control character"),
        ("\u{7f}x", "it contains a control character"),
    ] {
        assert_eq!(
            invalid.parse::<DisplayName>().unwrap_err().to_string(),
            format!("invalid project name {invalid:?}: {reason}")
        );
    }
    assert_eq!(DisplayName::from(&name("app-k3x9")).as_str(), "app-k3x9");
}

#[test]
fn a_display_name_made_from_a_folder_is_always_valid() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    for (folder, expected) in [
        (OsStr::new("My App"), "My App"),
        (OsStr::new("日本語"), "日本語"),
        (OsStr::new("a\nb"), "a\u{FFFD}b"),
        (OsStr::from_bytes(b"caf\xe9"), "caf\u{FFFD}"),
        (OsStr::new("  "), "project"),
        (OsStr::new(""), "project"),
    ] {
        assert_eq!(DisplayName::from_folder(folder).as_str(), expected);
    }
}
