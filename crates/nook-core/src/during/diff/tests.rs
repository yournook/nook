use std::fs;
use std::sync::Arc;
use std::time::Duration;

use nook_test_support::{TempHome, TestRepo};

use super::{Preparation, Source};
use crate::config;
use crate::error::describe;
use crate::event::{BuiltOn, Event, UpdateConflict};
use crate::refs::GitSettings;
use crate::store::fixture::{Fixture, created};
use crate::task_git::TaskGit;
use crate::task_git::fixture::{Fixture as WithSubmodules, SUBMODULES};

#[test]
fn the_diff_has_all_work_since_the_base_commit_and_changes_nothing() {
    let (fixture, home) = (Fixture::new(), TempHome::new());
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write(".gitignore", "ignored\n").write("edited", "a\n");
    let base = repo.write("untouched", "a\n").commit("initial commit");
    repo.write("committed", "x\n").commit("by the agent");
    repo.write("staged", "x\n").git(&["add", "staged"]);
    repo.write("edited", "b\n").write("new", "x\n");
    repo.write("ignored", "x\n").write("copied", "x\n");

    let config = config::Worktree {
        base: None,
        setup: None,
        setup_timeout: Duration::from_mins(1),
        copy: vec!["copied".into()],
        shared: Vec::new(),
    };
    let mut store = fixture.open();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    let git = Arc::new(TaskGit::open(repo.path(), home.path().join("index")).unwrap());
    let settings = Arc::new(GitSettings::read(&git).unwrap());
    let dir = home.path().join("during");
    let source = Source {
        git: &git,
        settings: &settings,
        base_commit: &base,
        config: &config,
        dir: dir.clone(),
    };
    // Left by an earlier one.
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("left"), "").unwrap();
    let before = || {
        let index = fs::read(repo.path().join(".git/index")).unwrap();
        let objects = repo.git(&["count-objects", "-v"]);
        (index, objects, repo.head())
    };
    let was = before();

    let preparation = Preparation::new(&store, id, &source, false).unwrap();
    let diff = preparation.run().unwrap().unwrap();

    assert_eq!(before(), was);
    assert!(!dir.join("left").exists());
    let path = diff.path();
    let files = repo.git(&["apply", "--numstat", path.to_str().unwrap()]);
    let expected = "1\t0\tcommitted\n1\t1\tedited\n1\t0\tnew\n1\t0\tstaged";
    assert_eq!(files, expected);
    drop(diff);
    assert!(!dir.exists());
}

/// Only the index of the worktree has what others changed there.
#[test]
fn the_diff_during_a_merge_in_a_sparse_checkout_has_no_changes_of_others() {
    for mode in [
        &["sparse-checkout", "set", "--cone", "app"][..],
        &["sparse-checkout", "set", "--no-cone", "/*", "!/other/"],
    ] {
        let (fixture, home) = (Fixture::new(), TempHome::new());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user().write("other/file", "a\n");
        let base = repo.write("code", "a\n").commit("initial commit");
        repo.git(&["switch", "--quiet", "--create", "others"]);
        let others = repo.write("other/file", "theirs\n").commit("others");
        repo.git(&["switch", "--quiet", "--detach", &base]);
        repo.git(mode);
        repo.write("code", "mine\n").git(&["add", "code"]);
        repo.git(&["commit", "--quiet", "--message", "mine"]);
        repo.git(&["merge", "--quiet", "--no-commit", &others]);

        let config = config::Worktree {
            base: None,
            setup: None,
            setup_timeout: Duration::from_mins(1),
            copy: Vec::new(),
            shared: Vec::new(),
        };
        let git = Arc::new(TaskGit::open(repo.path(), home.path().join("index")).unwrap());
        let source = Source {
            git: &git,
            settings: &Arc::new(GitSettings::read(&git).unwrap()),
            base_commit: &base,
            config: &config,
            dir: home.path().join("during"),
        };
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;

        // Nook did not ask for it yet. The diff would say that the task takes it back.
        let preparation = Preparation::new(&store, id, &source, false).unwrap();
        let error = describe(&preparation.run().unwrap_err());
        let says = "a change of other/file is staged but not committed";
        assert!(error.contains(says), "{error}");

        let conflict = UpdateConflict {
            commit: base.clone(),
            built_on: BuiltOn {
                start: others,
                of: Vec::new(),
                from_github: None,
            },
            files: Vec::new(),
            base: None,
            taken_in: None,
            left_in: None,
            not_asked: None,
        };
        let conflict = Event::UpdateConflicted(Box::new(conflict));
        store.record(id, conflict).unwrap();

        let preparation = Preparation::new(&store, id, &source, false).unwrap();
        let diff = preparation.run().unwrap().unwrap();

        let diff = fs::read_to_string(diff.path()).unwrap();
        assert!(diff.contains("+mine"), "{diff}");
        assert!(!diff.contains("other/file"), "{diff}");
    }
}

/// Git would run it to see whether something in there is not committed.
#[test]
fn no_program_of_a_submodule_runs_for_the_diff_and_another_commit_in_one_is_in_it() {
    for submodule in SUBMODULES {
        let (store, fixture) = (Fixture::new(), WithSubmodules::new());
        let (home, repo) = (fixture.home.path(), &fixture.repo);
        let base = repo.head();
        let config = config::Worktree {
            base: None,
            setup: None,
            setup_timeout: Duration::from_mins(1),
            copy: Vec::new(),
            shared: Vec::new(),
        };
        let mut store = store.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        let git = Arc::new(fixture.git());
        let settings = Arc::new(GitSettings::read(&git).unwrap());
        let commit = fixture.commit_in("sub");
        repo.write(format!("{submodule}/file"), "y\n");
        fixture.has_run();

        let source = Source {
            git: &git,
            settings: &settings,
            base_commit: &base,
            config: &config,
            dir: home.join("during"),
        };
        let preparation = Preparation::new(&store, id, &source, false).unwrap();
        let diff = preparation.run().unwrap().unwrap();

        assert!(!fixture.has_run(), "{submodule}");
        let diff = fs::read_to_string(diff.path()).unwrap();
        let line = format!("\n+Subproject commit {commit}\n");
        assert!(diff.contains(&line), "{diff}");
        repo.git(&["status"]);
        assert!(fixture.has_run(), "git alone runs it");
    }
}
