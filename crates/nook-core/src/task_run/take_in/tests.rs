//! Tests of what is merged. Whole runs are in `scheduler/follow/tests/take_in.rs` and
//! `scheduler/take_in_tests.rs`. They protect `docs/task-model.md#the-base-branch-before-the-gates`.

use std::fs;

use nook_test_support::{FakeGitHub, TempHome, TestRepo, write_executable};

use super::*;
use crate::earlier::event::{Taken, UpdateConflict};
use crate::event::{FileChange, HeardOfRefs, RefChange, RefsChanged};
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
        (true, &some, None, true),
        (true, &some, Some("main"), true),
        (true, &some, Some("release"), false),
        (true, &none, None, false),
        (false, &some, None, false),
    ] {
        let is_wanted = is_wanted(is_on, changes, goes_into, "main");
        assert_eq!(is_wanted, expected, "{is_on} {changes:?} {goes_into:?}");
    }
}

#[test]
fn a_branch_that_moved_in_any_run_of_the_task_is_not_known_to_be_the_base_branch() {
    let moved = |name: &str| RefChange {
        name: name.to_owned(),
        old: Some("c0de".to_owned()),
        new: Some("c0ffee".to_owned()),
    };
    let run = |changes: &[&str], pulled: &[&str]| {
        let mut run = Run::default();
        run.ref_changes.push(RefsChanged {
            changes: changes.iter().map(|name| moved(name)).collect(),
            pulled: pulled.iter().map(|name| moved(name)).collect(),
            heard: HeardOfRefs::NoChange,
        });
        run
    };
    let main = "refs/heads/main";
    let others = ["refs/heads/main2", "refs/tags/main", "refs/heads/x/main"];
    for (runs, expected) in [
        (vec![], false),
        (vec![Run::default()], false),
        (vec![run(&others, &others)], false),
        (vec![run(&[main], &[])], true),
        (vec![run(&[], &[main])], true),
        (vec![run(&[others[0], main], &[]), run(&[], &[])], true),
    ] {
        assert_eq!(has_seen_move(&runs, "main"), expected, "{runs:?}");
    }
}

/// A repository whose `main` has the file `code`, and the commit of task 1, which adds `added` on
/// top of that.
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
        let mut fixture = Self {
            home,
            repo,
            commit: String::new(),
            start,
        };
        fixture.commit = fixture.on("nook/1", "main", "added", "mine\n");
        fixture
    }

    /// The same, whose `origin` is on GitHub.
    fn on_github() -> (Self, FakeGitHub) {
        let fixture = Self::new();
        let github = FakeGitHub::new(fixture.home.path());
        github.be_origin_of(&fixture.repo);
        (fixture, github)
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
            here: Some(self.repo.git(&["rev-parse", "main"])),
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

/// The update that `look` makes. `None` if it takes nothing in.
#[track_caller]
fn merged(look: &Look) -> Option<Update> {
    match look.merge().unwrap() {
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
fn a_branch_that_is_not_from_github_is_merged_only_if_it_did_not_move_during_the_run() {
    let fixture = Fixture::new();
    let in_there_already = fixture.look().merge().unwrap();
    assert_eq!(in_there_already, Some(Merged::Nothing));
    let old = fixture.look().here;
    let main = fixture.on("main", "main", "new", "theirs\n");

    let mut look = fixture.look();
    let update = merged(&look).unwrap();
    let from = (&*update.built_on.start, update.built_on.from_github);
    assert_eq!(from, (&*main, None));
    assert_eq!(update.commit, fixture.commit);
    let show = ["show", "-s", "--format=%P %s", &update.merged];
    let parents = format!("{} {main}", fixture.commit);
    let expected = format!("{parents} Merge main for task 1");
    assert_eq!(fixture.git(&show), expected);
    let files = fixture.git(&["ls-tree", "--name-only", &update.merged]);
    assert_eq!(files, "added\ncode\nnew");
    // Nothing has it yet.
    assert_eq!(fixture.git(&["rev-parse", "nook/1"]), fixture.commit);

    for here in [None, old] {
        look.here = here;
        // That is no answer, so it also ends no conflict.
        assert_eq!(look.merge().unwrap(), None, "{:?}", look.here);
    }
}

#[test]
fn a_branch_that_is_gone_is_an_error() {
    let fixture = Fixture::new();
    let look = Look {
        base: "gone".to_owned(),
        ..fixture.look()
    };
    let error = look.merge().unwrap_err().to_string();
    assert!(error.contains("\"gone\""), "{error}");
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
    let found = spawn_blocking(move || look.merge()).await.unwrap();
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
    let mut look = fixture.look();
    let of = vec![Taken {
        task: TaskId::new(5).unwrap(),
        commit: None,
    }];
    look.recorded.of.clone_from(&of);

    let found = look.merge().unwrap();

    let conflict = UpdateConflict {
        commit: fixture.commit.clone(),
        built_on: BuiltOn {
            start: main,
            // What the task has of earlier ones stays recorded.
            of,
            from_github: None,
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
    assert_eq!(taken(&fixture.look()), Some(main), "it is the same in both");

    submodule(&fixture, "main", "beef");
    assert_eq!(taken(&fixture.look()), None, "it is at another commit");

    let mut without = Fixture::new();
    fs::create_dir(without.repo.path().join("sub")).unwrap();
    submodule(&without, "main", "beef");
    assert_eq!(taken(&without.look()), None, "it is new");
    without.start = without.repo.head();
    without.commit = without.on("nook/1", "main", "added", "mine\n");
    without.git(&["rm", "-q", "--cached", "sub"]);
    without.git(&["commit", "-q", "-m", "no submodule"]);
    assert_eq!(taken(&without.look()), None, "it is gone");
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
        assert_eq!(taken(&fixture.look()), expected, "{before:?} {after:?}");
    }
}

/// The move has no limit, so it must not wait for the network.
#[test]
fn a_partial_clone_has_the_files_of_the_merge_before_the_branch_moves() {
    let mut fixture = Fixture::new();
    let main = fixture.on("main", "main", "new", "theirs\n");
    for allowed in ["uploadpack.allowFilter", "uploadpack.allowAnySHA1InWant"] {
        fixture.git(&["config", allowed, "true"]);
    }
    let new = fixture.git(&["rev-parse", "main:new"]);
    let clone = fixture.home.path().join("clone");
    let from = format!("file://{}", fixture.repo.path().display());
    let to = clone.to_str().unwrap();
    let args = ["clone", "-q", "--no-checkout", "--filter=blob:none"];
    fixture.git(&[&args[..], &[&from, to]].concat());
    fixture.repo = TestRepo::at(clone);
    fixture.repo.set_user();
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

        let found = fixture.look().merge().unwrap();

        assert_eq!(ran.exists(), is_selected);
        // The start is in no way in the base branch, or the driver has said so.
        assert_eq!(found.is_some(), is_selected, "{found:?}");
    }
}
