mod common;

use nook_test_support::TempHome;

#[test]
fn temp_home_path_is_at_most_40_bytes() {
    let home = TempHome::new();
    let length = home.path().as_os_str().len();
    assert!(length <= 40, "{length} bytes: {}", home.path().display());
}

/// `scripts/mutants.sh` finds what killed tests left in the directory that it names.
#[test]
fn temp_home_is_in_the_directory_that_nook_test_tmp_names() {
    if let Some(parent) = std::env::var_os("NOOK_TEST_TMP_INNER") {
        assert_eq!(
            TempHome::new().path().parent(),
            Some(std::path::Path::new(&parent))
        );
        return;
    }
    let parent = TempHome::new();
    let name = "temp_home_is_in_the_directory_that_nook_test_tmp_names";
    let output = common::run_test_in_child(name, |command| {
        command
            .env("NOOK_TEST_TMP", parent.path())
            .env("NOOK_TEST_TMP_INNER", parent.path());
    });
    common::assert_child_passed(&output);
}

#[test]
fn socket_path_in_the_temp_home_fits_a_macos_socket() {
    let home = TempHome::new();
    let socket = home.nook_dir().join("daemon.sock");
    let length = socket.as_os_str().len();
    assert!(length < 104, "{length} bytes: {}", socket.display());
}

#[test]
fn temp_home_path_has_no_symbolic_links() {
    let home = TempHome::new();
    assert_eq!(home.path().canonicalize().unwrap(), home.path());
}

#[test]
fn nook_dir_is_inside_the_home_and_not_created() {
    let home = TempHome::new();
    assert_eq!(home.nook_dir(), home.path().join(".nook"));
    assert!(!home.nook_dir().exists());
}

#[test]
fn temp_home_is_removed_on_drop() {
    let home = TempHome::new();
    let path = home.path().to_owned();
    std::fs::write(path.join("file"), "x").unwrap();
    drop(home);
    assert!(!path.exists());
}

#[test]
fn command_environment_is_isolated_from_the_parent() {
    let output = common::run_test_in_child("command_environment_inner", |command| {
        command
            .env("NOOK_TEST_POLLUTED", "1")
            .env("NOOK_LOG", "debug")
            .env("GIT_DIR", "/nonexistent")
            .env("GIT_CONFIG_COUNT", "1")
            .env("XDG_CONFIG_HOME", "/nonexistent");
    });
    common::assert_child_passed(&output);
}

#[test]
fn command_environment_inner() {
    if std::env::var_os("NOOK_TEST_POLLUTED").is_none() {
        return;
    }
    let home = TempHome::new();
    let output = home.command("env").output().unwrap();
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    let vars: std::collections::BTreeMap<&str, &str> = text
        .lines()
        .filter_map(|line| line.split_once('='))
        .collect();

    assert_eq!(vars["HOME"], home.path().to_str().unwrap());
    let xdg = home.path().join(".config");
    assert_eq!(vars["XDG_CONFIG_HOME"], xdg.to_str().unwrap());
    assert!(!vars.contains_key("NOOK_LOG"), "{text}");
    assert!(!vars.contains_key("GIT_DIR"), "{text}");
    assert!(!vars.contains_key("GIT_CONFIG_COUNT"), "{text}");
    assert_eq!(vars["GIT_CONFIG_GLOBAL"], "/dev/null");
    assert_eq!(vars["GIT_CONFIG_SYSTEM"], "/dev/null");
}

#[test]
fn register_project_appends_entries_in_the_format_from_before_display_names() {
    let home = TempHome::new();
    for name in ["one", "two"] {
        std::fs::create_dir_all(home.path().join(name).join(".git")).unwrap();
    }

    home.register_project("app", &home.path().join("one"));
    home.register_project("web", &home.path().join("two"));

    let root = home.path().display();
    assert_eq!(
        std::fs::read_to_string(home.nook_dir().join("projects.toml")).unwrap(),
        format!(
            "[projects.app]\ngit_dir = \"{root}/one/.git\"\n\n\
             [projects.web]\ngit_dir = \"{root}/two/.git\"\n\n"
        )
    );
}
