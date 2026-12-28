//! Tests of what is merged. Whole runs are in `scheduler/follow/tests/take_in.rs` and
//! `scheduler/take_in_tests.rs`. They protect `docs/task-model.md#the-base-branch-before-the-gates`.

use std::fs;

use nook_test_support::{FakeGitHub, TempHome, TestRepo, write_executable};

use super::*;
use crate::earlier::event::{Taken, UpdateConflict};
use crate::event::FileChange;
use crate::logging::logged;

fn changes(files: &[&str]) -> DiffSummary {
    let files = files.iter().map(|path| FileChange {
        path: (*path).to_owned(),
        is_new: false,
        added: Some(1),
        deleted: Some(0),
    });
    DiffSummary {
        base_commit: "ba5e".to_owned(),
        files: files.collect(),
    }
}

#[test]
fn a_run_takes_the_base_branch_in_if_it_changed_something_that_goes_there() {
    let (some, none) = (changes(&["code"]), changes(&[]));
    for (is_on, changes, goes_into, expected) in [
        (true, &some, Target::NotYet, true),
        (true, &some, Target::Branch("main"), true),
        (true, &some, Target::Branch("release"), false),
        (true, &some, Target::Unknown, false),
        (true, &none, Target::NotYet, false),
        (false, &some, Target::NotYet, false),
    ] {
        let is_wanted = is_wanted(is_on, changes, goes_into, "main");
        assert_eq!(is_wanted, expected, "{is_on} {changes:?} {goes_into:?}");
    }
}

/// A repository from GitHub whose `main` has the file `code`, and the commit of task 1, which adds
/// `added` on top of that.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    start: String,
    commit: String,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        let start = repo.write("code", "base\n").commit("initial commit");
        FakeGitHub::new(home.path()).be_origin_of(&repo);
        let mut fixture = Self {
            home,
            repo,
            commit: String::new(),
            start,
        };
        fixture.commit = fixture.on("nook/1", "main", "added", "mine\n");
        fixture
    }

    /// The same with what stands for GitHub.
    fn on_github() -> (Self, FakeGitHub) {
        let fixture = Self::new();
        let github = FakeGitHub::at(fixture.home.path());
        (fixture, github)
    }

    /// What to look for once GitHub has the `main` that is here.
    fn pushed(&self) -> Look {
        let remote = self.home.path().join("github/app.git");
        let push = ["push", "-q", "--force", remote.to_str().unwrap(), "main"];
        self.git(&push);
        self.look()
    }

    /// Writes `file` on top of `from`, and returns the commit, to which `branch` points then.
    fn on(&self, branch: &str, from: &str, file: &str, text: &str) -> String {
        self.repo.git(&["checkout", "-q", "-B", branch, from]);
        let commit = self.repo.write(file, text).commit(file);
        self.repo.git(&["checkout", "-q", "main"]);
        commit
    }

    /// Commits to `main` on GitHub. The repository here does not have the commit.
    fn on_main_of(&self, github: &FakeGitHub, file: &str, text: &str) -> String {
        let remote = github.repository();
        let remote = remote.to_str().unwrap();
        let clone = TestRepo::init(self.home.path().join("clone"));
        clone.git(&["pull", "-q", remote, "main"]);
        let commit = clone.write(file, text).commit("what others did");
        clone.git(&["push", "-q", remote, "HEAD:main"]);
        commit
    }

    fn look(&self) -> Look {
        let ssh = self.home.path().join("github/bin/ssh");
        let path = std::env::var("PATH").unwrap();
        let environment = [
            ("PATH", path.as_str()),
            ("GIT_SSH_COMMAND", ssh.to_str().unwrap()),
            ("GIT_SSH_VARIANT", "simple"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
        ];
        Look {
            repo: self.repo.path().join(".git"),
            environment: environment.into_iter().collect(),
            id: TaskId::new(1).unwrap(),
            base: "main".to_owned(),
            named: BTreeSet::new(),
            commit: self.commit.clone(),
            recorded: BuiltOn {
                start: self.start.clone(),
                of: Vec::new(),
                from_github: None,
            },
        }
    }

    fn git(&self, args: &[&str]) -> String {
        self.repo.git(args)
    }
}

/// What `look` finds. It waits for GitHub in a runtime that another thread drives.
fn found(look: &Look) -> Result<Option<Merged>, Error> {
    let mut runtime = tokio::runtime::Builder::new_current_thread();
    let runtime = runtime.enable_all().build().unwrap();
    let (over, is_over) = tokio::sync::oneshot::channel::<()>();
    std::thread::scope(|scope| {
        scope.spawn(|| runtime.block_on(is_over));
        // Dropping it ends the thread, also after a panic.
        let _over = over;
        let _runtime = runtime.enter();
        let newest = look.newest()?;
        newest.map_or(Ok(None), |newest| look.merge(newest))
    })
}

/// The update that `look` makes. `None` if it takes nothing in.
#[track_caller]
fn merged(look: &Look) -> Option<Update> {
    match found(look).unwrap() {
        Some(Merged::To(update)) => Some(update),
        Some(Merged::Nothing) | None => None,
        other => panic!("{other:?}"),
    }
}

/// The commit of the base branch that `look` takes in.
#[track_caller]
fn taken(look: &Look) -> Option<String> {
    merged(look).map(|update| update.built_on.start)
}

/// What [`merged`] returns for a `look` that asks GitHub, and what Nook logs about it.
async fn asked(look: Look) -> (Option<Update>, String) {
    let asks = spawn_blocking(move || logged(|| merged(&look)));
    asks.await.unwrap()
}

/// Lets nothing answer for GitHub.
fn cut_off(fixture: &Fixture) {
    let ssh = fixture.home.path().join("github/bin/ssh");
    write_executable(&ssh, "#!/bin/sh\necho 'no route to host' >&2\nexit 255\n");
}

#[test]
fn the_merge_is_on_top_of_the_commit_of_the_task_and_nothing_has_it_yet() {
    let fixture = Fixture::new();
    assert_eq!(found(&fixture.look()).unwrap(), Some(Merged::Nothing));
    let main = fixture.on("main", "main", "new", "theirs\n");

    let update = merged(&fixture.pushed()).unwrap();

    assert_eq!(update.commit, fixture.commit);
    let show = ["show", "-s", "--format=%P %s", &update.merged];
    let parents = format!("{} {main}", fixture.commit);
    let expected = format!("{parents} Merge main for task 1");
    assert_eq!(fixture.git(&show), expected);
    assert_eq!(fixture.git(&["rev-parse", "nook/1"]), fixture.commit);
}

/// Nobody knows there which commits are from the agent.
#[test]
fn nothing_is_taken_in_if_the_repository_is_not_from_github() {
    let fixture = Fixture::new();
    fixture.on("main", "main", "new", "theirs\n");
    let look = fixture.pushed();
    let remote = fixture.home.path().join("github/app.git");
    let elsewhere = ["remote", "set-url", "origin", remote.to_str().unwrap()];
    for change in [&elsewhere[..], &["remote", "remove", "origin"]] {
        assert!(merged(&look).is_some());
        fixture.git(change);
        // That is no answer, so it also ends no conflict.
        assert_eq!(found(&look).unwrap(), None, "{change:?}");
        let _ = fixture.git(&["config", "remote.origin.url", FakeGitHub::URL]);
    }

    // It is said that Git could not tell.
    fixture.repo.write(".git/config", "[broken\n");
    let error = found(&look).unwrap_err().to_string();
    assert!(error.contains("remote get-url origin failed"), "{error}");
}

/// An agent can move everything here.
#[tokio::test]
async fn what_github_has_counts_and_not_the_branch_here() {
    let (fixture, github) = Fixture::on_github();
    fixture.on("main", "main", "hacked", "by the agent\n");
    let refs = fixture.git(&["for-each-ref"]);
    let nothing = (None, String::new());
    assert_eq!(asked(fixture.look()).await, nothing);

    let main = fixture.on_main_of(&github, "new", "theirs\n");
    let update = asked(fixture.look()).await.0.unwrap();

    assert_eq!(update.built_on.start, main);
    assert_eq!(update.built_on.from_github, Some(main));
    assert_eq!(update.base, Some("main".into()));
    let files = fixture.git(&["ls-tree", "--name-only", &update.merged]);
    assert_eq!(files, "added\ncode\nnew");
    assert_eq!(fixture.git(&["for-each-ref"]), refs);
}

#[tokio::test]
async fn if_github_does_not_answer_the_newest_commit_that_it_named_counts() {
    let (fixture, _github) = Fixture::on_github();
    let one = fixture.on("one", "main", "one", "1\n");
    let two = fixture.on("two", "one", "two", "2\n");
    let other = fixture.on("other", "main", "other", "x\n");
    fixture.on("main", "main", "local", "only here\n");
    cut_off(&fixture);
    let gone = "c0de".repeat(10);
    for (named, expected) in [
        (vec![], None),
        (vec![&gone], None),
        // It is no news.
        (vec![&fixture.start], None),
        (vec![&two, &fixture.start, &one, &gone], Some(&two)),
        (vec![&one, &other], None),
        (vec![&two, &one, &other], None),
    ] {
        let mut look = fixture.look();
        look.named = named.iter().map(|&commit| commit.clone()).collect();

        let (update, log) = asked(look).await;

        let start = update.as_ref().map(|update| &update.built_on.start);
        assert_eq!(start, expected, "{named:?}");
        let from_github = update.as_ref().map(|it| it.built_on.from_github.as_ref());
        assert_eq!(from_github, expected.map(Some), "{named:?}");
        let says = "could not ask GitHub about the base branch";
        assert_eq!(log.matches(says).count(), 1, "{log}");
        assert!(log.contains("no route to host"), "{log}");
    }

    // One that the task has says nothing about newer ones, so it ends no conflict.
    let mut look = fixture.look();
    look.named = BTreeSet::from([fixture.start.clone()]);
    let found = spawn_blocking(move || found(&look)).await.unwrap();
    assert_eq!(found.unwrap(), None);
}

#[tokio::test]
async fn a_branch_that_github_does_not_have_is_no_answer() {
    let (fixture, _github) = Fixture::on_github();
    let look = Look {
        base: "release".to_owned(),
        ..fixture.look()
    };
    fixture.on("release", "main", "local", "only here\n");
    let (update, log) = asked(look).await;
    assert_eq!(update, None);
    assert!(log.contains("origin has no branch"), "{log}");
}

/// The merge would have the files of the base branch alone, so the commit would be lost.
#[tokio::test]
async fn commits_that_nobody_has_pushed_stay_in_the_task() {
    let (mut fixture, github) = Fixture::on_github();
    let main = fixture.on_main_of(&github, "new", "theirs\n");
    let unpushed = fixture.on("main", "main", "local", "only here\n");
    fixture.commit = fixture.on("nook/1", "main", "added", "mine\n");
    fixture.start = unpushed;
    assert_eq!(asked(fixture.look()).await.0, None);

    // Somebody pushes it with a squash.
    let squashed = fixture.on_main_of(&github, "local", "only here\n");
    let update = asked(fixture.look()).await.0.unwrap();
    assert_ne!(main, squashed);
    assert_eq!(update.built_on.from_github, Some(squashed));
    let files = fixture.git(&["ls-tree", "--name-only", &update.merged]);
    assert_eq!(files, "added\ncode\nlocal\nnew");
}

#[test]
fn a_conflict_names_the_base_branch_and_the_files() {
    let fixture = Fixture::new();
    let main = fixture.on("main", "main", "added", "theirs\n");
    let mut look = fixture.pushed();
    let of = vec![Taken {
        task: TaskId::new(5).unwrap(),
        commit: None,
    }];
    look.recorded.of.clone_from(&of);

    let found = found(&look).unwrap();

    let conflict = UpdateConflict {
        commit: fixture.commit.clone(),
        built_on: BuiltOn {
            start: main.clone(),
            // What the task has of earlier ones stays recorded.
            of,
            from_github: Some(main),
        },
        files: vec!["added".to_owned()],
        base: Some("main".into()),
    };
    let says = "the last changes of main conflict in added";
    assert_eq!(conflict.describe(), says);
    assert_eq!(found, Some(Merged::Conflict(conflict)));
}

/// Git leaves the files of a submodule as they are, so they would not match the merge.
#[test]
fn a_merge_that_moves_a_submodule_is_left_out() {
    let submodule = |fixture: &Fixture, branch: &str, commit: &str| {
        fixture.git(&["checkout", "-q", branch]);
        let entry = format!("160000,{},sub", commit.repeat(10));
        fixture.git(&["update-index", "--add", "--cacheinfo", &entry]);
        fixture.git(&["commit", "-q", "-m", "submodule"]);
        let commit = fixture.repo.head();
        // Git keeps the entry as long as the directory is there.
        fixture.git(&["checkout", "-q", "main"]);
        commit
    };
    let mut fixture = Fixture::new();
    fs::create_dir(fixture.repo.path().join("sub")).unwrap();
    fixture.start = submodule(&fixture, "main", "c0de");
    fixture.commit = fixture.on("nook/1", "main", "added", "mine\n");
    let main = fixture.on("main", "main", "new", "theirs\n");
    let is_same = taken(&fixture.pushed());
    assert_eq!(is_same, Some(main), "it is the same in both");

    submodule(&fixture, "main", "beef");
    assert_eq!(taken(&fixture.pushed()), None, "it is at another commit");

    let mut without = Fixture::new();
    fs::create_dir(without.repo.path().join("sub")).unwrap();
    submodule(&without, "main", "beef");
    assert_eq!(taken(&without.pushed()), None, "it is new");
    without.start = without.repo.head();
    without.commit = without.on("nook/1", "main", "added", "mine\n");
    without.git(&["rm", "-q", "--cached", "sub"]);
    without.git(&["commit", "-q", "-m", "no submodule"]);
    assert_eq!(taken(&without.pushed()), None, "it is gone");
}

/// Nook commits every file that Git shows, also one with a password that was ignored before.
#[test]
fn a_merge_that_may_show_ignored_files_is_left_out() {
    const IGNORE: &str = ".gitignore";
    const DEEP: &str = "deep/.gitignore";
    type Files = &'static [(&'static str, &'static str)];
    let cases: [(Files, Files, bool); 9] = [
        (&[], &[(IGNORE, "/a\n")], true),
        (&[(IGNORE, "/a\n")], &[(IGNORE, "/a\n/b\n")], true),
        (&[], &[(IGNORE, "/a\n"), (DEEP, "/a\n")], true),
        (&[(IGNORE, "/a\n/b\n")], &[(IGNORE, "/a\n")], false),
        (&[(IGNORE, "/x*\n")], &[(IGNORE, "/x*\n!/xb\n")], false),
        (&[(IGNORE, "/a\n")], &[], false),
        (&[(DEEP, "/a\n")], &[], false),
        (&[(DEEP, "/a\n/b\n")], &[(DEEP, "/a\n")], false),
        // Git does not read this one.
        (&[("ignored", "/a\n")], &[("ignored", "!/b\n")], true),
    ];
    for (before, after, is_taken) in cases {
        let mut fixture = Fixture::new();
        fixture.repo.write("deep/code", "x\n");
        for (path, text) in before {
            fixture.repo.write(path, text);
        }
        fixture.start = fixture.repo.commit("before");
        fixture.commit = fixture.on("nook/1", "main", "added", "mine\n");
        for (path, _) in before {
            fixture.repo.delete(path);
        }
        for (path, text) in after {
            fixture.repo.write(path, text);
        }
        let main = fixture.repo.write("new", "theirs\n").commit("after");

        let expected = is_taken.then_some(main);
        assert_eq!(taken(&fixture.pushed()), expected, "{before:?} {after:?}");
    }
}

/// The move would end in the middle if the network does.
#[test]
fn a_partial_clone_has_the_files_of_the_merge_before_the_branch_moves() {
    let mut fixture = Fixture::new();
    let main = fixture.on("main", "main", "new", "theirs\n");
    let new = fixture.git(&["rev-parse", "main:new"]);
    let github = fixture.home.path().join("github");
    let remote = TestRepo::at(github.join("app.git"));
    for allowed in ["uploadpack.allowFilter", "uploadpack.allowAnySHA1InWant"] {
        remote.git(&["config", allowed, "true"]);
    }
    let push = ["push", "-q", remote.path().to_str().unwrap()];
    fixture.git(&[&push[..], &["main", "nook/1"]].concat());
    let clone = fixture.home.path().join("clone");
    let from = format!("file://{}", remote.path().display());
    let to = clone.to_str().unwrap();
    let args = ["clone", "-q", "--no-checkout", "--filter=blob:none"];
    fixture.git(&[&args[..], &[&from, to]].concat());
    fixture.repo = TestRepo::at(clone);
    fixture.repo.set_user();
    for (name, value) in [
        ("remote.origin.url", FakeGitHub::URL),
        ("core.sshCommand", github.join("bin/ssh").to_str().unwrap()),
        ("ssh.variant", "simple"),
    ] {
        fixture.git(&["config", name, value]);
    }
    let is_missing = |commit: &str| {
        let list = ["rev-list", "--objects", "--missing=print", "--no-walk"];
        let list = fixture.git(&[&list[..], &[commit]].concat());
        list.contains(&format!("?{new}"))
    };
    assert!(is_missing(&main));

    let update = merged(&fixture.look()).unwrap();

    assert!(!is_missing(&update.merged));
}

/// Nook merges in the Git directory, where an agent can write. The configuration there is compared
/// with the one before the run, but attributes are not.
#[test]
fn only_the_base_branch_can_say_how_to_merge() {
    for is_selected in [false, true] {
        let mut fixture = Fixture::new();
        let ran = fixture.home.path().join("ran");
        let driver = format!("touch '{}'", ran.display());
        fixture.git(&["config", "merge.mine.driver", &driver]);
        let attributes = "added merge=mine\n";
        fixture.repo.write(".git/.gitattributes", attributes);
        // So that it is also asked whether the base branch has the changes of the start.
        fixture.start = fixture.on("local", "main", "added", "unpushed\n");
        fixture.commit = fixture.on("nook/1", "local", "code", "mine\n");
        if is_selected {
            fixture.on("main", "main", ".gitattributes", attributes);
        }
        fixture.on("main", "main", "added", "theirs\n");

        let found = found(&fixture.pushed()).unwrap();

        assert_eq!(ran.exists(), is_selected);
        // The start is in no way in the base branch, or the driver has said so.
        assert_eq!(found.is_some(), is_selected, "{found:?}");
    }
}
