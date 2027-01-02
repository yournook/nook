use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::Duration;

use nook_test_support::TempHome;
use tokio::process::Command;

use super::{Environment, TASK_VARIABLES, TaskId, TaskVariables};

fn base() -> Environment {
    [
        ("HOME", "/home/me"),
        ("PATH", "/usr/bin:/bin"),
        ("LANG", "C"),
    ]
    .into_iter()
    .collect()
}

fn overrides(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

#[test]
fn changing_adding_or_removing_a_variable_changes_the_hash() {
    let changed = base().with_overrides(&overrides(&[("LANG", "en_US.UTF-8")]));
    let added = base().with_overrides(&overrides(&[("EXTRA", "")]));
    let removed: Environment = [("HOME", "/home/me"), ("PATH", "/usr/bin:/bin")]
        .into_iter()
        .collect();
    for other in [changed, added, removed] {
        assert_ne!(other.hash(), base().hash(), "{other:?}");
    }
    let a: Environment = [("AB", "C")].into_iter().collect();
    let b: Environment = [("A", "BC")].into_iter().collect();
    assert_ne!(a.hash(), b.hash());
}

#[test]
fn task_variables_do_not_affect_the_hash() {
    let with_task = base().with_overrides(&overrides(&TASK_VARIABLES.map(|name| (name, "x"))));
    assert_eq!(with_task.hash(), base().hash());
}

#[test]
fn the_temporary_directory_of_a_task_is_its_tmpdir_unless_the_project_sets_one() {
    let project = "app".parse().unwrap();
    let task = TaskVariables {
        id: TaskId::new(1).unwrap(),
        worktree: Path::new("/w"),
        project: &project,
        branch: "b",
        check: None,
    };
    let tmpdir = |environment: &Environment| {
        let mut command = Command::new("true");
        environment.apply(&mut command, &task);
        let set = command.as_std().get_envs();
        let mut set = set.filter(|(name, _)| *name == "TMPDIR");
        set.next().and_then(|(_, value)| Some(value?.to_owned()))
    };
    let variables = [("LANG", "C"), ("TMPDIR", "/shared")];
    let login: Environment = variables.into_iter().collect();
    assert_eq!(tmpdir(&login), Some("/shared".into()));

    let own = login.with_temporary("/n/tmp/app/7".into());
    assert_eq!(tmpdir(&own), Some("/n/tmp/app/7".into()));
    assert_eq!(own.hash(), login.hash());
    let with_other = own.with_overrides(&overrides(&[("LANG", "C")]));
    assert_eq!(tmpdir(&with_other), Some("/n/tmp/app/7".into()));
    let by_project = login.with_overrides(&overrides(&[("TMPDIR", "/ram")]));
    let by_project = by_project.with_overrides(&overrides(&[("LANG", "C")]));
    let by_project = by_project.with_temporary("/n/tmp/app/7".into());
    assert_eq!(tmpdir(&by_project), Some("/ram".into()));
}

#[test]
fn an_agent_finds_the_daemon_that_started_it_and_a_build_for_developers_no_other_one() {
    let data_dir = |profile: Option<&str>, dir: &str, is_named| {
        let profile = profile.map(|named| ("NOOK_DATA_DIR", named));
        let login: Environment = profile.into_iter().chain([("HOME", "/home/me")]).collect();
        let environment = login.with_data_in(Path::new(dir), is_named);
        let named = environment.variables().get(OsStr::new("NOOK_DATA_DIR"));
        named.map(|dir| dir.to_str().unwrap().to_owned())
    };
    let in_home = "/home/me/.nook";
    assert_eq!(data_dir(None, in_home, false), None);
    assert_eq!(data_dir(None, in_home, true).as_deref(), Some(in_home));
    for profile in [None, Some("/other"), Some("/n")] {
        assert_eq!(data_dir(profile, "/n", true).as_deref(), Some("/n"));
    }
    // The daemon was started without the variable of the profile.
    let found = data_dir(Some("/other"), in_home, false);
    assert_eq!(found.as_deref(), Some(in_home));
}

#[test]
fn a_value_has_the_number_0_outside_of_any_task() {
    let database = ("DATABASE", "nook-$NOOK_TASK_ID-$NOOK_PROJECT");
    let environment: Environment = [database].into_iter().collect();
    let mut command = std::process::Command::new("true");
    environment.apply_outside_tasks(&mut command, "app");
    let mut set = command
        .get_envs()
        .filter_map(|(name, value)| Some((name, value?)));
    assert_eq!(
        set.next(),
        Some(("DATABASE".as_ref(), "nook-0-app".as_ref()))
    );
    assert_eq!(set.next(), None);
}

/// What a profile prints comes before the environment.
#[tokio::test]
async fn nothing_that_the_profile_of_the_shell_prints_is_a_variable() {
    let home = TempHome::new();
    let shell = home.path().join("shell");
    let prints = r"printf 'Welcome to this computer\0NOISE=1\0'";
    let script = format!("#!/bin/sh\n{prints}\nexec /bin/sh -c \"$3\"\n");
    std::fs::write(&shell, script).unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();

    let found = Environment::from_shell(&shell, Duration::from_secs(60)).await;

    let found = found.unwrap();
    assert!(found.variables().contains_key(OsStr::new("PATH")));
    assert!(!found.variables().contains_key(OsStr::new("NOISE")));
}
