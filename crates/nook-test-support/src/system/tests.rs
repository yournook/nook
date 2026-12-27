use std::os::unix::fs::symlink;
use std::process::Command;

use super::{SYSTEM, chosen_tools, path_with_git_of, system_path};
use crate::{TempHome, stdout_of, write_executable};

#[test]
fn the_git_that_the_system_would_start_comes_first() {
    let home = TempHome::new();
    let xcrun = home.path().join("xcrun");
    let asks = "[ \"$*\" = '--find git' ] || exit 1";
    for (answers, path) in [
        ("echo /tools/bin/git", "/tools/bin:/usr/bin:/bin"),
        ("echo /tools/bin/git; exit 1", SYSTEM),
        ("echo no such tool", SYSTEM),
    ] {
        write_executable(&xcrun, &format!("#!/bin/sh\n{asks}\n{answers}\n"));
        assert_eq!(path_with_git_of(&xcrun), path, "{answers}");
    }

    assert_eq!(path_with_git_of(&home.path().join("none")), SYSTEM);
}

#[test]
fn other_developer_tools_have_another_name() {
    let home = TempHome::new();
    let link = home.path().join("link");
    assert_eq!(chosen_tools(&link, None), "");

    symlink("/Applications/Xcode-1.app", &link).unwrap();

    assert_eq!(chosen_tools(&link, None), "_Applications_Xcode_1_app");
    assert_eq!(chosen_tools(&link, Some("/own".into())), "_own");
}

#[test]
fn it_is_the_same_git() {
    let version = |path: &str| {
        let mut git = Command::new("git");
        let output = git.env("PATH", path).arg("version").output().unwrap();
        assert!(output.status.success(), "{path}: {output:?}");
        stdout_of(&output)
    };

    assert_eq!(version(system_path()), version(SYSTEM));
    assert!(system_path().ends_with(SYSTEM), "{}", system_path());
}
