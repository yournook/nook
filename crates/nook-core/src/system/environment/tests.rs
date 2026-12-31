use std::collections::BTreeMap;
use std::path::Path;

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
    // Moving text between a name and its value is a change too.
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
    // Also if something else is added after the settings of the project.
    let by_project = login.with_overrides(&overrides(&[("TMPDIR", "/ram")]));
    let by_project = by_project.with_overrides(&overrides(&[("LANG", "C")]));
    let by_project = by_project.with_temporary("/n/tmp/app/7".into());
    assert_eq!(tmpdir(&by_project), Some("/ram".into()));
}

#[test]
fn a_value_has_the_number_0_outside_of_any_task() {
    let database = ("DATABASE", "nook-$NOOK_TASK_ID-$NOOK_PROJECT");
    let environment: Environment = [database].into_iter().collect();
    let mut command = std::process::Command::new("true");
    environment.apply_outside_tasks(&mut command, &"app".parse().unwrap());
    let mut set = command
        .get_envs()
        .filter_map(|(name, value)| Some((name, value?)));
    assert_eq!(
        set.next(),
        Some(("DATABASE".as_ref(), "nook-0-app".as_ref()))
    );
    assert_eq!(set.next(), None);
}
