use nook_test_support::{TempHome, TestRepo};

use super::*;
use crate::records::store::fixture::{Fixture, created};

/// The start that is recorded for a branch at the second of three commits, after Nook was
/// about to make it at each of `starts`: a number of a commit, or 9 for one that is gone.
fn recorded(starts: &[usize]) -> Option<usize> {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let commits = ["one", "two", "three"].map(|name| repo.write(name, "x\n").commit(name));
    let commit = |number: &usize| match commits.get(*number) {
        Some(commit) => commit.clone(),
        None => "1".repeat(40),
    };
    let mut store = Fixture::new().open();
    let mut created = created("nook/1");
    created.worktree = home.path().join("worktree");
    let task = store.create_task(|_| created).unwrap();
    for start in starts {
        let built_on = BuiltOn {
            start: commit(start),
            of: Vec::new(),
            from_github: None,
        };
        store.record_start_found(task.id, built_on).unwrap();
    }
    assert_eq!(
        complete(&mut store, repo.path(), &task, None)
            .unwrap()
            .base_commit,
        None,
        "there is no worktree yet"
    );
    let path = task.worktree.to_str().unwrap();
    repo.git(&["worktree", "add", "-q", "-b", "nook/1", path, &commits[1]]);

    let history = complete(&mut store, repo.path(), &task, None).unwrap();

    // Once it is recorded, that stays.
    let events = store.events(task.id).unwrap();
    let again = complete(&mut store, repo.path(), &task, None).unwrap();
    assert_eq!(again.base_commit, history.base_commit);
    if history.base_commit.is_some() {
        assert_eq!(store.events(task.id).unwrap(), events);
    }
    let base_commit = history.base_commit?;
    commits.iter().position(|commit| *commit == base_commit)
}

#[test]
fn a_branch_started_at_the_newest_start_that_it_has() {
    for (starts, expected) in [
        (&[1][..], Some(1)),
        (&[0, 1], Some(1)),
        (&[1, 0], Some(1)),
        (&[0, 1, 0, 2], Some(1)),
        (&[1, 2], Some(1)),
        (&[1, 9], Some(1)),
        (&[2, 9], None),
        (&[], None),
    ] {
        assert_eq!(recorded(starts), expected, "{starts:?}");
    }
}
